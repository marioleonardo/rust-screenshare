//! La chat: a sinistra le conversazioni, a destra i messaggi.

use super::parts::{self, Row};
use super::*;
use crate::chat::{self, Content, Message};
use crate::team::{Phase, State};
use crate::voice::{Player, Recorder, Tuning};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use video::chat::{is_group, Body, Group, Rule, Status, EMOJI, EVERYONE, MAX_MESSAGE_CHARS};
use video::look::{Clock, Filter, Icon, Part, Shape};
use video::team::Ask;

/// Quanti messaggi si disegnano; gli altri a richiesta.
const PAGE: usize = 150;
const QUICK: [&str; 4] = ["👍", "❤", "😂", "🎉"];

#[derive(Default)]
pub struct Talk {
    pub with: Option<String>,
    filter: Filter,
    /// Quello che si cerca nella conversazione aperta.
    find: Option<String>,
    drafts: HashMap<String, String>,
    shown: usize,
    picking: Option<mpsc::Receiver<Vec<PathBuf>>>,
    error: Option<String>,
    sure: Option<Sure>,
    answer: Option<Answer>,
    poll: Option<(String, Vec<String>, bool)>,
    group: Option<Group>,
    digits: bool,
    /// Messaggio da portare sotto gli occhi.
    jump: Option<String>,
    typed: Option<Instant>,
    /// Quando mandare quello che si sta scrivendo.
    later: super::later::When,
    /// Messaggio vocale che si sta registrando, e per chi.
    recorder: Option<(String, Recorder)>,
    /// Quello che si sta ascoltando.
    player: Option<(String, Player)>,
    /// Come trascrivere: modello e lingua, li mette chi disegna la chat.
    pub speech: Option<(PathBuf, String)>,
    pub sound: Tuning,
    /// Conversazioni di cui si è già chiesta la cronologia.
    asked: HashSet<String>,
    /// Di lato, mentre si è in chiamata.
    pub side: bool,
}

/// Domande prima di una cosa che non si annulla.
#[derive(Clone, PartialEq)]
enum Sure {
    Forget,
    Purge,
    Quit,
    Delete(String),
}

/// Cosa si sta scrivendo: una risposta, o la correzione di un messaggio.
#[derive(Clone)]
enum Answer {
    Reply(String, String),
    Edit(String),
}

enum Act {
    React(String, String),
    Open(PathBuf),
    Folder(PathBuf),
    Fetch(String),
    Retry(String),
    Answer(Answer, Option<String>),
    Delete(String),
    Pin(String, bool),
    Vote(String, Vec<u8>),
    Forward(String, String),
    Jump(String),
    /// Promemoria a me stesso: testo e quando.
    Remind(String, u64),
    /// Ascolta un vocale, o lo ferma.
    Hear(String, PathBuf),
    Write(String),
}

struct Line {
    tag: String,
    name: String,
    under: String,
    unread: usize,
    called: bool,
    sealed: bool,
    online: bool,
    status: Status,
    at: u64,
    draft: bool,
}

pub fn local(ms: u64) -> jiff::ZonedDateTime {
    let t = jiff::Timestamp::from_second((ms / 1000) as i64).unwrap_or_default();
    jiff::ZonedDateTime::new(t, jiff::tz::TimeZone::system())
}

fn hour(ms: u64, c: Clock) -> String {
    local(ms).strftime(if c == Clock::Half { "%-I:%M %p" } else { "%H:%M" }).to_string()
}

fn day(d: jiff::civil::Date) -> String {
    let today = jiff::ZonedDateTime::now().date();
    match (today - d).get_days() {
        0 => "Oggi".into(),
        1 => "Ieri".into(),
        _ => super::agenda::long(d),
    }
}

fn reveal(p: &std::path::Path) -> Result<(), String> {
    open::that_detached(p).map_err(|e| format!("non si apre: {e}"))
}

impl Talk {
    pub fn open(&mut self, tag: String, message: Option<String>) {
        (self.with, self.shown, self.jump) = (Some(tag), PAGE, message);
        (self.sure, self.answer, self.poll, self.find, self.digits) = (None, None, None, None, false);
        self.group = None;
    }

    pub fn show(&mut self, ui: &mut egui::Ui, l: &Lobby, narrow: bool) {
        let s = l.state();
        if let Some((_, p)) = self.player.as_ref().filter(|p| p.1.done()) {
            let e = p.error.lock().unwrap().take();
            (self.error, self.player) = (e.or(self.error.take()), None);
        }
        for e in [self.error.clone(), s.notice.clone()].into_iter().flatten() {
            ui.horizontal(|ui| {
                if ui.button("Ho capito").clicked() {
                    self.error = None;
                    l.take(|s| &mut s.notice);
                }
                alert(ui, &e);
            });
        }
        if self.group.is_some() {
            return self.edit_group(ui, l, &s);
        }
        let list = self.people(l, &s);
        if narrow {
            if self.with.is_none() {
                self.list(ui, &list);
                return;
            }
        } else {
            egui::Panel::left("persone").default_size(290.0).size_range(200.0..=420.0).show(ui, |ui| {
                self.list(ui, &list);
            });
        }
        let Some(with) = self.with.clone() else {
            ui.centered_and_justified(|ui| ui.weak("Scegli una persona, un gruppo, o scrivi a tutto il team."));
            return;
        };
        let name = list.iter().find(|p| p.tag == with).map_or("Conversazione", |p| &p.name).to_string();
        let paper = egui::Frame::central_panel(ui.style()).fill(parts::rgb(parts::colors(ui).card));
        egui::CentralPanel::default().frame(paper).show(ui, |ui| self.thread(ui, l, &s, &with, &name, narrow, &list));
    }

