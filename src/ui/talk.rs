//! La chat: a sinistra le persone, a destra i messaggi.

use super::*;
use crate::chat::{self, Content, Message, Tick};
use crate::team::{Phase, State};
use std::collections::HashMap;
use std::path::PathBuf;
use video::chat::{Body, EMOJI, EVERYONE, MAX_MESSAGE_CHARS};

/// Quanti messaggi si disegnano; gli altri a richiesta.
const PAGE: usize = 150;

#[derive(Default)]
pub struct Talk {
    with: Option<String>,
    drafts: HashMap<String, String>,
    shown: usize,
    picking: Option<mpsc::Receiver<Vec<PathBuf>>>,
    error: Option<String>,
    /// Ultima volta che si è chiesto di cancellare la conversazione.
    forget: bool,
    /// Di lato, mentre si è in chiamata.
    pub side: bool,
}

enum Act {
    React(String, String),
    Open(PathBuf),
    Folder(PathBuf),
    Retry(String),
}

fn size(n: u64) -> String {
    match n {
        0..1_000 => format!("{n} byte"),
        1_000..1_000_000 => format!("{} KB", n / 1000),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}

pub fn local(ms: u64) -> jiff::ZonedDateTime {
    let t = jiff::Timestamp::from_second((ms / 1000) as i64).unwrap_or_default();
    jiff::ZonedDateTime::new(t, jiff::tz::TimeZone::system())
}

fn when(ms: u64) -> String {
    let t = local(ms);
    let f = if t.date() == jiff::ZonedDateTime::now().date() { "%H:%M" } else { "%d/%m %H:%M" };
    t.strftime(f).to_string()
}

fn reveal(p: &std::path::Path) -> Result<(), String> {
    open::that_detached(p).map_err(|e| format!("non si apre: {e}"))
}

impl Talk {
    pub fn show(&mut self, ui: &mut egui::Ui, l: &Lobby, narrow: bool) {
        let s = l.state();
        let list = self.people(l, &s);
        if let Some(e) = self.error.clone() {
            alert(ui, &e);
            if ui.button("Ho capito").clicked() {
                self.error = None;
            }
        }
        if narrow {
            ui.horizontal(|ui| {
                let now = list.iter().find(|p| Some(&p.0) == self.with.as_ref()).map_or("Scegli con chi", |p| &p.1);
                egui::ComboBox::from_id_salt("con").selected_text(now).show_ui(ui, |ui| {
                    for (tag, name, ..) in &list {
                        ui.selectable_value(&mut self.with, Some(tag.clone()), name);
                    }
                });
            });
        } else {
            egui::Panel::left("persone").default_size(220.0).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for (tag, name, unread, online) in &list {
                        let mut text =
                            RichText::new(if *unread > 0 { format!("{name} ({unread})") } else { name.clone() });
                        if *unread > 0 {
                            text = text.strong();
                        } else if !online {
                            text = text.weak();
                        }
                        let on = self.with.as_ref() == Some(tag);
                        let b = egui::Button::selectable(on, text).truncate();
                        if ui.add_sized([ui.available_width(), 36.0], b).clicked() {
                            (self.with, self.shown, self.forget) = (Some(tag.clone()), PAGE, false);
                        }
                    }
                });
            });
        }
        let Some(with) = self.with.clone() else {
            ui.weak("Scegli una persona, o scrivi a tutto il team.");
            return;
        };
        let name = list.iter().find(|p| p.0 == with).map_or("Conversazione", |p| &p.1).to_string();
        self.thread(ui, l, &s, &with, &name);
    }

    /// Persona, nome, messaggi da leggere, se è collegata. Prima chi ha scritto per ultimo.
    fn people(&self, l: &Lobby, s: &State) -> Vec<(String, String, usize, bool)> {
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let mut names: HashMap<String, String> = HashMap::new();
        let mut last: HashMap<String, (u64, usize)> = HashMap::new();
        l.book(|b| {
            for (w, t) in b.threads() {
                last.insert(w.clone(), (t.messages.last().map_or(0, |m| m.at), t.unread()));
                if let Some(m) = t.messages.iter().rev().find(|m| m.from.tag == *w) {
                    names.insert(w.clone(), m.from.name.clone());
                }
            }
        });
        names.extend(s.contacts.iter().map(|c| (c.tag.clone(), c.name.clone())));
        names.remove(&me);
        for w in last.keys().filter(|w| **w != me) {
            names.entry(w.clone()).or_insert_with(|| "Persona non più nel team".into());
        }
        names.insert(EVERYONE.into(), "Tutto il team".into());
        let online = |tag: &str| tag == EVERYONE || s.people.iter().any(|p| p.tag == tag);
        let mut all: Vec<_> = names
            .into_iter()
            .map(|(tag, name)| {
                let (at, unread) = last.get(&tag).copied().unwrap_or_default();
                (at, online(&tag), tag, name, unread)
            })
            .collect();
        all.sort_by(|a, b| (a.2 != EVERYONE, b.0, &a.3).cmp(&(b.2 != EVERYONE, a.0, &b.3)));
        all.into_iter().map(|(_, on, tag, name, unread)| (tag, name, unread, on)).collect()
    }

    fn thread(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, with: &str, name: &str) {
        self.shown = self.shown.max(PAGE);
        let ctx = ui.ctx().clone();
        let (messages, more) = l
            .book(|b| {
                let all = b.thread(with).map(|t| t.messages.as_slice()).unwrap_or_default();
                let from = all.len().saturating_sub(self.shown);
                (all[from..].to_vec(), from > 0)
            })
            .unwrap_or_default();
        if ctx.input(|i| i.focused) {
            l.read(with);
        }
        let online = s.phase == Phase::Online;
        egui::Panel::top("con-chi").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(name);
                if ui.add_enabled(online && s.call.is_none(), egui::Button::new("Chiama")).clicked() {
                    let me = s.me.as_ref().map_or("", |m| &m.name);
                    let (title, only) = match with {
                        EVERYONE => ("Chiamata del team".to_string(), vec![]),
                        w => (format!("{me} e {name}"), vec![w.to_string()]),
                    };
                    l.call(title, only, None);
                }
                if self.forget {
                    ui.label("Cancellarla da questo computer?");
                    if ui.add(danger("Sì, cancella")).clicked() {
                        l.book(|b| b.forget(with));
                        self.forget = false;
                    }
                    if ui.button("No").clicked() {
                        self.forget = false;
                    }
                } else if !messages.is_empty() && ui.button("Cancella").clicked() {
                    self.forget = true;
                }
            });
        });
        egui::Panel::bottom("scrivi").show(ui, |ui| self.compose(ui, l, with));

        let mut names: HashMap<String, String> = s.contacts.iter().map(|c| (c.tag.clone(), c.name.clone())).collect();
        if let Some(m) = &s.me {
            names.insert(m.tag.clone(), "Tu".into());
        }
        let mut act = None;
        let area = egui::ScrollArea::vertical().id_salt(with).auto_shrink(false).stick_to_bottom(true);
        area.show(ui, |ui| {
            if more && ui.button("Messaggi precedenti").clicked() {
                self.shown += PAGE;
            }
            if messages.is_empty() {
                ui.weak("Ancora nessun messaggio. Quello che scrivi resta solo sui vostri computer.");
            }
            for m in &messages {
                bubble(ui, m, with, s.me.as_ref().map_or("", |m| &m.tag), &names, &mut act);
            }
        });
        let done = match act {
            Some(Act::React(to, emoji)) => {
                l.say(with, Body::React { to, emoji });
                Ok(())
            }
            Some(Act::Open(p) | Act::Folder(p)) => reveal(&p),
            Some(Act::Retry(id)) => {
                l.retry(with, &id);
                Ok(())
            }
            None => Ok(()),
        };
        self.error = done.err().or(self.error.take());
    }

    fn compose(&mut self, ui: &mut egui::Ui, l: &Lobby, with: &str) {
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
        let draft = self.drafts.entry(with.into()).or_default();
        // Invio manda, Maiusc+Invio va a capo.
        let id = egui::Id::unique(("messaggio", with));
        let enter = ctx.memory(|m| m.has_focus(id))
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        ui.add_space(4.0);
        let edit = egui::TextEdit::multiline(draft).id(id).desired_rows(2).char_limit(MAX_MESSAGE_CHARS);
        ui.add(edit.hint_text("Scrivi un messaggio").desired_width(f32::INFINITY));
        let mut send = enter;
        ui.horizontal(|ui| {
            send |= ui.add_enabled(!draft.trim().is_empty(), primary(ui, "Invia")).clicked();
            ui.menu_button("Emoji", |ui| {
                if let Some(e) = emoji(ui) {
                    draft.push_str(e);
                }
            });
            if ui.add_enabled(self.picking.is_none(), egui::Button::new("Allega file")).clicked() {
                // Su macOS la finestra di scelta va creata qui, e aspettata altrove.
                let pick = rfd::AsyncFileDialog::new().pick_files();
                let (tx, rx) = mpsc::channel();
                self.picking = Some(rx);
                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                    let found = rt.ok().and_then(|rt| rt.block_on(pick)).unwrap_or_default();
                    let _ = tx.send(found.iter().map(|f| f.path().to_path_buf()).collect());
                    ctx.request_repaint();
                });
            }
        });
        if send && !draft.trim().is_empty() {
            let text = std::mem::take(draft).trim().to_string();
            l.say(with, Body::Text { text });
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

fn bubble(
    ui: &mut egui::Ui,
    m: &Message,
    with: &str,
    me: &str,
    names: &HashMap<String, String>,
    act: &mut Option<Act>,
) {
    let fill = if m.mine { ui.visuals().selection.bg_fill } else { ui.visuals().faint_bg_color };
    egui::Frame::new().fill(fill).corner_radius(8).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal_wrapped(|ui| {
            ui.strong(if m.mine { "Tu" } else { &m.from.name });
            ui.weak(when(m.at));
            if m.mine {
                let tick = match m.tick {
                    Tick::Waiting => "in attesa",
                    Tick::Sent => "inviato",
                    Tick::Arrived if with != EVERYONE => "arrivato",
                    Tick::Read if with != EVERYONE => "letto",
                    _ => "inviato",
                };
                ui.weak(tick);
            }
        });
        match &m.content {
            Content::Text(t) => drop(ui.add(egui::Label::new(t).selectable(true).wrap())),
            Content::File { name, size: n, path } => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{name} ({})", size(*n)));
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
                        None => drop(ui.weak("in arrivo…")),
                    }
                });
            }
        }
        if let Some(e) = &m.error {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, format!("Non inviato: {e}"));
                if ui.button("Riprova").clicked() {
                    *act = Some(Act::Retry(m.id.clone()));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            for (e, who) in chat::reactions(m, names) {
                let mine = m.reactions.get(me) == Some(&e);
                let r = ui.selectable_label(mine, format!("{e} {}", who.len())).on_hover_text(who.join(", "));
                if r.clicked() {
                    *act = Some(Act::React(m.id.clone(), if mine { String::new() } else { e }));
                }
            }
            ui.menu_button(RichText::new("Reagisci").small(), |ui| {
                if let Some(e) = emoji(ui) {
                    *act = Some(Act::React(m.id.clone(), e.into()));
                }
            });
        });
    });
}