    fn list(&mut self, ui: &mut egui::Ui, all: &[Line]) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Chat").size(18.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if parts::tool(ui, Icon::New, "Crea un gruppo o un canale", false).clicked() {
                    self.group = Some(Group::default());
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
            ui.spacing_mut().interact_size.y = 26.0;
            for f in Filter::ALL {
                let on = self.filter == *f;
                let b = egui::Button::selectable(on, RichText::new(f.label()).size(12.5)).corner_radius(13);
                if ui.add(b.frame_when_inactive(true)).clicked() {
                    self.filter = *f;
                }
            }
        });
        let clock = parts::look(ui.ctx()).clock;
        let today = jiff::ZonedDateTime::now().date();
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical().id_salt("elenco").auto_shrink(false).show(ui, |ui| {
            // Quella aperta resta, anche se intanto si è letta.
            let shown = |p: &&Line| {
                let group = p.tag == EVERYONE || is_group(&p.tag);
                self.with.as_ref() == Some(&p.tag) || self.filter.keeps(group, p.unread, p.called)
            };
            let shown: Vec<&Line> = all.iter().filter(shown).collect();
            if shown.is_empty() {
                ui.weak("Niente da mostrare con questo filtro.");
            }
            for p in shown {
                let date = local(p.at).date();
                let when = match p.at {
                    0 => String::new(),
                    at if date == today => hour(at, clock),
                    _ => format!("{}/{}", date.day(), date.month()),
                };
                let person = p.tag != EVERYONE && !is_group(&p.tag);
                let r = Row {
                    tag: &p.tag,
                    name: &p.name,
                    under: &p.under,
                    draft: p.draft,
                    when: &when,
                    unread: p.unread,
                    called: p.called,
                    dot: person.then(|| parts::state_color(p.online, p.status)),
                    sealed: p.sealed,
                    on: self.with.as_ref() == Some(&p.tag),
                };
                if parts::row(ui, &r) {
                    self.open(p.tag.clone(), None);
                }
            }
        });
    }

    /// Prima tutto il team, poi chi ha scritto per ultimo.
    fn people(&self, l: &Lobby, s: &State) -> Vec<Line> {
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let mut all: HashMap<String, Line> = HashMap::new();
        let line = |tag: &str, name: String| Line {
            tag: tag.into(),
            name,
            under: String::new(),
            unread: 0,
            called: false,
            sealed: false,
            online: s.people.iter().any(|p| p.tag == tag),
            status: s.card(tag).map_or(Status::Free, |c| c.status),
            at: 0,
            draft: false,
        };
        if !me.is_empty() {
            all.insert(me.clone(), line(&me, "Note per me".into()));
        }
        for c in s.contacts.iter().filter(|c| c.tag != me) {
            all.insert(c.tag.clone(), line(&c.tag, c.name.clone()));
        }
        for g in &s.office.groups {
            all.insert(g.id.clone(), line(&g.id, g.name.clone()));
        }
        all.insert(EVERYONE.into(), line(EVERYONE, "Tutto il team".into()));
        l.book(|b| {
            for (w, t) in b.threads() {
                let gone = || {
                    let known = t.messages.iter().rev().find(|m| m.from.tag == *w).map(|m| m.from.name.clone());
                    let none = if is_group(w) { "Gruppo di prima" } else { "Persona non più nel team" };
                    line(w, known.unwrap_or_else(|| none.into()))
                };
                let e = all.entry(w.clone()).or_insert_with(gone);
                (e.unread, e.called) = (t.unread(), t.called(&me));
                if let Some(m) = t.messages.last() {
                    let who = if m.mine { "Tu: " } else { "" };
                    (e.at, e.under) = (m.at, format!("{who}{}", m.preview()));
                }
            }
            for (w, e) in &mut all {
                e.sealed = b.sealed(w);
            }
        });
        for (w, e) in &mut all {
            let draft = self.drafts.get(w).filter(|d| !d.trim().is_empty() && self.with.as_ref() != Some(w));
            if let Some(d) = draft {
                (e.under, e.draft) = (format!("Bozza: {d}"), true);
            }
            let writing = s.typing.get(w).filter(|t| t.1.elapsed() < Duration::from_secs(5));
            if let Some(t) = writing {
                (e.under, e.draft) = (format!("{} sta scrivendo…", t.0.name), false);
            } else if let Some(c) = s.card(w).filter(|c| e.under.is_empty() && !c.note.is_empty()) {
                e.under.clone_from(&c.note);
            }
        }
        let mut all: Vec<Line> = all.into_values().collect();
        all.sort_by(|a, b| (a.tag != EVERYONE, b.at, &a.name).cmp(&(b.tag != EVERYONE, a.at, &b.name)));
        all
    }

    #[allow(clippy::too_many_arguments)]
    fn thread(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, with: &str, name: &str, narrow: bool, list: &[Line]) {
        self.shown = self.shown.max(PAGE);
        let ctx = ui.ctx().clone();
        let online = s.phase == Phase::Online;
        let kept = s.office.kept.iter().any(|k| k == with);
        if online && kept && self.asked.insert(with.into()) {
            l.latest(with);
        }
        if let Some(j) = &self.jump {
            // Può essere più indietro di quanto si vede.
            let back = l.book(|b| {
                let t = b.thread(with)?;
                Some(t.messages.len() - t.messages.iter().position(|m| m.id == *j)?)
            });
            self.shown = self.shown.max(back.flatten().unwrap_or(0) + 10);
        }
        let find = self.find.as_ref().map(|f| f.trim().to_lowercase()).filter(|f| !f.is_empty());
        let (messages, more, pins) = l
            .book(|b| {
                let all = b.thread(with).map(|t| t.messages.as_slice()).unwrap_or_default();
                let pins: Vec<Message> = all.iter().rev().filter(|m| m.pinned).take(20).cloned().collect();
                if let Some(f) = &find {
                    let found: Vec<Message> = all.iter().rev().filter(|m| m.has(f)).take(100).cloned().collect();
                    return (found.into_iter().rev().collect(), false, pins);
                }
                let from = all.len().saturating_sub(self.shown);
                (all[from..].to_vec(), from > 0, pins)
            })
            .unwrap_or_default();
        if ctx.input(|i| i.focused) {
            l.read(with);
        }
        let sealed = l.book(|b| b.sealed(with)).unwrap_or(false);
        let head = egui::Panel::top("con-chi")
            .resizable(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6)));
        head.show(ui, |ui| self.head(ui, l, s, with, name, narrow, sealed, kept));
        if !pins.is_empty() && find.is_none() {
            egui::Panel::top("fissati").frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6))).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.weak(if pins.len() == 1 { "Fissato".into() } else { format!("Fissati: {}", pins.len()) });
                        if pins.len() > 1 {
                            ui.menu_button("Tutti", |ui| {
                                for m in &pins {
                                    if ui.button(m.preview()).clicked() {
                                        self.jump = Some(m.id.clone());
                                        ui.close();
                                    }
                                }
                            });
                        }
                        if ui.add(egui::Button::new(pins[0].preview()).frame(false).truncate()).clicked() {
                            self.jump = Some(pins[0].id.clone());
                        }
                    });
                },
            );
        }
        egui::Panel::bottom("scrivi")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6)))
            .show_separator_line(false)
            .show(ui, |ui| self.compose(ui, l, s, with, sealed));

        let mut names: HashMap<String, String> = s.contacts.iter().map(|c| (c.tag.clone(), c.name.clone())).collect();
        let me = s.me.as_ref().map_or("", |m| &m.tag);
        names.insert(me.into(), "Tu".into());
        let mut act = None;
        let area = egui::ScrollArea::vertical().id_salt(with).auto_shrink(false).stick_to_bottom(true);
        area.show(ui, |ui| {
            ui.add_space(8.0);
            let far = kept && find.is_none() && s.more.get(with) == Some(&true);
            if (more || far) && ui.button("Messaggi precedenti").clicked() {
                self.shown += PAGE;
                if !more {
                    l.older(with);
                }
            }
            if messages.is_empty() {
                ui.weak(match (find.is_some(), kept, sealed) {
                    (true, ..) => "Nessun messaggio trovato.",
                    (_, true, _) => "Ancora nessun messaggio. Quello che scrivete viene conservato anche sul server.",
                    (_, _, true) => "Ancora nessun messaggio. Qui passa solo testo cifrato: lo leggete solo voi.",
                    _ => "Ancora nessun messaggio. Quello che scrivi resta solo sui vostri computer.",
                });
            }
            let look = parts::look(ui.ctx());
            let to: Vec<(&str, &str)> =
                list.iter().filter(|p| p.tag != with).map(|p| (&*p.tag, &*p.name)).take(30).collect();
            let mut last: Option<&Message> = None;
            for m in &messages {
                let date = local(m.at).date();
                if last.is_none_or(|l| local(l.at).date() != date) {
                    ui.vertical_centered(|ui| ui.weak(day(date)));
                }
                let same = last.is_some_and(|l| {
                    l.from.tag == m.from.tag && m.at.saturating_sub(l.at) < 300_000 && local(l.at).date() == date
                });
                let quote = m.reply.as_ref().map(|r| {
                    let of = l.book(|b| b.thread(with)?.find(r).map(|m| (m.from.name.clone(), m.preview()))).flatten();
                    (r.clone(), of)
                });
                let play = self.player.as_ref().filter(|p| p.0 == m.id).map(|p| p.1.part());
                let writing = s.writing.contains(&m.id);
                let b = Bubble { m, with, me, names: &names, look: &look, same, quote, to: &to, sealed, play, writing };
                let r = b.show(ui, &mut act);
                if self.jump.as_ref() == Some(&m.id) {
                    r.scroll_to_me(Some(egui::Align::Center));
                    self.jump = None;
                }
                last = Some(m);
            }
            let writing = s.typing.get(with).filter(|t| t.1.elapsed() < Duration::from_secs(5));
            if let Some(t) = writing.filter(|_| look.shows(Part::Typing)) {
                ui.weak(format!("{} sta scrivendo…", t.0.name));
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        });
        if let Some(a) = act {
            if let Err(e) = self.run(l, with, a) {
                self.error = Some(e);
            }
        }
    }

    fn run(&mut self, l: &Lobby, with: &str, a: Act) -> Result<(), String> {
        match a {
            Act::React(to, emoji) => l.say(with, Body::React { to, emoji }),
            Act::Open(p) | Act::Folder(p) => reveal(&p),
            Act::Fetch(id) => {
                l.fetch(with, &id);
                Ok(())
            }
            Act::Retry(id) => l.retry(with, &id),
            Act::Answer(a, draft) => {
                if let Some(d) = draft {
                    self.drafts.insert(with.into(), d);
                }
                self.answer = Some(a);
                Ok(())
            }
            Act::Delete(id) => {
                self.sure = Some(Sure::Delete(id));
                Ok(())
            }
            Act::Pin(to, on) => l.say(with, Body::Pin { to, on }),
            Act::Vote(to, picks) => l.say(with, Body::Vote { to, picks }),
            Act::Forward(to, text) => l.say(&to, Body::text(text)),
            Act::Remind(text, at) => {
                let me = l.state().me.map(|m| m.tag).unwrap_or_default();
                l.say_later(&me, Body::text(text), at)
            }
            Act::Hear(id, path) => {
                if self.player.take().is_none_or(|p| p.0 != id) {
                    let packets = std::fs::read(path).map_err(|e| format!("il messaggio non si legge: {e}"))?;
                    let packets = video::ogg::read(&packets).map_err(|e| e.to_string())?;
                    self.player = Some((id, Player::start(packets, self.sound.clone(), l.notify())));
                }
                Ok(())
            }
            Act::Write(id) => match &self.speech {
                Some((model, language)) => {
                    l.transcribe(with, &id, model.clone(), language.clone());
                    Ok(())
                }
                None => Err("prima scarica un modello: in Impostazioni, Audio, Trascrizione".into()),
            },
            Act::Jump(id) => {
                (self.jump, self.find) = (Some(id), None);
                Ok(())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn head(
        &mut self,
        ui: &mut egui::Ui,
        l: &Lobby,
        s: &State,
        with: &str,
        name: &str,
        narrow: bool,
        sealed: bool,
        kept: bool,
    ) {
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let online = s.phase == Phase::Online && with != me;
        let group = s.office.groups.iter().find(|g| g.id == with);
        let person = with != EVERYONE && !is_group(with);
        // Prima i comandi, a destra: il nome prende quello che resta.
        let line = egui::vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(line, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let more = parts::tool(ui, Icon::More, "Altro", false);
            egui::Popup::menu(&more)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.menu(ui, l, s, with, sealed, kept, group, person));
            if parts::tool_if(ui, online && s.call.is_none(), Icon::Call, "Chiama", false).clicked() {
                let my = s.me.as_ref().map_or("", |m| &m.name);
                let (title, only) = match group {
                    Some(g) => {
                        (g.name.clone(), g.members.iter().filter(|m| *m != me).cloned().collect::<Vec<String>>())
                    }
                    None if with == EVERYONE => ("Chiamata del team".to_string(), vec![]),
                    None => (format!("{my} e {name}"), vec![with.to_string()]),
                };
                l.call(title, only, None);
            }
            if parts::tool(ui, Icon::Search, "Cerca nei messaggi", self.find.is_some()).clicked() {
                self.find = if self.find.is_some() { None } else { Some(String::new()) };
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                if narrow && parts::tool(ui, Icon::Back, "Indietro", false).clicked() {
                    self.with = None;
                }
                if parts::look(ui.ctx()).shows(Part::Avatars) {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                    let here = s.people.iter().any(|p| p.tag == with);
                    let status = s.card(with).map_or(Status::Free, |c| c.status);
                    let dot = person.then(|| parts::state_color(here, status));
                    parts::avatar(ui.painter(), r.center(), 32.0, with, name, dot, &parts::colors(ui));
                }
                ui.label(RichText::new(name).size(16.0).strong());
                if person {
                    let card = s.card(with).cloned().unwrap_or_default();
                    let here = s.people.iter().any(|p| p.tag == with);
                    let state = if here { card.status.label() } else { "Non collegato" };
                    ui.weak(if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) });
                } else if let Some(g) = group {
                    ui.weak(match g.members.len() {
                        0 => "canale aperto al team".into(),
                        n => format!("{n} persone"),
                    });
                }
                if sealed {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 20.0), egui::Sense::hover());
                    parts::lock(ui.painter(), r.center(), parts::rgb(parts::colors(ui).soft));
                    ui.weak("Cifrata").on_hover_text("La leggono solo i vostri computer, non il server.");
                }
                if kept {
                    let days = s.office.rules.days;
                    ui.weak("Sul server").on_hover_text(format!("I messaggi restano sul server per {days} giorni."));
                }
            });
        });
        if let Some(f) = &mut self.find {
            let mut close = false;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 90.0).max(60.0);
                let r = ui.add(egui::TextEdit::singleline(f).hint_text("Cerca nei messaggi").desired_width(w));
                if !r.has_focus() && f.is_empty() {
                    r.request_focus();
                }
                close = ui.button("Chiudi").clicked();
            });
            if close {
                self.find = None;
            }
        }
        let changed = l.book(|b| b.ring.changed(with)).unwrap_or(false);
        if changed {
            alert(ui, &format!("La chiave di {name} è cambiata: di solito è un codice di recupero nuovo. Chiama per confrontare le cifre prima di fidarti."));
        }
        if self.digits || changed {
            match l.book(|b| b.ring.digits(with)).flatten() {
                Some(d) => {
                    ui.weak(format!("Leggetevi a voce queste cifre. Se {name} vede le stesse, nessuno è in mezzo."));
                    ui.add(egui::Label::new(RichText::new(d).monospace().size(17.0)).wrap());
                }
                None => drop(ui.weak("Le cifre ci sono quando tutti e due avete la cifratura attiva.")),
            }
            ui.horizontal(|ui| {
                if changed && ui.add(danger("Sono le stesse, mi fido")).clicked() {
                    l.book(|b| b.trust(with));
                }
                if self.digits && ui.button("Chiudi").clicked() {
                    self.digits = false;
                }
            });
        }
        let Some(q) = self.sure.clone() else { return };
        let (text, yes) = match &q {
            Sure::Forget => ("Cancellare la conversazione da questo computer?", "Sì, cancella"),
            Sure::Purge => ("Cancellare dal server tutta la conversazione, per tutti?", "Sì, cancella per tutti"),
            Sure::Quit => ("Uscire dal gruppo? Non riceverai più i messaggi.", "Sì, esci"),
            Sure::Delete(_) => ("Eliminare il messaggio per tutti?", "Sì, elimina"),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(text);
            let ok = ui.add(danger(yes)).clicked();
            if ok || ui.button("No").clicked() {
                self.sure = None;
            }
            if !ok {
                return;
            }
            match q {
                Sure::Forget => drop(l.book(|b| b.forget(with))),
                Sure::Purge => l.ask(Ask::Purge { with: with.into() }),
                Sure::Quit => {
                    l.ask(Ask::Quit { group: with.into() });
                    self.with = None;
                }
                Sure::Delete(to) => self.error = l.say(with, Body::Delete { to }).err(),
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn menu(
        &mut self,
        ui: &mut egui::Ui,
        l: &Lobby,
        s: &State,
        with: &str,
        sealed: bool,
        kept: bool,
        group: Option<&Group>,
        person: bool,
    ) {
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let (rules, mine) = (&s.office.rules, &s.office.mine);
        let flip = |all: &mut Vec<String>, on: bool| {
            all.retain(|k| k != with);
            if on {
                all.push(with.into());
            }
        };
        let mut mute = mine.mute.iter().any(|k| k == with);
        if ui.checkbox(&mut mute, "Silenziosa").on_hover_text("Avvisa solo se ti nominano.").changed() {
            l.prefer(|w| flip(&mut w.mute, mute));
        }
        if rules.history == Rule::Choice {
            let mut on = mine.keeps(with);
            let c = ui.add_enabled(!mine.keep_all, egui::Checkbox::new(&mut on, "Conserva sul server"));
            if c.on_disabled_hover_text("Lo hai scelto per tutte, nelle impostazioni.").changed() {
                l.prefer(|w| flip(&mut w.keep, on));
            }
        }
        let open = with == EVERYONE || group.is_some_and(|g| g.members.is_empty());
        if rules.seal == Rule::Choice && !open {
            let mut on = mine.seals(with);
            let c = ui.add_enabled(!mine.seal_all, egui::Checkbox::new(&mut on, "Cifra questa conversazione"));
            if c.on_disabled_hover_text("Lo hai scelto per tutte, nelle impostazioni.").changed() {
                l.prefer(|w| flip(&mut w.seal, on));
            }
            let free = !mine.seals(with) && !s.office.sealed.iter().any(|k| k == with);
            if sealed && free && ui.button("Torna a scrivere in chiaro").clicked() {
                l.book(|b| b.relax(with));
                ui.close();
            }
        }
        if person && sealed && ui.button("Confronta le cifre").clicked() {
            self.digits = true;
            ui.close();
        }
        if let Some(g) = group {
            if g.by == me && ui.button("Modifica gruppo").clicked() {
                self.group = Some(g.clone());
                ui.close();
            }
            if ui.button("Esci dal gruppo").clicked() {
                self.sure = Some(Sure::Quit);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Cancella da qui").clicked() {
            self.sure = Some(Sure::Forget);
            ui.close();
        }
        if kept && ui.button("Cancella dal server").clicked() {
            self.sure = Some(Sure::Purge);
            ui.close();
        }
    }

    fn edit_group(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State) {
        let Some(g) = &mut self.group else { return };
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let new = g.id.is_empty();
        let (mut save, mut close) = (false, false);
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.heading(if new { "Nuovo gruppo" } else { "Modifica gruppo" });
                let label = ui.weak("Nome");
                ui.add(egui::TextEdit::singleline(&mut g.name).char_limit(60)).labelled_by(label.id);
                ui.weak(if new || !g.members.is_empty() {
                    "Chi ne fa parte. Senza scegliere nessuno diventa un canale aperto a tutto il team."
                } else {
                    "È un canale aperto a tutto il team."
                });
                if new || !g.members.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for c in s.contacts.iter().filter(|c| c.tag != me) {
                            let on = g.members.contains(&c.tag);
                            if ui.selectable_label(on, &c.name).clicked() {
                                match on {
                                    true => g.members.retain(|t| *t != c.tag),
                                    false => g.members.push(c.tag.clone()),
                                }
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    let b = primary(ui, if new { "Crea" } else { "Salva" });
                    save = ui.add_enabled(!g.name.trim().is_empty() && s.phase == Phase::Online, b).clicked();
                    close = ui.button("Lascia stare").clicked();
                });
            });
        });
        if save {
            l.ask(Ask::Group { group: g.clone() });
        }
        if save || close {
            self.group = None;
        }
    }

    fn compose(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, with: &str, sealed: bool) {
        let ctx = ui.ctx().clone();
        let mut files: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(found) = self.picking.as_ref().and_then(|p| p.try_recv().ok()) {
            self.picking = None;
            files.extend(found);
        }
        for f in files.into_iter().filter(|f| !f.as_os_str().is_empty()) {
            if let Err(e) = l.send_file(with, f) {
                self.error = Some(e);
            }
        }
        ui.add_space(4.0);
        if sealed && l.book(|b| b.ring.public().is_none()).unwrap_or(false) {
            ui.weak("Questa conversazione è cifrata: per scrivere serve il tuo codice di recupero, in Impostazioni, Privacy.");
        }
        super::later::list(ui, l, s, with);
        if self.recorder.is_some() {
            return self.record(ui, l);
        }
        if self.poll.is_some() {
            return self.new_poll(ui, l, with);
        }
        if let Some(a) = self.answer.clone() {
            ui.horizontal(|ui| {
                if ui.button("Annulla").clicked() {
                    if matches!(a, Answer::Edit(_)) {
                        self.drafts.remove(with);
                    }
                    self.answer = None;
                }
                let t = match &a {
                    Answer::Reply(_, of) => format!("Rispondi a: {of}"),
                    Answer::Edit(_) => "Stai correggendo un messaggio".into(),
                };
                ui.add(egui::Label::new(RichText::new(t).weak()).truncate());
            });
        }
        let draft = self.drafts.entry(with.into()).or_default();
        // Chi si può nominare con quello che si sta scrivendo.
        let word = draft.rfind('@').map(|i| (i, draft[i + 1..].to_lowercase()));
        if let Some((i, w)) = word.filter(|(_, w)| !w.contains(['\n', ' ']) && w.chars().count() < 30) {
            let me = s.me.as_ref().map_or("", |m| &*m.tag);
            let all = s.contacts.iter().filter(|c| c.tag != me).map(|c| c.name.as_str()).chain(["tutti"]);
            let found: Vec<&str> = all.filter(|n| n.to_lowercase().starts_with(&w)).take(5).collect();
            ui.horizontal_wrapped(|ui| {
                for n in found {
                    if ui.small_button(format!("@{n}")).clicked() {
                        draft.truncate(i);
                        *draft += &format!("@{n} ");
                    }
                }
            });
        }
        let look = parts::look(&ctx);
        let id = egui::Id::unique(("messaggio", with));
        let keys = if look.enter { egui::Modifiers::NONE } else { egui::Modifiers::COMMAND };
        let enter = ctx.memory(|m| m.has_focus(id)) && ctx.input_mut(|i| i.consume_key(keys, egui::Key::Enter));
        let mut send = enter;
        // Un riquadro solo: il testo a sinistra, i comandi a destra.
        let c = parts::colors(ui);
        let edge = if ctx.memory(|m| m.has_focus(id)) { c.accent } else { c.line };
        let frame = egui::Frame::new().fill(parts::rgb(c.back)).stroke(egui::Stroke::new(1.0, parts::rgb(edge)));
        let frame = frame.corner_radius(10).inner_margin(egui::Margin::symmetric(8, 4));
        let (mut typed, mut at) = (None, None);
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let w = (ui.available_width() - 6.0 * 36.0 - 8.0).max(60.0);
                let max = ctx.content_rect().height() * 0.3;
                let area = egui::ScrollArea::vertical().id_salt("testo").max_height(max).max_width(w);
                let edit = egui::TextEdit::multiline(draft).id(id).desired_rows(1).char_limit(MAX_MESSAGE_CHARS);
                let edit = edit.hint_text("Scrivi un messaggio, @ per nominare").frame(egui::Frame::NONE);
                typed = Some(area.show(ui, |ui| ui.add(edit.desired_width(w))).inner.changed());
                let smile = parts::tool(ui, Icon::Emoji, "Emoji", false);
                egui::Popup::menu(&smile).show(|ui| {
                    if let Some(e) = emoji(ui) {
                        draft.push_str(e);
                    }
                });
                let waker = ctx.clone();
                if parts::tool_if(ui, self.picking.is_none(), Icon::Clip, "Allega file", false).clicked() {
                    // Su macOS la finestra di scelta va creata qui, e aspettata altrove.
                    let pick = rfd::AsyncFileDialog::new().pick_files();
                    let (tx, rx) = mpsc::channel();
                    self.picking = Some(rx);
                    std::thread::spawn(move || {
                        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                        let found = rt.ok().and_then(|rt| rt.block_on(pick)).unwrap_or_default();
                        let _ = tx.send(found.iter().map(|f| f.path().to_path_buf()).collect());
                        waker.request_repaint();
                    });
                }
                if parts::tool(ui, Icon::Poll, "Sondaggio", false).clicked() {
                    self.poll = Some((String::new(), vec![String::new(); 2], false));
                }
                if parts::tool(ui, Icon::Mic, "Messaggio vocale", false).clicked() {
                    self.recorder = Some((with.into(), Recorder::start(self.sound.clone())));
                }
                let edit = matches!(self.answer, Some(Answer::Edit(_)));
                let ready = !draft.trim().is_empty();
                let clock = parts::tool_if(ui, ready && !edit, Icon::Clock, "Manda più tardi", false);
                let keep = egui::PopupCloseBehavior::CloseOnClickOutside;
                egui::Popup::menu(&clock).close_behavior(keep).show(|ui| at = self.later.pick(ui));
                send |= parts::tool_if(ui, ready, Icon::Send, if edit { "Correggi" } else { "Invia" }, ready).clicked();
            });
        });
        if typed == Some(true) && !draft.is_empty() && self.typed.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.typed = Some(Instant::now());
            l.ask(Ask::Typing { to: with.into() });
        }
        send |= at.is_some();
        if !send || draft.trim().is_empty() {
            return;
        }
        let text = draft.trim().to_string();
        let mentions = chat::mentions(&text, &s.contacts);
        let body = match &self.answer {
            Some(Answer::Edit(to)) => Body::Edit { to: to.clone(), text },
            Some(Answer::Reply(to, _)) => Body::Text { text, reply: Some(to.clone()), mentions },
            None => Body::Text { text, reply: None, mentions },
        };
        let sent = match at {
            Some(at) => l.say_later(with, body, at),
            None => l.say(with, body),
        };
        match sent {
            // Se non parte, quello che si è scritto resta lì.
            Err(e) => self.error = Some(e),
            Ok(()) => {
                draft.clear();
                (self.answer, self.typed) = (None, None);
            }
        }
    }

    /// Al posto del testo, mentre si registra un vocale. Va a chi si aveva davanti all'inizio.
    fn record(&mut self, ui: &mut egui::Ui, l: &Lobby) {
        let Some((to, r)) = &self.recorder else { return };
        let (level, error) = r.status();
        if let Some(e) = error {
            (self.recorder, self.error) = (None, Some(e));
            return;
        }
        let (mut send, mut drop) = (false, false);
        ui.horizontal(|ui| {
            let n = r.since.elapsed().min(Recorder::LONG).as_secs();
            let name = l.state().title(to).unwrap_or("me".into());
            ui.colored_label(RED, "●");
            ui.label(format!("Vocale per {name}, {}:{:02}", n / 60, n % 60));
            ui.add(egui::ProgressBar::new(level.sqrt()).desired_width(80.0).desired_height(6.0));
            send = ui.add(primary(ui, "Manda vocale")).clicked();
            drop = ui.button("Butta via").clicked();
        });
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        if !send && !drop {
            return;
        }
        if let Some((to, r)) = self.recorder.take().filter(|_| send) {
            self.error = l.send_voice(&to, &r.finish()).err();
        }
    }

    fn new_poll(&mut self, ui: &mut egui::Ui, l: &Lobby, with: &str) {
        let Some((question, options, many)) = &mut self.poll else { return };
        let label = ui.weak("Domanda");
        ui.add(egui::TextEdit::singleline(question).char_limit(200).desired_width(f32::INFINITY)).labelled_by(label.id);
        for (i, o) in options.iter_mut().enumerate() {
            let hint = egui::TextEdit::singleline(o).char_limit(200).hint_text(format!("Risposta {}", i + 1));
            ui.add(hint.desired_width(f32::INFINITY));
        }
        // Un campo vuoto in più, finché servono.
        if options.len() < 10 && options.iter().all(|o| !o.trim().is_empty()) {
            options.push(String::new());
        }
        ui.checkbox(many, "Si può scegliere più di una risposta");
        let full: Vec<String> = options.iter().map(|o| o.trim().to_string()).filter(|o| !o.is_empty()).collect();
        let ready = !question.trim().is_empty() && full.len() > 1;
        let (mut send, mut close) = (false, false);
        ui.horizontal(|ui| {
            send = ui.add_enabled(ready, primary(ui, "Manda sondaggio")).clicked();
            close = ui.button("Lascia stare").clicked();
        });
        if send {
            let body = Body::Poll { question: question.trim().into(), options: full, many: *many };
            self.error = l.say(with, body).err();
            close = self.error.is_none();
        }
        if close {
            self.poll = None;
        }
    }
}

fn emoji(ui: &mut egui::Ui) -> Option<&'static str> {
    let mut found = None;
    egui::Grid::new("emoji").spacing([2.0, 2.0]).show(ui, |ui| {
        for (i, e) in EMOJI.iter().enumerate() {
            let b = egui::Button::new(RichText::new(*e).size(20.0)).frame(false);
            if ui.add_sized([32.0, 32.0], b).clicked() {
                found = Some(*e);
                ui.close();
            }
            if i % 8 == 7 {
                ui.end_row();
            }
        }
    });
    found
}

struct Bubble<'a> {
    m: &'a Message,
    with: &'a str,
    me: &'a str,
    names: &'a HashMap<String, String>,
    look: &'a video::look::Look,
    /// Subito dopo un altro della stessa persona.
    same: bool,
    /// Il messaggio a cui risponde: chi e cosa, se si sa ancora.
    quote: Option<(String, Option<(String, String)>)>,
    /// A chi si può inoltrare.
    to: &'a [(&'a str, &'a str)],
    sealed: bool,
    /// Quanto è avanti l'ascolto, se è questo.
    play: Option<f32>,
    /// Si sta trascrivendo.
    writing: bool,
}

impl Bubble<'_> {
    fn show(&self, ui: &mut egui::Ui, act: &mut Option<Act>) -> egui::Response {
        let (m, c) = (self.m, parts::colors(ui));
        let faces = self.look.shows(Part::Avatars) && !m.mine;
        let bubbles = self.look.shape == Shape::Bubbles;
        let gap = if faces { 44.0 } else { 0.0 };
        let room = ui.available_width() - gap;
        let width = if bubbles { self.width(ui, (room * 0.8).max(room.min(260.0))) } else { room };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if faces {
                let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
                if !self.same {
                    parts::avatar(ui.painter(), r.center(), 32.0, &m.from.tag, &m.from.name, None, &c);
                }
            } else if bubbles && m.mine {
                ui.add_space((room - width - 8.0).max(0.0));
            }
            let fill = match (bubbles, m.mine) {
                (false, _) => Color32::TRANSPARENT,
                (_, true) => parts::rgb(c.accent).gamma_multiply(0.2),
                _ => parts::rgb(c.back),
            };
            let called = m.names_me(self.me);
            let edge = egui::Stroke::new(if called { 1.5 } else { 0.0 }, parts::rgb(c.accent));
            let pad = if bubbles { egui::Margin::symmetric(10, 7) } else { egui::Margin::symmetric(0, 2) };
            let frame = egui::Frame::new().fill(fill).stroke(edge).corner_radius(8).inner_margin(pad);
            let shown = frame.show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width((width - pad.sum().x).max(80.0));
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                    self.inside(ui, act);
                });
            });
            if m.content != Content::Gone {
                self.tools(ui, shown.response.rect, act);
            }
        })
        .response
    }

    /// I comandi compaiono passando sul messaggio, senza spostare niente. Due clic per rispondere.
    fn tools(&self, ui: &mut egui::Ui, r: egui::Rect, act: &mut Option<Act>) {
        let open = egui::Id::unique("comandi-aperti");
        let held = ui.data(|d| d.get_temp::<String>(open)).is_some_and(|i| i == self.m.id);
        let over = ui.rect_contains_pointer(r.expand2(egui::vec2(0.0, 6.0)));
        if !over && !held {
            return;
        }
        let answer = || Some(Act::Answer(Answer::Reply(self.m.id.clone(), self.m.preview()), None));
        if over && ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
            *act = answer();
        }
        let c = parts::colors(ui);
        let quick = if self.look.shows(Part::Quick) { &QUICK[..3] } else { &[] };
        let w = 30.0 * (quick.len() + 2) as f32 + 6.0;
        let left = (r.right() - w - 6.0).max(ui.clip_rect().left() + 4.0);
        let area = egui::Rect::from_min_size(egui::pos2(left, r.top() - 15.0), egui::vec2(w, 32.0));
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let b = egui::UiBuilder::new().max_rect(area.shrink(2.0)).layout(layout).id_salt(("comandi", &self.m.id));
        let mut ui = ui.new_child(b);
        let ui = &mut ui;
        let edge = egui::Stroke::new(1.0, parts::rgb(c.line));
        ui.painter().rect(area, 8, parts::rgb(c.card), edge, egui::StrokeKind::Inside);
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.spacing_mut().interact_size.y = 28.0;
        for e in quick {
            let b = egui::Button::new(RichText::new(*e).size(15.0)).frame(false);
            if ui.add_sized([28.0, 28.0], b).clicked() {
                *act = Some(Act::React(self.m.id.clone(), e.to_string()));
            }
        }
        if parts::tool(ui, Icon::Reply, "Rispondi", false).clicked() {
            *act = answer();
        }
        let more = parts::tool(ui, Icon::More, "Altro", held);
        let shown = egui::Popup::menu(&more).show(|ui| self.menu(ui, act)).is_some();
        ui.data_mut(|d| match shown {
            true => drop(d.insert_temp(open, self.m.id.clone())),
            false if held => d.remove::<String>(open),
            false => {}
        });
    }

    /// Quanto serve al testo, senza occupare tutta la riga per un "ok".
    fn width(&self, ui: &egui::Ui, max: f32) -> f32 {
        let Content::Text(t) = &self.m.content else { return max.min(420.0) };
        let font = egui::TextStyle::Body.resolve(ui.style());
        let long = t.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
        (long * ui.fonts_mut(|f| f.glyph_width(&font, 'n')) + 34.0).clamp(max.min(300.0), max)
    }

    fn inside(&self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        let m = self.m;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = 18.0;
            if !self.same {
                ui.strong(if m.mine { "Tu" } else { &m.from.name });
            }
            let mut info = vec![hour(m.at, self.look.clock)];
            if m.edited {
                info.push("corretto".into());
            }
            if m.mine && self.look.shows(Part::Ticks) && m.content != Content::Gone {
                // In tanti non si sa di ognuno.
                let many = self.with == EVERYONE || is_group(self.with);
                info.push(if many { m.tick.min_sent() } else { m.tick }.label().into());
            }
            if self.sealed && !m.sealed && m.content != Content::Gone {
                info.push("in chiaro".into());
            }
            ui.weak(RichText::new(info.join(" · ")).small());
        });
        if let Some((id, of)) = &self.quote {
            let t = of.as_ref().map_or("messaggio che qui non c'è".into(), |(w, t)| format!("{w}: {t}"));
            let r = ui.add(egui::Button::new(RichText::new(format!("| {t}")).weak()).frame(false).truncate());
            if r.clicked() && of.is_some() {
                *act = Some(Act::Jump(id.clone()));
            }
        }
        self.content(ui, act);
        if let Some(e) = &m.error {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, format!("Non inviato: {e}"));
                if ui.button("Riprova").clicked() {
                    *act = Some(Act::Retry(m.id.clone()));
                }
            });
        }
        if m.reactions.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (e, who) in chat::reactions(m, self.names) {
                let mine = m.reactions.get(self.me) == Some(&e);
                let r = ui.selectable_label(mine, format!("{e} {}", who.len())).on_hover_text(who.join(", "));
                if r.clicked() {
                    *act = Some(Act::React(m.id.clone(), if mine { String::new() } else { e }));
                }
            }
        });
    }

    fn content(&self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        let m = self.m;
        match &m.content {
            Content::Text(t) => text(ui, t),
            Content::Gone => drop(ui.weak("Messaggio eliminato")),
            Content::Locked(why) => drop(ui.weak(format!("Messaggio cifrato: {why}"))),
            Content::Poll { question, options, many } => {
                ui.strong(question);
                let mine = m.votes.get(self.me).cloned().unwrap_or_default();
                let total = m.votes.values().filter(|v| !v.is_empty()).count();
                for (i, o) in options.iter().enumerate() {
                    let i = i as u8;
                    let (on, n) = (mine.contains(&i), m.count(i));
                    if ui.selectable_label(on, format!("{o} ({n})")).clicked() {
                        let mut picks = if *many { mine.clone() } else { Vec::new() };
                        picks.retain(|p| *p != i);
                        if !on {
                            picks.push(i);
                        }
                        *act = Some(Act::Vote(m.id.clone(), picks));
                    }
                    let part = if total > 0 { n as f32 / total as f32 } else { 0.0 };
                    ui.add(egui::ProgressBar::new(part).desired_height(5.0));
                }
                let more = if *many { ", anche più di una risposta" } else { "" };
                ui.weak(format!("Risposte: {total}{more}"));
            }
            Content::File { path: Some(p), voice: Some(n), .. } if p.is_file() => {
                ui.horizontal(|ui| {
                    let (icon, name) = match self.play {
                        Some(_) => (Icon::Stop, "Ferma"),
                        None => (Icon::Play, "Ascolta"),
                    };
                    if parts::tool(ui, icon, name, self.play.is_some()).clicked() {
                        *act = Some(Act::Hear(m.id.clone(), p.clone()));
                    }
                    let w = (ui.available_width() - 50.0).clamp(40.0, 200.0);
                    ui.add(egui::ProgressBar::new(self.play.unwrap_or(0.0)).desired_width(w).desired_height(6.0));
                    ui.weak(format!("{}:{:02}", n / 60, n % 60));
                    if self.play.is_some() {
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                    }
                });
                match &m.heard {
                    Some(t) => text(ui, t),
                    None if self.writing => drop(ui.weak("Lo sto trascrivendo…")),
                    None if ui.small_button("Trascrivi").on_hover_text("Lo fa questo computer").clicked() => {
                        *act = Some(Act::Write(m.id.clone()));
                    }
                    None => {}
                }
            }
            Content::File { name, size, path, .. } => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{name} ({})", chat::size(*size)));
                    match path {
                        Some(p) if p.is_file() => {
                            // Un programma ricevuto non parte con un clic distratto.
                            if !chat::risky(name) && ui.button("Apri").clicked() {
                                *act = Some(Act::Open(p.clone()));
                            }
                            if ui.button("Cartella").clicked() {
                                *act = p.parent().map(|d| Act::Folder(d.into()));
                            }
                        }
                        Some(_) => drop(ui.weak("non c'è più")),
                        None if ui.button("Scarica").clicked() => *act = Some(Act::Fetch(m.id.clone())),
                        None => {}
                    }
                });
            }
        }
    }

    fn menu(&self, ui: &mut egui::Ui, act: &mut Option<Act>) {
        let m = self.m;
        ui.menu_button("Reagisci", |ui| {
            if let Some(e) = emoji(ui) {
                *act = Some(Act::React(m.id.clone(), e.into()));
            }
        });
        let mut pick = |ui: &mut egui::Ui, name: &str, a: Act| {
            if ui.button(name).clicked() {
                *act = Some(a);
                ui.close();
            }
        };
        pick(ui, "Rispondi", Act::Answer(Answer::Reply(m.id.clone(), m.preview()), None));
        ui.menu_button("Ricordamelo", |ui| {
            for (name, at) in super::later::soon() {
                let text = format!("{}: {}", if m.mine { "Tu" } else { &m.from.name }, m.preview());
                pick(ui, &name, Act::Remind(text, at));
            }
        });
        let to = !m.pinned;
        pick(ui, if to { "Fissa in alto" } else { "Togli dai fissati" }, Act::Pin(m.id.clone(), to));
        if let Content::Text(t) = &m.content {
            if ui.button("Copia").clicked() {
                ui.ctx().copy_text(t.clone());
                ui.close();
            }
            ui.menu_button("Inoltra a", |ui| {
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for (tag, name) in self.to {
                        pick(ui, name, Act::Forward(tag.to_string(), t.clone()));
                    }
                });
            });
            if m.mine {
                pick(ui, "Correggi", Act::Answer(Answer::Edit(m.id.clone()), Some(t.clone())));
            }
        }
        if m.mine {
            pick(ui, "Elimina per tutti", Act::Delete(m.id.clone()));
        }
    }
}

/// Testo con i link che si aprono.
fn text(ui: &mut egui::Ui, t: &str) {
    if !t.contains("://") {
        ui.add(egui::Label::new(t).selectable(true).wrap());
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for w in t.split_inclusive(char::is_whitespace) {
            let u = w.trim();
            // Solo pagine web: altri indirizzi potrebbero avviare programmi.
            match u.starts_with("https://") || u.starts_with("http://") {
                true => {
                    ui.hyperlink(u);
                    ui.label(" ");
                }
                false => drop(ui.label(w)),
            }
        }
    });
}
