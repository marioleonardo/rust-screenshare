//! La chat: a sinistra le conversazioni, a destra i messaggi.

use super::kit::{
    alert, badge, button, colors, danger, does, go, icon, look, menu, named, person, pill, primary, row, strong, tool,
    u, weak, Item, Shape,
};
use super::*;
use crate::chat::{self, Content, Message, View};
use crate::team::{Phase, State};
use crate::voice::{Player, Recorder};
use gpui_kit::component::{Disableable, Sizable};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use video::ally::{Bond, Outside};
use video::chat::{is_group, Body, Group, Rule, Status, EMOJI, EVERYONE, MAX_MESSAGE_CHARS};
use video::look::{Clock, Density, Filter, Look, Part, Shape as Drawn};
use video::team::Ask;

/// Quanti messaggi si mostrano; gli altri a richiesta.
const PAGE: usize = 150;
const QUICK: [&str; 3] = ["👍", "❤", "😂"];

pub struct Talk {
    pub with: Option<String>,
    filter: Filter,
    /// Al posto dei filtri: una cartella, o i messaggi salvati.
    pub(super) shelf: Option<super::shelf::Shelf>,
    /// Il nome della cartella che si sta creando.
    pub(super) folder: Option<String>,
    /// Cosa si guarda della conversazione aperta.
    pub(super) view: View,
    /// L'attività che si sta scrivendo.
    pub(super) task: Option<super::shelf::Chore>,
    /// Quello che si cerca nella conversazione aperta.
    find: Option<String>,
    pub(super) drafts: HashMap<String, String>,
    /// Bozze rilette dal disco, e quando sono cambiate l'ultima volta.
    pub(super) loaded: bool,
    pub(super) stale: Option<Instant>,
    shown: usize,
    picking: Option<mpsc::Receiver<Vec<PathBuf>>>,
    error: Option<String>,
    sure: Option<Sure>,
    pub(super) answer: Option<Answer>,
    poll: Option<(String, Vec<String>, bool)>,
    pub(super) group: Option<Group>,
    /// Si guarda la pagina della room invece dei messaggi.
    pub(super) room: bool,
    /// Il codice di una room che si sta scrivendo.
    pub(super) code: Option<String>,
    /// L'indirizzo di una persona di un'altra azienda, mentre lo si scrive.
    pub(super) abroad: Option<String>,
    digits: bool,
    /// Messaggio da portare sotto gli occhi, e quello appena raggiunto.
    pub(super) jump: Option<String>,
    lit: Option<(String, Instant)>,
    typed: Option<Instant>,
    /// Quando mandare quello che si sta scrivendo.
    pub(super) later: super::later::When,
    /// Messaggio vocale che si sta registrando, e per chi.
    recorder: Option<(String, Recorder)>,
    /// Quello che si sta ascoltando.
    player: Option<(String, Player)>,
    /// Conversazioni di cui si è già chiesta la cronologia.
    asked: HashSet<String>,
    /// Di lato, mentre si è in chiamata.
    pub side: bool,
    /// Il messaggio sotto il mouse.
    over: Option<String>,
    /// La lista dei messaggi: di che conversazione, e quali.
    feed: ListState,
    held: (String, Vec<String>),
}

impl Default for Talk {
    fn default() -> Self {
        Talk {
            with: None,
            filter: Filter::default(),
            shelf: None,
            folder: None,
            view: View::All,
            task: None,
            find: None,
            drafts: HashMap::new(),
            loaded: false,
            stale: None,
            shown: PAGE,
            picking: None,
            error: None,
            sure: None,
            answer: None,
            poll: None,
            group: None,
            room: false,
            code: None,
            abroad: None,
            digits: false,
            jump: None,
            lit: None,
            typed: None,
            later: Default::default(),
            recorder: None,
            player: None,
            asked: HashSet::new(),
            side: false,
            over: None,
            feed: ListState::new(0, ListAlignment::Bottom, px(400.0)),
            held: Default::default(),
        }
    }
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
pub(super) enum Answer {
    Reply(String, String),
    Edit(String),
}

/// Una riga dell'elenco.
struct Line {
    /// Di che server è, e come si chiama se ce n'è più d'uno.
    server: String,
    site: String,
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

/// Un messaggio pronto da disegnare.
struct Bit {
    m: Message,
    /// Il giorno, se cambia da qui.
    day: Option<String>,
    /// Subito dopo un altro della stessa persona.
    same: bool,
    /// Il messaggio a cui risponde: chi e cosa, se si sa ancora.
    quote: Option<(String, Option<(String, String)>)>,
    /// Quante risposte ha sotto, e quando è arrivata l'ultima.
    below: Option<(usize, u64)>,
    /// Sta sotto un altro messaggio: qui se ne vede solo una traccia.
    trace: Option<(String, String)>,
}

/// Quello che serve a tutti i messaggi di una conversazione.
struct Shared {
    with: String,
    view: View,
    /// Il server conosce attività, cartelle e messaggi salvati.
    new: bool,
    saved: HashSet<String>,
    me: String,
    names: HashMap<String, String>,
    look: Look,
    /// A chi si può inoltrare.
    to: Vec<(String, String)>,
    sealed: bool,
    writing: HashSet<String>,
    /// Ci sono messaggi più vecchi: qui, o solo sul server.
    older: Option<bool>,
    empty: &'static str,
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

/// Cosa cambia fra due elenchi: il pezzo da togliere, e quanti metterne al suo posto.
fn change(old: &[String], new: &[String]) -> Option<(Range<usize>, usize)> {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let left = old.len().min(new.len()) - start;
    let end = old.iter().rev().zip(new.iter().rev()).take(left).take_while(|(a, b)| a == b).count();
    let (range, count) = (start..old.len() - end, new.len() - end - start);
    (!range.is_empty() || count > 0).then_some((range, count))
}

/// Dove sono i link: solo pagine web, altri indirizzi potrebbero avviare programmi.
fn links(t: &str) -> Vec<Range<usize>> {
    let mut all = Vec::new();
    let mut at = 0;
    for w in t.split_inclusive(char::is_whitespace) {
        let u = w.trim_end();
        if u.starts_with("https://") || u.starts_with("http://") {
            all.push(at..at + u.len());
        }
        at += w.len();
    }
    all
}

/// Testo con i link che si aprono.
fn text(id: String, t: &str, cx: &Gpui) -> AnyElement {
    let all = links(t);
    let id = SharedString::from(id);
    if all.is_empty() {
        return kit::copyable(id, t.to_string()).into_any_element();
    }
    let look = HighlightStyle {
        color: Some(colors(cx).accent),
        underline: Some(UnderlineStyle { thickness: px(1.0), ..Default::default() }),
        ..Default::default()
    };
    let urls: Vec<String> = all.iter().map(|r| t[r.clone()].to_string()).collect();
    let shown = StyledText::new(t.to_string()).with_highlights(all.iter().map(|r| (r.clone(), look)));
    let shown = InteractiveText::new(id, shown).on_click(all, move |i, _, cx| cx.open_url(&urls[i]));
    div().min_w_0().child(shown).test_text(t.to_string()).into_any_element()
}

/// Le faccine, da scegliere.
fn smiles(cx: &Cx, f: impl Fn(&mut App, &'static str) + 'static) -> Div {
    let (f, c) = (Rc::new(f), colors(cx));
    div().flex().flex_wrap().children(EMOJI.iter().map(|e| {
        let f = f.clone();
        let b = div().id(*e).role(Role::Button).aria_label(*e).test_support().size(u(36.0)).rounded_md();
        let b = b.flex().items_center().justify_center().text_size(u(20.0)).cursor_pointer();
        b.hover(move |s| s.bg(c.accent.opacity(0.15))).child(*e).on_click(does(cx, move |a, _, _| {
            a.open = None;
            f(a, e);
        }))
    }))
}

/// Prima tutto il team, poi chi ha scritto per ultimo.
fn order(a: &Line, b: &Line) -> std::cmp::Ordering {
    (a.tag != EVERYONE, b.at, &a.name).cmp(&(b.tag != EVERYONE, a.at, &b.name))
}

impl Talk {
    pub fn open(&mut self, tag: String, message: Option<String>) {
        (self.with, self.shown, self.jump) = (Some(tag), PAGE, message);
        (self.sure, self.answer, self.poll, self.find, self.digits) = (None, None, None, None, false);
        (self.group, self.over, self.room) = (None, None, false);
        (self.view, self.task, self.folder) = (View::All, None, None);
    }

    /// Si passa a un altro server: niente resta in registrazione o in ascolto.
    pub fn pause(&mut self) {
        (self.recorder, self.player, self.picking) = (None, None, None);
    }

    /// La bozza di quello che si sta guardando.
    pub(super) fn slot(&self, with: &str) -> String {
        self.view.slot(with)
    }

    pub(super) fn drop_draft(&mut self, with: &str) {
        self.drafts.remove(&self.slot(with));
        self.stale = Some(Instant::now());
    }

    pub(super) fn draft(&mut self, with: &str, t: String) {
        self.drafts.insert(self.slot(with), t);
        self.stale = Some(Instant::now());
    }

    /// Un'altra vista della stessa conversazione.
    pub(super) fn look(&mut self, view: View) {
        (self.view, self.shown, self.answer, self.task, self.find) = (view, PAGE, None, None, None);
    }

    /// Allinea la lista ai messaggi di adesso, senza perdere il punto in cui si era.
    fn sync(&mut self, with: &str, ids: Vec<String>) {
        if self.held.0 != with {
            self.feed.reset(ids.len());
        } else if let Some((range, count)) = change(&self.held.1, &ids) {
            self.feed.splice(range, count);
        }
        self.held = (with.into(), ids);
    }
}

impl App {
    /// Prova a fare una cosa, e dice perché non è riuscita.
    pub(super) fn attempt(&mut self, f: impl FnOnce(&Lobby) -> Result<(), String>) -> bool {
        let done = self.with(f).unwrap_or(Ok(()));
        self.talk.error = done.err();
        self.talk.error.is_none()
    }

    pub(super) fn talk_key(&mut self, k: &Keystroke, _: &Window) -> bool {
        if k.key != "escape" || k.modifiers.modified() {
            return false;
        }
        if let Some(a) = self.talk.answer.take() {
            if let (Answer::Edit(_), Some(with)) = (a, self.talk.with.clone()) {
                self.talk.drop_draft(&with);
            }
            return true;
        }
        if self.talk.find.take().is_some() || self.talk.task.take().is_some() {
            return true;
        }
        let back = self.talk.view != View::All;
        if back {
            self.talk.look(View::All);
        }
        back
    }

    pub(super) fn show_chat(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let narrow = w.viewport_size().width < px(760.0);
        self.chat(narrow, w, cx)
    }

    pub(super) fn chat_beside(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        self.chat(true, w, cx)
    }

    fn chat(&mut self, narrow: bool, w: &mut Window, cx: &mut Cx) -> Div {
        let page = div().size_full().flex().flex_col();
        let Some(s) = self.with(|l| l.state()) else {
            return page.p_5().child(say("Per scrivere entra prima nel team, dalla sezione Team."));
        };
        self.keep_drafts();
        if self.talk.player.as_ref().is_some_and(|p| p.1.done()) {
            let e = self.talk.player.take().and_then(|(_, p)| p.error.lock().unwrap().take());
            self.talk.error = e.or(self.talk.error.take());
        }
        let mut errors = kit::column().gap_2().px_3();
        let mut some = false;
        for e in [self.talk.error.clone(), s.notice.clone()].into_iter().flatten() {
            let ok = button("Ho capito").small().on_click(does(cx, |a, _, _| {
                a.talk.error = None;
                a.with(|l| drop(l.take(|s| &mut s.notice)));
            }));
            let text = div().flex_1().min_w_0().child(alert(e, cx));
            (errors, some) = (errors.child(div().flex().items_center().gap_2().child(text).child(ok)), true);
        }
        let page = page.when(some, |p| p.child(errors.py_2()));
        if self.talk.group.is_some() {
            return page.child(self.edit_group(&s, w, cx));
        }
        let Some(here) = self.squad.lobby.clone() else { return page };
        let list = self.lines(&here, &s);
        let mut body = div().flex_1().min_h_0().flex();
        if !narrow || self.talk.with.is_none() {
            let c = colors(cx);
            let side = div().h_full().flex_none().bg(c.card).child(self.list(&here, &list, s.level, w, cx));
            body = body.child(if narrow { side.w_full() } else { side.w(u(300.0)).border_r_1().border_color(c.line) });
            if narrow {
                return page.child(body);
            }
        }
        let Some(with) = self.talk.with.clone() else {
            let hint = weak("Scegli una persona, una room, o scrivi a tutto il team.", cx);
            return page.child(body.child(div().flex_1().flex().items_center().justify_center().child(hint)));
        };
        let room = s.office.groups.iter().find(|g| g.id == with && self.talk.room).cloned();
        if let Some(g) = room {
            let scroll = div().id("room").flex_1().min_w_0().h_full().overflow_y_scroll().bg(colors(cx).back);
            return page.child(body.child(scroll.child(self.room_page(&s, &g, cx))));
        }
        page.child(body.child(self.thread(&s, &with, &list, narrow, w, cx)))
    }

    fn list(&mut self, here: &Lobby, mine: &[Line], level: u32, w: &mut Window, cx: &mut Cx) -> Div {
        let others = self.squad.homes().filter(|l| l.server != here.server);
        let others: Vec<Line> = others.flat_map(|l| self.lines(l, &l.state())).collect();
        let mut all: Vec<&Line> = mine.iter().chain(&others).collect();
        all.sort_by(|a, b| order(a, b));
        let new = tool("square-pen", "Crea una room", false, cx);
        let new = new.on_click(does(cx, |a, _, _| a.talk.group = Some(Group::default())));
        let on = self.talk.code.is_some();
        let code = tool("log-in", "Entra con un codice", on, cx);
        let code = code.on_click(does(cx, move |a, _, _| a.talk.code = (!on).then(String::new)));
        let head = div().flex().items_center().gap_1().px_3().pt_3().child(kit::title("Chat").flex_1());
        let far = self.talk.abroad.is_some();
        let find = tool("contact-round", "Cerca una persona di un'altra azienda", far, cx);
        let find = find.on_click(does(cx, move |a, _, _| a.talk.abroad = (!far).then(String::new)));
        let head = head.when(!here.state().office.address.is_empty(), |d| d.child(find));
        let head = head.when(level >= 3, |d| d.child(code)).child(new);
        let mut filters = div().flex().flex_wrap().gap_1().px_3().py_2();
        for f in Filter::ALL {
            let on = self.talk.shelf.is_none() && self.talk.filter == *f;
            let pick = |a: &mut App, _: &mut Window, _: &mut Cx| (a.talk.filter, a.talk.shelf) = (*f, None);
            filters = filters.child(pill(f.label(), on, cx, pick).rounded_full().xsmall());
        }
        let shelves = self.shelves(here, cx);
        filters = filters.children(shelves);
        let wishes = here.state().office.mine;
        // Quella aperta resta, anche se intanto si è letta.
        let shown = |p: &&&Line| {
            let group = p.tag == EVERYONE || is_group(&p.tag);
            match &self.talk.shelf {
                Some(s) => p.server == here.server && s.holds(&wishes, &p.tag),
                None => self.showing(p) || self.talk.filter.keeps(group, p.unread, p.called),
            }
        };
        let shown: Vec<&Line> = all.iter().filter(shown).copied().collect();
        let mut rows = div().id("elenco").flex_1().min_h_0().overflow_y_scroll().px_2().pb_2().flex().flex_col();
        if self.talk.shelf == Some(super::shelf::Shelf::Saved) {
            rows = rows.children(self.saved(here, cx));
        } else if shown.is_empty() {
            rows = rows.child(weak("Niente da mostrare con questo filtro.", cx).p_2());
        }
        for p in shown {
            rows = rows.child(self.line(p, cx));
        }
        let code = self.code_form(w, cx);
        let find = self.find_form(&here.state(), w, cx);
        div().size_full().flex().flex_col().child(head).children(find).children(code).child(filters).child(rows)
    }

    /// È la conversazione aperta adesso.
    fn showing(&self, p: &Line) -> bool {
        self.talk.with.as_ref() == Some(&p.tag) && self.squad.prefs.site.server == p.server
    }

    fn line(&self, p: &Line, cx: &Cx) -> impl IntoElement {
        let (c, l) = (colors(cx), look(cx));
        let on = self.showing(p);
        let date = local(p.at).date();
        let when = match p.at {
            0 => String::new(),
            at if date == jiff::ZonedDateTime::now().date() => hour(at, l.clock),
            _ => format!("{}/{}", date.day(), date.month()),
        };
        let two = l.shows(Part::Previews) && !p.under.is_empty();
        let high = match (l.density, two) {
            (Density::Compact, false) => 34.0,
            (Density::Compact, true) => 44.0,
            (Density::Normal, _) => 54.0,
            (Density::Airy, _) => 64.0,
        };
        let alone = p.tag != EVERYONE && !is_group(&p.tag);
        let dot = alone.then(|| kit::state_color(p.online, p.status));
        let full = if p.site.is_empty() { p.name.clone() } else { format!("{}, {}", p.name, p.site) };
        let label = if p.unread > 0 { format!("{full} ({})", p.unread) } else { full };
        let under = match (p.draft, p.unread > 0) {
            (true, _) => c.accent,
            (_, true) => c.text,
            _ => c.soft,
        };
        let name = div().flex_1().truncate().child(p.name.clone());
        let name = name.when(p.unread > 0, |d| d.font_weight(FontWeight::SEMIBOLD));
        let site = || div().flex_none().max_w(u(90.0)).truncate().text_size(u(11.5)).child(p.site.clone());
        let top = div().flex().items_center().gap_2().child(name);
        let top = top.when(!p.site.is_empty(), |d| d.child(site().text_color(c.accent)));
        let top = top.child(div().flex_none().text_size(u(11.5)).text_color(c.soft).child(when));
        let mut low = div().flex().items_center().gap_1().text_size(u(12.5)).text_color(under);
        low = low.child(div().flex_1().truncate().child(if two { p.under.clone() } else { String::new() }));
        if p.sealed {
            low = low.child(icon("lock", 12.0, c.soft));
        }
        if p.called {
            low = low.child(div().text_color(c.accent).font_weight(FontWeight::BOLD).child("@"));
        }
        let some = two || p.sealed || p.called || p.unread > 0;
        let low = low.when(p.unread > 0, |d| d.child(badge(p.unread, cx)));
        let b = div()
            .id(SharedString::from(format!("{}{}", p.tag, p.site)))
            .role(Role::Button)
            .aria_label(label)
            .aria_selected(on);
        let b = b.test_support().flex().flex_none().items_center().gap_3().px_2().h(u(high)).rounded_lg();
        let b = b.cursor_pointer().focusable().tab_stop(true).hover(move |s| s.bg(c.accent.opacity(0.08)));
        let b = b.focus_visible(move |s| s.border_2().border_color(c.accent));
        let b = b.when(on, |b| b.bg(c.accent.opacity(0.14)));
        let b = match (l.shows(Part::Avatars), dot) {
            (true, _) => b.child(person(&p.tag, &p.name, (high * 0.68).min(38.0), dot, cx)),
            (_, Some(d)) => b.child(div().flex_none().size(u(8.0)).rounded_full().bg(d)),
            _ => b,
        };
        let (tag, server) = (p.tag.clone(), p.server.clone());
        b.child(div().flex_1().min_w_0().child(top).when(some, |d| d.child(low)))
            .on_click(does(cx, move |a, _, _| a.open_chat(&server, tag.clone(), None)))
    }

    /// Prima tutto il team, poi chi ha scritto per ultimo.
    fn lines(&self, l: &Lobby, s: &State) -> Vec<Line> {
        let site = self.squad.label(l);
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let mut all: HashMap<String, Line> = HashMap::new();
        let line = |tag: &str, name: String| Line {
            server: l.server.clone(),
            site: site.clone(),
            tag: tag.into(),
            name,
            under: String::new(),
            unread: 0,
            called: false,
            sealed: false,
            online: s.here(tag),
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
        for o in s.office.friends() {
            all.insert(o.card.tag.clone(), line(&o.card.tag, o.name.clone()));
        }
        for g in &s.office.groups {
            let mut l = line(&g.id, g.name.clone());
            if g.door.as_ref().is_some_and(|d| d.closed) {
                l.under = "Archiviata".into();
            }
            all.insert(g.id.clone(), l);
        }
        all.insert(EVERYONE.into(), line(EVERYONE, "Tutto il team".into()));
        l.book(|b| {
            for (w, t) in b.threads() {
                let gone = || {
                    let known = t.messages.iter().rev().find(|m| m.from.tag == *w).map(|m| m.from.name.clone());
                    let none = if is_group(w) { "Room di prima" } else { "Persona non più nel team" };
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
        let here = self.squad.prefs.site.server == l.server;
        let t = if here { Some(&self.talk) } else { self.talks.get(&l.server) };
        for (w, e) in &mut all {
            let draft = t.filter(|t| !here || t.with.as_ref() != Some(w)).and_then(|t| t.drafts.get(w));
            let draft = draft.filter(|d| !d.trim().is_empty());
            if let Some(d) = draft {
                (e.under, e.draft) = (format!("Bozza: {}", d.replace('\n', " ")), true);
            }
            let writing = s.typing.get(w).filter(|t| t.1.elapsed() < Duration::from_secs(5));
            if let Some(t) = writing {
                (e.under, e.draft) = (format!("{} sta scrivendo…", t.0.name), false);
            } else if let Some(c) = s.card(w).filter(|c| e.under.is_empty() && !c.note.is_empty()) {
                e.under.clone_from(&c.note);
            }
        }
        let mut all: Vec<Line> = all.into_values().collect();
        all.sort_by(order);
        all
    }

    fn thread(&mut self, s: &State, with: &str, list: &[Line], narrow: bool, w: &mut Window, cx: &mut Cx) -> Div {
        let name = list.iter().find(|p| p.tag == with).map_or("Conversazione", |p| &p.name).to_string();
        let online = s.phase == Phase::Online;
        let kept = s.office.kept.iter().any(|k| k == with);
        if online && kept && self.talk.asked.insert(with.into()) {
            self.with(|l| l.latest(with));
        }
        if let Some(j) = self.talk.jump.clone() {
            // Può essere più indietro di quanto si vede, o sotto un altro messaggio.
            let now = self.talk.view.clone();
            let back = self.with(|l| {
                l.book(|b| {
                    let t = b.thread(with)?;
                    let back = t.messages.len() - t.messages.iter().position(|m| m.id == j)?;
                    Some((back, t.place(&j, &now)))
                })
            });
            if let Some((back, view)) = back.flatten().flatten() {
                if view != now {
                    self.talk.look(view);
                }
                self.talk.shown = self.talk.shown.max(back + 10);
            }
        }
        let find = self.talk.find.as_ref().map(|f| f.trim().to_lowercase()).filter(|f| !f.is_empty());
        let (shown, view) = (self.talk.shown, self.talk.view.clone());
        let found = self.with(|l| {
            l.book(|b| {
                let t = b.thread(with);
                let below = t.map(|t| t.below()).unwrap_or_default();
                let pins = t.map(|t| t.messages.as_slice()).unwrap_or_default().iter().rev();
                let pins: Vec<Message> = pins.filter(|m| m.pinned).take(20).cloned().collect();
                let all: Vec<&Message> = match (&find, t) {
                    (_, None) => Vec::new(),
                    // Si cerca dappertutto, anche sotto i messaggi.
                    (Some(_), Some(t)) if view == View::All => t.messages.iter().collect(),
                    (_, Some(t)) => t.view(&view),
                };
                let (picked, more): (Vec<Message>, bool) = match &find {
                    Some(f) => {
                        let mut v: Vec<_> =
                            all.iter().rev().filter(|m| m.has(f)).take(100).map(|m| (*m).clone()).collect();
                        v.reverse();
                        (v, false)
                    }
                    None => {
                        let from = all.len().saturating_sub(shown);
                        (all[from..].iter().map(|m| (*m).clone()).collect(), from > 0)
                    }
                };
                let quote = |m: &Message| {
                    // Sotto un messaggio si sa già di cosa si parla.
                    let r = m.reply.as_ref().filter(|r| view.under() != Some(r))?;
                    let of = b.thread(with).and_then(|t| t.find(r)).map(|m| (m.from.name.clone(), m.preview()));
                    Some((r.clone(), of))
                };
                let trace = |m: &Message| {
                    let t = t.filter(|_| find.is_none() && view == View::All)?;
                    let root = t.root(m)?;
                    Some((root.to_string(), t.find(root)?.preview()))
                };
                let extra = |m: &Message| {
                    let count = below.get(m.id.as_str()).copied().filter(|_| view.under() != Some(&m.id));
                    (quote(m), count, trace(m))
                };
                let quotes: Vec<_> = picked.iter().map(extra).collect();
                (picked, quotes, more, pins, b.sealed(with))
            })
        });
        let (messages, quotes, more, pins, sealed) = found.flatten().unwrap_or_default();
        if w.is_window_active() {
            self.with(|l| l.read(with));
        }

        let mut bits: Vec<Bit> = Vec::with_capacity(messages.len());
        for (m, (quote, below, trace)) in messages.into_iter().zip(quotes) {
            let date = local(m.at).date();
            let last = bits.last().map(|b| &b.m);
            let new = view != View::Tasks && last.is_none_or(|l| local(l.at).date() != date);
            let after = bits.last().is_some_and(|b| b.trace.is_some());
            let same = !new
                && !after
                && view != View::Tasks
                && last.is_some_and(|l| l.from.tag == m.from.tag && m.at.saturating_sub(l.at) < 300_000);
            bits.push(Bit { day: new.then(|| day(date)), same, quote, below, trace, m });
        }
        let far = kept && find.is_none() && view.under().is_none() && s.more.get(with) == Some(&true);
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let mut names: HashMap<String, String> = s.contacts.iter().map(|c| (c.tag.clone(), c.name.clone())).collect();
        names.extend(s.office.outside.iter().map(|o| (o.card.tag.clone(), o.name.clone())));
        names.insert(me.clone(), "Tu".into());
        let to = list.iter().filter(|p| p.tag != with).map(|p| (p.tag.clone(), p.name.clone())).take(30).collect();
        let look = look(cx);
        let shared = Shared {
            with: with.into(),
            view: view.clone(),
            new: s.level >= 6,
            saved: s.office.mine.saved.iter().map(|m| m.id.clone()).collect(),
            me,
            names,
            to,
            sealed,
            writing: s.writing.clone(),
            older: (more || far).then_some(more),
            empty: match (find.is_some(), kept, sealed) {
                _ if !bits.is_empty() => "",
                (false, ..) if view == View::Tasks => "Nessuna attività.",
                (false, ..) if view == View::Files => "Nessun file.",
                (true, ..) => "Nessun messaggio trovato.",
                (_, true, _) => "Ancora nessun messaggio. Quello che scrivete viene conservato anche sul server.",
                (_, _, true) => "Ancora nessun messaggio. Qui passa solo testo cifrato: lo leggete solo voi.",
                _ => "Ancora nessun messaggio. Quello che scrivi resta solo sui vostri computer.",
            },
            look: look.clone(),
        };
        // La prima voce è l'inizio della conversazione, le altre i messaggi.
        let ids: Vec<String> = [String::new()].into_iter().chain(bits.iter().map(|b| b.m.id.clone())).collect();
        let target = self.talk.jump.take().and_then(|j| ids.iter().position(|i| *i == j).map(|n| (n, j)));
        let key = format!("{with}{view:?}");
        self.talk.sync(&key, ids);
        if let Some((n, id)) = target {
            self.talk.feed.scroll_to(ListOffset { item_ix: n.saturating_sub(1), offset_in_item: px(0.0) });
            self.talk.lit = Some((id, Instant::now()));
        }
        if self.talk.lit.as_ref().is_some_and(|l| l.1.elapsed() > Duration::from_secs(2)) {
            self.talk.lit = None;
        } else if self.talk.lit.is_some() {
            self.later(2100);
        }
        if self.talk.player.is_some() {
            self.later(100);
        }
        let (bits, shared) = (Rc::new(bits), Rc::new(shared));
        let draw = cx.processor(move |a, n: usize, _, cx| match n.checked_sub(1).and_then(|n| bits.get(n)) {
            Some(b) => a.bubble(b, &shared, cx).into_any_element(),
            None => a.beginning(&shared, cx).into_any_element(),
        });
        let feed = gpui_kit::list(self.talk.feed.clone(), draw).size_full();

        let mut page = div().id("conversazione").flex_1().min_w_0().h_full().flex().flex_col().bg(colors(cx).back);
        let target: SharedString = with.to_string().into();
        page = page.on_drop(cx.listener(move |a, all: &ExternalPaths, _, cx| {
            // Sotto un messaggio si scrive e basta: i file vanno tra gli altri messaggi.
            a.talk.look(View::All);
            a.send_files(&target, all.paths().to_vec());
            cx.notify();
        }));
        page = page.child(self.head(s, with, &name, narrow, sealed, kept, w, cx));
        page = page.children(self.bond_bar(s, with, cx));
        page = page.children(self.room_bars(s, with, cx));
        page = page.children(self.view_bar(cx));
        if !pins.is_empty() && find.is_none() && view == View::All {
            page = page.child(self.pins(&pins, cx));
        }
        page = page.child(div().flex_1().min_h_0().px_4().pb_2().child(feed));
        let writing = s.typing.get(with).filter(|t| t.1.elapsed() < Duration::from_secs(5));
        if let Some(t) = writing.filter(|_| look.shows(Part::Typing)) {
            page = page.child(weak(format!("{} sta scrivendo…", t.0.name), cx).px_4().py_1());
            self.later(1000);
        }
        let shut = |o: &Outside| matches!(o.bond, Bond::Cut | Bond::Blocked | Bond::Room);
        let foot = match view {
            View::Files => div(),
            _ if s.office.outsider(with).is_some_and(shut) => div(),
            View::Tasks => self.new_task(s, with, w, cx),
            _ => self.compose(s, with, sealed, w, cx),
        };
        let page = page.child(foot);
        div().flex_1().min_w_0().h_full().flex().child(page)
    }

    fn pins(&mut self, pins: &[Message], cx: &mut Cx) -> Div {
        let c = colors(cx);
        let bar = div().flex().items_center().gap_2().px_4().py_1().border_b_1().border_color(c.line).bg(c.card);
        let n = pins.len();
        let mut bar = bar.child(icon("pin", 14.0, c.soft));
        bar = bar.child(weak(if n == 1 { "Fissato".into() } else { format!("Fissati: {n}") }, cx).flex_none());
        if n > 1 {
            let all = pins.iter().map(|m| {
                let id = m.id.clone();
                go(m.preview(), move |a, _, _| a.talk.jump = Some(id.clone()))
            });
            bar = bar.child(menu(button("Tutti").xsmall(), all.collect(), cx));
        }
        let id = pins[0].id.clone();
        let first = div().id("fissato").role(Role::Button).test_support().cursor_pointer().flex_1().truncate();
        let first = first.child(pins[0].preview()).on_click(does(cx, move |a, _, _| a.talk.jump = Some(id.clone())));
        bar.child(first)
    }

    fn beginning(&mut self, s: &Rc<Shared>, cx: &mut Cx) -> Div {
        let top = div().w_full().flex().flex_col().items_center().pt_3().pb_1();
        if let Some(here) = s.older {
            let with = s.with.clone();
            let b = button("Messaggi precedenti").small().on_click(does(cx, move |a, _, _| {
                a.talk.shown += PAGE;
                if !here {
                    a.with(|l| l.older(&with));
                }
            }));
            return top.child(b);
        }
        top.when(!s.empty.is_empty(), |d| d.child(weak(s.empty, cx)))
    }

    #[allow(clippy::too_many_arguments)]
    fn head(
        &mut self,
        s: &State,
        with: &str,
        name: &str,
        narrow: bool,
        sealed: bool,
        kept: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Div {
        let c = colors(cx);
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let group = s.office.groups.iter().find(|g| g.id == with);
        let alone = with != EVERYONE && !is_group(with);
        let here = s.here(with);
        let outside = s.office.outsider(with);
        let card = s.card(with).cloned().unwrap_or_default();
        let mut bar = div().flex().items_center().gap_2().h(u(48.0));
        if narrow {
            bar = bar.child(tool("arrow-left", "Indietro", false, cx).on_click(does(cx, |a, _, _| a.talk.with = None)));
        }
        if look(cx).shows(Part::Avatars) {
            let dot = alone.then(|| kit::state_color(here, card.status));
            bar = bar.child(person(with, name, 34.0, dot, cx));
        }
        let mut notes = Vec::new();
        if alone {
            let state = if here { card.status.label() } else { "Non collegato" };
            notes.extend(outside.map(|o| o.address.clone()));
            notes.push(if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) });
        } else if let Some(g) = group {
            notes.push(match g.members.len() {
                0 => "aperta a tutto il team".into(),
                n => format!("{n} persone"),
            });
            notes.extend(s.office.partner(g).map(|p| format!("con {p}")));
        }
        let mut under = div().flex().items_center().gap_2().overflow_hidden();
        under = under.children(notes.into_iter().map(|n| weak(n, cx).truncate()));
        if sealed {
            under = under.child(icon("lock", 12.0, c.soft)).child(weak("Cifrata", cx));
        }
        if kept {
            under = under.child(icon("cloud", 12.0, c.soft)).child(weak("Sul server", cx));
        }
        let title = strong(name.to_string()).text_size(u(15.5)).truncate();
        bar = bar.child(div().flex_1().min_w_0().overflow_hidden().child(title).child(under));
        let on = self.talk.find.is_some();
        bar = bar.child(tool("search", "Cerca nei messaggi", on, cx).on_click(does(cx, move |a, _, _| {
            a.talk.find = (!on).then(String::new);
        })));
        let on = matches!(self.talk.view, View::Tasks | View::Files);
        bar = bar.child(tool("list-checks", "Attività e file", on, cx).on_click(does(cx, move |a, _, _| {
            a.talk.look(if on { View::All } else { View::Tasks });
        })));
        let closed = group.and_then(|g| g.door.as_ref()).is_some_and(|d| d.closed);
        if s.level >= 3 && group.is_some() {
            if !closed && group.is_some_and(|g| s.office.partner(g).is_none()) {
                let id = with.to_string();
                bar = bar.child(tool("monitor-up", "Trasmetti qui", false, cx).on_click(does(cx, move |a, _, _| {
                    (a.squad.room, a.tab) = (Some(id.clone()), Tab::Cast);
                    a.squad.only.clear();
                    a.settings.team = true;
                })));
            }
            bar = bar.child(tool("info", "Com'è la room", false, cx).on_click(does(cx, |a, _, _| a.talk.room = true)));
        }
        // Con un'altra azienda ci si chiama dopo essersi accettati.
        if with != me && !closed && outside.is_none_or(|o| o.bond == Bond::Open) {
            let my = s.me.as_ref().map_or("", |m| &m.name);
            let (title, only) = match group {
                Some(g) => (g.name.clone(), g.members.iter().filter(|m| *m != me).cloned().collect::<Vec<String>>()),
                None if with == EVERYONE => ("Chiamata del team".to_string(), vec![]),
                None => (format!("{my} e {name}"), vec![with.to_string()]),
            };
            let free = s.phase == Phase::Online && s.call.is_none();
            // In una room temporanea si entra e basta: non squilla a nessuno.
            let meeting = group.filter(|g| g.door.is_some()).map(|g| g.id.clone());
            let call = if meeting.is_some() { "Entra in chiamata" } else { "Chiama" };
            let call = tool("phone", call, false, cx).disabled(!free);
            bar = bar.child(call.on_click(does(cx, move |a, _, _| {
                a.with(|l| a.squad.call(l, title.clone(), only.clone(), meeting.clone()));
            })));
        }
        bar = bar.child(menu(
            tool("ellipsis", "Altro", false, cx),
            self.choices(s, with, sealed, kept, group, alone),
            cx,
        ));
        let mut top = kit::column().gap_2().px_4().py_1().border_b_1().border_color(c.line).child(bar);
        if let Some(f) = self.talk.find.clone() {
            let shape = Shape { hint: "Cerca nei messaggi".into(), focus: true, ..Shape::default() };
            let f = self.field("cerca", "Testo da cercare", &f, shape, w, cx, |a, t| {
                if let Some(f) = &mut a.talk.find {
                    *f = t;
                }
            });
            let close = button("Chiudi").on_click(does(cx, |a, _, _| a.talk.find = None));
            top = top.child(div().flex().gap_2().child(div().flex_1().child(f)).child(close));
        }
        let fresh = self.with(|l| l.book(|b| b.ring.fresh(with))).flatten().unwrap_or_default();
        if !fresh.is_empty() {
            let names: Vec<String> = fresh.iter().map(|t| s.title(t).unwrap_or("una persona nuova".into())).collect();
            let ok = with.to_string();
            let ok = button("Va bene").small().on_click(does(cx, move |a, _, _| {
                a.with(|l| l.book(|b| b.noted(&ok)));
            }));
            top = top.child(row().child(say(format!("Da adesso legge anche {}.", names.join(", ")))).child(ok));
        }
        let changed = self.with(|l| l.book(|b| b.ring.changed(with))).flatten().unwrap_or(false);
        if changed {
            top = top.child(alert(format!("La chiave di {name} è cambiata: di solito è un codice di recupero nuovo. Chiama per confrontare le cifre prima di fidarti."), cx));
        }
        if self.talk.digits || changed {
            let digits = self.with(|l| l.book(|b| b.ring.digits(with))).flatten().flatten();
            let none = "Le cifre ci sono quando tutti e due avete la cifratura attiva.";
            top = match &digits {
                Some(d) => top
                    .child(weak(
                        format!("Leggetevi a voce queste cifre. Se {name} vede le stesse, nessuno è in mezzo."),
                        cx,
                    ))
                    .child(div().text_size(u(18.0)).child(kit::copyable("cifre", d.clone()))),
                None => top.child(weak(none, cx)),
            };
            let mut foot = row();
            if let Some(d) = digits.filter(|_| changed) {
                let with = with.to_string();
                foot = foot.child(danger("Sono le stesse, mi fido").on_click(does(cx, move |a, _, _| {
                    let yes = a.with(|l| l.book(|b| b.trust(&with, &d))).flatten();
                    a.attempt(|_| {
                        yes.filter(|y| *y).map(drop).ok_or("le cifre sono appena cambiate: riguardale".into())
                    });
                })));
            }
            if self.talk.digits {
                foot = foot.child(button("Chiudi cifre").on_click(does(cx, |a, _, _| a.talk.digits = false)));
            }
            top = top.child(foot);
        }
        top = top.children(self.new_folder(with, w, cx));
        let Some(q) = self.talk.sure.clone() else { return top };
        let (text, yes) = match &q {
            Sure::Forget => ("Cancellare la conversazione da questo computer?", "Sì, cancella"),
            Sure::Purge => ("Cancellare dal server tutta la conversazione, per tutti?", "Sì, cancella per tutti"),
            Sure::Quit => ("Uscire dalla room? Non riceverai più i messaggi.", "Sì, esci"),
            Sure::Delete(_) => ("Eliminare il messaggio per tutti?", "Sì, elimina"),
        };
        let with = with.to_string();
        let yes = danger(yes).small().on_click(does(cx, move |a, _, _| {
            a.talk.sure = None;
            match q.clone() {
                Sure::Forget => drop(a.with(|l| l.book(|b| b.forget(&with)))),
                Sure::Purge => drop(a.with(|l| l.ask(Ask::Purge { with: with.clone() }))),
                Sure::Quit => {
                    a.with(|l| l.ask(Ask::Quit { group: with.clone() }));
                    a.talk.with = None;
                }
                Sure::Delete(to) => drop(a.attempt(|l| l.say(&with, Body::Delete { to }))),
            }
        }));
        let no = button("No").small().on_click(does(cx, |a, _, _| a.talk.sure = None));
        top.child(row().pb_1().child(say(text)).child(yes).child(no))
    }

    /// Il menu della conversazione.
    fn choices(
        &self,
        s: &State,
        with: &str,
        sealed: bool,
        kept: bool,
        group: Option<&Group>,
        alone: bool,
    ) -> Vec<Item> {
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let (rules, mine) = (&s.office.rules, &s.office.mine);
        type Which = fn(&mut video::chat::Wishes) -> &mut Vec<String>;
        let flip = |name: &'static str, on: bool, free: bool, which: Which| {
            let with = with.to_string();
            let f = kit::run(move |a, _, _| {
                a.with(|l| {
                    l.prefer(|w| {
                        let all = which(w);
                        all.retain(|k| *k != with);
                        if !on {
                            all.push(with.clone());
                        }
                    })
                });
            });
            Item::Tick(name.into(), on, free, f)
        };
        let ask = |q: Sure| kit::run(move |a, _, _| a.talk.sure = Some(q.clone()));
        let mut all = vec![flip("Silenziosa", mine.mute.iter().any(|k| k == with), true, |w| &mut w.mute)];
        if s.level >= 6 {
            all.push(self.folders(mine, with));
        }
        if rules.history == Rule::Choice {
            all.push(flip("Conserva sul server", mine.keeps(with), !mine.keep_all, |w| &mut w.keep));
        }
        let open = with == EVERYONE || group.is_some_and(|g| g.members.is_empty());
        if rules.seal == Rule::Choice && !open {
            all.push(flip("Cifra questa conversazione", mine.seals(with), !mine.seal_all, |w| &mut w.seal));
            let free = !mine.seals(with) && !s.office.sealed.iter().any(|k| k == with);
            if sealed && free {
                let with = with.to_string();
                all.push(go("Torna a scrivere in chiaro", move |a, _, _| {
                    a.with(|l| l.book(|b| b.relax(&with)));
                }));
            }
        }
        if alone && sealed {
            all.push(go("Confronta le cifre", |a, _, _| a.talk.digits = true));
        }
        if s.office.outsider(with).is_some_and(|o| o.bond == Bond::Open) {
            let tag = with.to_string();
            all.push(Item::Red(
                "Blocca".into(),
                kit::run(move |a, _, _| {
                    a.with(|l| l.ask(Ask::Bond { tag: tag.clone(), yes: false }));
                }),
            ));
        }
        if let Some(g) = group {
            if g.by == me {
                let g = g.clone();
                all.push(go("Modifica room", move |a, _, _| a.talk.group = Some(g.clone())));
            }
            all.push(Item::Go("Esci dalla room".into(), ask(Sure::Quit)));
        }
        all.extend([Item::Line, Item::Red("Cancella da qui".into(), ask(Sure::Forget))]);
        if kept {
            all.push(Item::Red("Cancella dal server".into(), ask(Sure::Purge)));
        }
        all
    }

    fn edit_group(&mut self, s: &State, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(g) = self.talk.group.clone() else { return div() };
        let me = s.me.as_ref().map_or("", |m| &*m.tag);
        let new = g.id.is_empty();
        fn change(a: &mut App, f: impl FnOnce(&mut Group)) {
            if let Some(g) = &mut a.talk.group {
                f(g)
            }
        }
        let shape = Shape { most: 60, focus: true, ..Shape::default() };
        let name = self.entry("gruppo", "Nome della room", &g.name, shape, w, cx, |a, t| change(a, |g| g.name = t));
        let mut form = kit::column().gap_4().w_full().max_w(u(560.0)).p_5();
        form = form.child(kit::title(if new { "Nuova room" } else { "Modifica room" })).child(name);
        form = form.children(self.door_form(s, &g, w, cx));
        let partner = s.office.partner(&g);
        let near = "In due, collegatevi direttamente senza passare dal server";
        let near = kit::check(near, g.direct == Some(true), cx, |a, on, _, _| change(a, |g| g.direct = Some(on)));
        let why = weak("È più veloce, ma i due si mostrano l'indirizzo di rete. Vale anche con un ospite.", cx);
        if partner.is_none() {
            form = form.child(kit::column().gap_1().child(near).child(why));
        }
        if new || !g.members.is_empty() {
            let mut all = row();
            for (tag, name) in
                s.contacts.iter().filter(|c| c.tag != me).map(|c| (&c.tag, &c.name)).chain(s.office.invitable(&g))
            {
                let (on, tag) = (g.members.contains(tag), tag.clone());
                all = all.child(kit::pick(SharedString::from(tag.clone()), name.clone(), on, cx, move |a, _, _| {
                    change(a, |g| match on {
                        true => g.members.retain(|t| *t != tag),
                        false => g.members.push(tag.clone()),
                    })
                }));
            }
            let t = match g.door {
                Some(_) => "Chi ne fa parte da subito. Gli altri del team possono entrare col codice.",
                None => "Chi ne fa parte. Senza scegliere nessuno è aperta a tutto il team.",
            };
            form = form.child(named(t, all, cx));
        } else {
            form = form.child(weak("È aperta a tutto il team.", cx));
        }
        let ready = !g.name.trim().is_empty() && s.phase == Phase::Online;
        let save = primary(if new { "Crea" } else { "Salva" }).disabled(!ready).on_click(does(cx, |a, _, _| {
            if let Some(group) = a.talk.group.take() {
                a.with(|l| l.ask(Ask::Group { group }));
            }
        }));
        let close = button("Lascia stare").on_click(does(cx, |a, _, _| a.talk.group = None));
        let form = form.child(row().child(save).child(close));
        div().flex_1().min_h_0().child(div().id("gruppo").size_full().overflow_y_scroll().child(form))
    }

    fn send_files(&mut self, with: &str, all: Vec<PathBuf>) {
        for f in all.into_iter().filter(|f| !f.as_os_str().is_empty()) {
            if !self.attempt(|l| l.send_file(with, f)) {
                break;
            }
        }
    }

    fn compose(&mut self, s: &State, with: &str, sealed: bool, w: &mut Window, cx: &mut Cx) -> Div {
        let c = colors(cx);
        if let Some(found) = self.talk.picking.as_ref().and_then(|p| p.try_recv().ok()) {
            self.talk.picking = None;
            self.send_files(with, found);
        }
        let mut all = kit::column().gap_2().px_4().pb_3().pt_1();
        if sealed && self.with(|l| l.book(|b| b.ring.public().is_none())).flatten().unwrap_or(false) {
            all = all.child(weak("Questa conversazione è cifrata: per scrivere serve il tuo codice di recupero, in Impostazioni, Privacy.", cx));
        }
        all = all.children(self.waiting(s, with, cx));
        if self.talk.recorder.is_some() {
            return all.child(self.recording(cx));
        }
        if self.talk.poll.is_some() {
            return all.child(self.new_poll(with, w, cx));
        }
        if let Some(a) = &self.talk.answer {
            let t = match a {
                Answer::Reply(_, of) => format!("Rispondi a: {of}"),
                Answer::Edit(_) => "Stai correggendo un messaggio".into(),
            };
            let stop = button("Annulla").small().on_click(does(cx, |a, w, _| {
                a.talk_key(&Keystroke::parse("escape").unwrap(), w);
            }));
            all = all.child(div().flex().items_center().gap_2().child(stop).child(weak(t, cx).truncate()));
        }
        let slot = self.talk.slot(with);
        let draft = self.talk.drafts.get(&slot).cloned().unwrap_or_default();
        // Chi si può nominare con quello che si sta scrivendo.
        let word = draft.rfind('@').map(|i| (i, draft[i + 1..].to_lowercase()));
        if let Some((i, q)) = word.filter(|(_, w)| !w.contains(['\n', ' ']) && w.chars().count() < 30) {
            let me = s.me.as_ref().map_or("", |m| &*m.tag);
            let far = s.office.visitors(with);
            let known = s.contacts.iter().filter(|c| c.tag != me).chain(&far).map(|c| c.name.as_str()).chain(["tutti"]);
            let found = known.filter(|n| n.to_lowercase().starts_with(&q)).take(5).map(|n| {
                let (with, text) = (with.to_string(), format!("{}@{n} ", &draft[..i]));
                button(format!("@{n}")).small().on_click(does(cx, move |a, _, _| {
                    a.talk.draft(&with, text.clone());
                }))
            });
            all = all.child(row().gap_1().children(found.collect::<Vec<_>>()));
        }
        let edit = matches!(self.talk.answer, Some(Answer::Edit(_)));
        let ready = !draft.trim().is_empty();
        let under = self.talk.view.under().is_some();
        let key = format!("messaggio-{slot}");
        let shape = Shape {
            hint: if under { "Rispondi qui sotto" } else { "Scrivi un messaggio, @ per nominare" }.into(),
            most: MAX_MESSAGE_CHARS,
            enter: Some(kit::run(|a, _, cx| a.send_draft(None, cx))),
            focus: true,
            ..Shape::default()
        };
        let to = with.to_string();
        let area = self.area(&key, "Messaggio", &draft, (1, 10), shape, w, cx, move |a, t| a.typing(&to, t));
        let area = area.appearance(false);
        let edge = if self.fields.focused(&key, w, cx) { c.accent } else { c.line };
        let smile =
            tool("face-slightly-smiling", "Emoji", false, cx).on_click(does(cx, |a, w, _| a.toggle("emoji", w)));
        let to = with.to_string();
        let smile = self.pop("emoji", smile, 316.0, w, cx, |_, _, cx| {
            smiles(cx, move |a, e| {
                let old = a.talk.drafts.get(&a.talk.slot(&to)).cloned().unwrap_or_default();
                a.talk.draft(&to, old + e);
            })
        });
        let clip = tool("paperclip", "Allega file", false, cx).disabled(self.talk.picking.is_some());
        let clip = clip.on_click(does(cx, |a, _, _| a.pick_files()));
        let poll = tool("chart-bar", "Sondaggio", false, cx).on_click(does(cx, |a, _, _| {
            a.talk.poll = Some((String::new(), vec![String::new(); 2], false));
        }));
        let to = with.to_string();
        let voice = tool("mic", "Messaggio vocale", false, cx).on_click(does(cx, move |a, _, _| {
            a.talk.recorder = Some((to.clone(), Recorder::start(a.squad.prefs.sound.clone())));
        }));
        let clock = tool("clock", "Manda più tardi", false, cx).disabled(!ready || edit);
        let clock = clock.on_click(does(cx, |a, w, _| a.toggle("quando", w)));
        let clock = self.pop("quando", clock, 330.0, w, cx, |a, w, cx| a.when_form(w, cx));
        let send = tool("send", if edit { "Correggi" } else { "Invia" }, ready, cx).disabled(!ready);
        let send = send.on_click(does(cx, |a, _, cx| a.send_draft(None, cx)));
        let task = tool("list-todo", "Attività", false, cx);
        let task = task.on_click(does(cx, |a, _, _| {
            a.talk.look(View::Tasks);
            a.talk.task = Some(Default::default());
        }));
        let mut tools = div().flex().flex_none().items_center().child(smile);
        if !under {
            tools = tools.child(clip).child(poll).when(s.level >= 6, |d| d.child(task)).child(voice);
        }
        let tools = tools.child(clock).child(send);
        // Un riquadro solo: il testo a sinistra, i comandi a destra.
        let one = div().flex().items_end().gap_1().p_1().rounded_xl().border_1().border_color(edge).bg(c.card);
        all.child(one.child(div().flex_1().min_w_0().child(area)).child(tools))
    }

    fn typing(&mut self, with: &str, t: String) {
        let some = !t.is_empty();
        self.talk.draft(with, t);
        if some && self.talk.typed.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.talk.typed = Some(Instant::now());
            self.with(|l| l.ask(Ask::Typing { to: with.into() }));
        }
    }

    fn pick_files(&mut self) {
        // Su macOS la finestra di scelta va creata qui, e aspettata altrove.
        let pick = rfd::AsyncFileDialog::new().pick_files();
        let ((tx, rx), wake) = (mpsc::channel(), self.waker.all());
        self.talk.picking = Some(rx);
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
            let found = rt.ok().and_then(|rt| rt.block_on(pick)).unwrap_or_default();
            let _ = tx.send(found.iter().map(|f| f.path().to_path_buf()).collect());
            wake();
        });
    }

    /// Manda quello che si è scritto, subito o a un'ora scelta.
    pub(super) fn send_draft(&mut self, at: Option<u64>, _: &Gpui) {
        let Some(with) = self.talk.with.clone() else { return };
        let text = self.talk.drafts.get(&self.talk.slot(&with)).map(|d| d.trim().to_string()).unwrap_or_default();
        if text.is_empty() {
            return;
        }
        let named = |l: &Lobby| {
            let s = l.state();
            chat::mentions(&text, &[&s.contacts[..], &s.office.visitors(&with)].concat())
        };
        let mentions = self.with(named).unwrap_or_default();
        let body = match &self.talk.answer {
            Some(Answer::Edit(to)) => Body::Edit { to: to.clone(), text },
            Some(Answer::Reply(to, _)) => self.talk.view.text(text, Some(to.clone()), mentions),
            None => self.talk.view.text(text, None, mentions),
        };
        let sent = self.attempt(|l| match at {
            Some(at) => l.say_later(&with, body, at),
            None => l.say(&with, body),
        });
        // Se non parte, quello che si è scritto resta lì.
        if sent {
            self.talk.drop_draft(&with);
            (self.talk.answer, self.talk.typed) = (None, None);
            self.talk.feed.scroll_to_end();
        }
    }

    /// Al posto del testo, mentre si registra un vocale. Va a chi si aveva davanti all'inizio.
    fn recording(&mut self, cx: &mut Cx) -> Div {
        let Some((to, r)) = &self.talk.recorder else { return div() };
        let (level, error) = r.status();
        if let Some(e) = error {
            let line = weak(e.clone(), cx);
            (self.talk.recorder, self.talk.error) = (None, Some(e));
            return div().child(line);
        }
        let n = r.since.elapsed().min(Recorder::LONG).as_secs();
        let name = self.with(|l| l.state().title(to)).flatten().unwrap_or("me".into());
        self.later(100);
        let send = primary("Manda vocale").on_click(does(cx, |a, _, _| {
            if let Some((to, r)) = a.talk.recorder.take() {
                a.attempt(|l| l.send_voice(&to, &r.finish()));
            }
        }));
        let stop = button("Butta via").on_click(does(cx, |a, _, _| a.talk.recorder = None));
        row()
            .child(div().size(u(10.0)).rounded_full().bg(colors(cx).danger))
            .child(say(format!("Vocale per {name}, {}:{:02}", n / 60, n % 60)))
            .child(div().w(u(80.0)).child(kit::progress("livello", level.sqrt())))
            .child(send)
            .child(stop)
    }

    fn new_poll(&mut self, with: &str, w: &mut Window, cx: &mut Cx) -> Div {
        let Some((question, options, many)) = &mut self.talk.poll else { return div() };
        // Un campo vuoto in più, finché servono.
        if options.len() < 10 && options.iter().all(|o| !o.trim().is_empty()) {
            options.push(String::new());
        }
        let (question, options, many) = (question.clone(), options.clone(), *many);
        let shape = Shape { most: 200, focus: true, ..Shape::default() };
        let mut form = kit::panel(cx).child(self.entry("domanda", "Domanda", &question, shape, w, cx, |a, t| {
            if let Some(p) = &mut a.talk.poll {
                p.0 = t;
            }
        }));
        for (i, o) in options.iter().enumerate() {
            let name = format!("Risposta {}", i + 1);
            let shape = Shape { most: 200, hint: name.clone().into(), ..Shape::default() };
            form = form.child(self.field(&format!("risposta-{i}"), name, o, shape, w, cx, move |a, t| {
                if let Some(o) = a.talk.poll.as_mut().and_then(|p| p.1.get_mut(i)) {
                    *o = t;
                }
            }));
        }
        let options: Vec<String> = options.iter().map(|o| o.trim().into()).filter(|o: &String| !o.is_empty()).collect();
        let ready = !question.trim().is_empty() && options.len() > 1;
        let body = Body::Poll { question: question.trim().into(), options, many };
        let with = with.to_string();
        let send = primary("Manda sondaggio").disabled(!ready).on_click(does(cx, move |a, _, _| {
            if a.attempt(|l| l.say(&with, body.clone())) {
                a.talk.poll = None;
            }
        }));
        let close = button("Lascia stare").on_click(does(cx, |a, _, _| a.talk.poll = None));
        form.child(kit::check("Si può scegliere più di una risposta", many, cx, |a, on, _, _| {
            if let Some(p) = &mut a.talk.poll {
                p.2 = on;
            }
        }))
        .child(row().child(send).child(close))
    }

    fn bubble(&mut self, b: &Bit, s: &Rc<Shared>, cx: &mut Cx) -> Div {
        if let Some(root) = &b.trace {
            return self.trace(b, &root.0, &root.1, cx);
        }
        let (m, c) = (&b.m, colors(cx));
        let faces = s.look.shows(Part::Avatars);
        let bubbles = s.look.shape == Drawn::Bubbles;
        let right = bubbles && m.mine;
        let fill = match (bubbles, m.mine) {
            (false, _) => transparent_black(),
            (_, true) => c.accent.opacity(0.18),
            _ => c.card,
        };
        let lit = m.names_me(&s.me) || self.talk.lit.as_ref().is_some_and(|l| l.0 == m.id);
        let id = SharedString::from(m.id.clone());
        let mut card = div().id(id.clone()).relative().min_w(u(120.0)).flex().flex_col().gap_1().rounded_lg().bg(fill);
        card = card.border_1().border_color(if lit { c.accent } else { transparent_black() });
        card = if bubbles { card.px_3().py_2().max_w(relative(0.8)) } else { card.w_full().py(u(2.0)).px_1() };
        card = self.words(b, s, card, cx);
        if m.content != Content::Gone {
            let (here, answer) = (m.id.clone(), Answer::Reply(m.id.clone(), m.preview()));
            card = card.on_hover(cx.listener(move |a, on: &bool, _, cx| {
                if *on && a.talk.over.as_ref() != Some(&here) {
                    a.talk.over = Some(here.clone());
                    cx.notify();
                }
            }));
            card = card.on_click(cx.listener(move |a, e: &ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    a.talk.answer = Some(answer.clone());
                    cx.notify();
                }
            }));
            if self.talk.over.as_ref() == Some(&m.id) {
                card = card.child(self.tools(m, s, cx));
            }
        }
        let mut line = div().flex().w_full().gap_2().when(right, |d| d.justify_end());
        if faces && !right {
            let side = div().flex_none().w(u(34.0));
            line =
                line.child(if b.same { side } else { side.child(person(&m.from.tag, &m.from.name, 34.0, None, cx)) });
        }
        let mut all = div().w_full().flex().flex_col().pt(u(if b.same { 3.0 } else { 10.0 }));
        if let Some(d) = &b.day {
            all = all.child(div().w_full().flex().justify_center().py_2().child(weak(d.clone(), cx)));
        }
        all.child(line.child(card))
    }

    /// Qualcuno ha risposto sotto un messaggio più in su.
    fn trace(&mut self, b: &Bit, root: &str, of: &str, cx: &mut Cx) -> Div {
        let c = colors(cx);
        let mut all = div().w_full().flex().flex_col().pt(u(8.0));
        if let Some(d) = &b.day {
            all = all.child(div().w_full().flex().justify_center().py_2().child(weak(d.clone(), cx)));
        }
        let who = if b.m.mine { "Tu" } else { &b.m.from.name };
        let text = format!("{who} sotto «{of}»: {}", b.m.preview());
        let (id, root) = (SharedString::from(b.m.id.clone()), root.to_string());
        let line = div().id(id).role(Role::Button).aria_label(text.clone()).test_support().cursor_pointer();
        let line = line.flex().items_center().gap_2().px_2().py_1().rounded_md().text_size(u(12.5)).text_color(c.soft);
        let line = line.hover(move |s| s.bg(c.accent.opacity(0.08))).focusable().tab_stop(true);
        let line = line.child(icon("messages-square", 14.0, c.accent)).child(div().min_w_0().truncate().child(text));
        all.child(line.on_click(does(cx, move |a, _, _| a.talk.look(View::Under(root.clone())))))
    }

    /// I comandi compaiono passando sul messaggio, senza spostare niente.
    fn tools(&mut self, m: &Message, s: &Rc<Shared>, cx: &mut Cx) -> Div {
        let c = colors(cx);
        let bar = div().absolute().top(u(-14.0)).right(u(6.0)).flex().items_center().occlude().rounded_lg();
        let mut bar = bar.bg(c.back).border_1().border_color(c.line).shadow_sm();
        if s.look.shows(Part::Quick) {
            for e in QUICK {
                let (with, to) = (s.with.clone(), m.id.clone());
                let b = Button::new(e).label(e).ghost().small().accessibility_label(e);
                bar = bar.child(b.on_click(does(cx, move |a, _, _| {
                    a.attempt(|l| l.say(&with, Body::React { to: to.clone(), emoji: e.into() }));
                })));
            }
        }
        let answer = Answer::Reply(m.id.clone(), m.preview());
        let reply = tool("reply", "Rispondi", false, cx).small();
        bar = bar.child(reply.on_click(does(cx, move |a, _, _| a.talk.answer = Some(answer.clone()))));
        if s.view.under().is_none() && m.under.is_none() {
            let below = tool("messages-square", "Rispondi qui sotto", false, cx).small();
            let id = m.id.clone();
            bar = bar.child(below.on_click(does(cx, move |a, _, _| a.talk.look(View::Under(id.clone())))));
        }
        let smile = tool("face-slightly-smiling-plus", "Reagisci", false, cx).small();
        let (key, id) = (format!("reagisci-{}", m.id), m.id.clone());
        let smile = smile.on_click(does(cx, move |a, w, _| a.toggle(&format!("reagisci-{id}"), w)));
        let open = self.open.as_ref().is_some_and(|o| o.1 == key);
        let mut hold = div().relative().child(smile);
        if open {
            let (with, to) = (s.with.clone(), m.id.clone());
            let all = smiles(cx, move |a, e| {
                a.attempt(|l| l.say(&with, Body::React { to: to.clone(), emoji: e.into() }));
            });
            let card = all.w(u(306.0)).p_2().rounded_xl().bg(c.back).border_1().border_color(c.line).shadow_lg();
            let card = card.occlude().on_mouse_down_out(cx.listener(|a, _, _, cx| {
                a.open = None;
                cx.notify();
            }));
            hold = hold.child(deferred(anchored().snap_to_window_with_margin(px(8.0)).child(card)).with_priority(2));
        }
        let more = tool("ellipsis", "Altro sul messaggio", false, cx).small();
        bar.child(hold).child(menu(more, self.about(m, s), cx))
    }

    /// Il menu di un messaggio.
    fn about(&self, m: &Message, s: &Rc<Shared>) -> Vec<Item> {
        let (id, with) = (m.id.clone(), s.with.clone());
        let text = format!("{}: {}", if m.mine { "Tu" } else { &m.from.name }, m.preview());
        let me = s.me.clone();
        let remind = super::later::soon().into_iter().map(|(name, at)| {
            let (text, me) = (text.clone(), me.clone());
            go(name, move |a, _, _| {
                a.attempt(|l| l.say_later(&me, Body::text(text.clone()), at));
            })
        });
        let mut all = vec![Item::More("Ricordamelo".into(), remind.collect())];
        let (to, on) = (id.clone(), !m.pinned);
        all.push(go(if on { "Fissa in alto" } else { "Togli dai fissati" }, move |a, _, _| {
            a.attempt(|l| l.say(&with, Body::Pin { to: to.clone(), on }));
        }));
        if s.new {
            let (id, with, on) = (id.clone(), s.with.clone(), s.saved.contains(&id));
            all.push(go(if on { "Togli dai salvati" } else { "Salva" }, move |a, _, _| {
                a.with(|l| l.prefer(|w| w.mark(&with, &id)));
            }));
        }
        if let Content::Text(t) = &m.content {
            let copy = t.clone();
            all.push(go("Copia", move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))));
            let to = s.to.iter().map(|(tag, name)| {
                let (tag, t) = (tag.clone(), t.clone());
                go(name.clone(), move |a, _, _| {
                    a.attempt(|l| l.say(&tag, Body::text(t.clone())));
                })
            });
            all.push(Item::More("Inoltra a".into(), to.collect()));
            if m.mine {
                let (with, id, t) = (s.with.clone(), id.clone(), t.clone());
                all.push(go("Correggi", move |a, _, _| {
                    a.talk.draft(&with, t.clone());
                    a.talk.answer = Some(Answer::Edit(id.clone()));
                }));
            }
        }
        if m.mine {
            let ask = kit::run(move |a, _, _| a.talk.sure = Some(Sure::Delete(id.clone())));
            all.extend([Item::Line, Item::Red("Elimina per tutti".into(), ask)]);
        }
        all
    }

    fn words(&mut self, b: &Bit, s: &Rc<Shared>, mut card: Stateful<Div>, cx: &mut Cx) -> Stateful<Div> {
        let (m, c) = (&b.m, colors(cx));
        let gone = m.content == Content::Gone;
        let mut info = vec![hour(m.at, s.look.clock)];
        if m.edited {
            info.push("corretto".into());
        }
        if m.mine && s.look.shows(Part::Ticks) && !gone {
            // In tanti non si sa di ognuno.
            let many = s.with == EVERYONE || is_group(&s.with);
            info.push(if many { m.tick.min_sent() } else { m.tick }.label().into());
        }
        if s.saved.contains(&m.id) {
            info.push("salvato".into());
        }
        if s.sealed && !m.sealed && !gone {
            info.push("in chiaro".into());
        }
        let info = weak(info.join(" · "), cx).text_size(u(11.0));
        let who = if m.mine { "Tu".to_string() } else { m.from.name.clone() };
        let head = div().flex().flex_wrap().items_baseline().gap_2();
        card = card.child(head.when(!b.same, |d| d.child(strong(who).text_size(u(13.0)))).child(info));
        if let Some((id, of)) = &b.quote {
            let t = of.as_ref().map_or("messaggio che qui non c'è".into(), |(w, t)| format!("{w}: {t}"));
            let q = div().id("citato").pl_2().border_l_2().border_color(c.accent).text_color(c.soft).truncate();
            let (id, some) = (id.clone(), of.is_some());
            let q = q.text_size(u(12.5)).child(say(t).truncate());
            card = card.child(q.when(some, |q| q.cursor_pointer()).on_click(does(cx, move |a, _, _| {
                if some {
                    (a.talk.jump, a.talk.find) = (Some(id.clone()), None);
                }
            })));
        }
        card = card.child(self.content(m, s, cx));
        if let Some((n, at)) = b.below {
            let n = if n == 1 { "1 risposta".into() } else { format!("{n} risposte") };
            let id = m.id.clone();
            let open = button(format!("{n}, ultima {}", hour(at, s.look.clock))).xsmall();
            let open = open.on_click(does(cx, move |a, _, _| a.talk.look(View::Under(id.clone()))));
            card = card.child(row().child(open));
        }
        if let Some(e) = &m.error {
            let (with, id) = (s.with.clone(), m.id.clone());
            let again = button("Riprova").small().on_click(does(cx, move |a, _, _| {
                a.attempt(|l| l.retry(&with, &id));
            }));
            card = card.child(row().child(say(format!("Non inviato: {e}")).text_color(c.danger)).child(again));
        }
        if m.reactions.is_empty() {
            return card;
        }
        card.child(row().gap_1().children(chat::reactions(m, &s.names).into_iter().map(|(e, who)| {
            let mine = m.reactions.get(&s.me) == Some(&e);
            let (with, to) = (s.with.clone(), m.id.clone());
            let (id, label) = (SharedString::from(e.clone()), format!("{e} {}", who.len()));
            let emoji = if mine { String::new() } else { e };
            let b = kit::pick(id, label, mine, cx, move |a, _, _| {
                a.attempt(|l| l.say(&with, Body::React { to: to.clone(), emoji: emoji.clone() }));
            });
            b.xsmall().rounded_full().tooltip(who.join(", "))
        })))
    }

    fn content(&mut self, m: &Message, s: &Rc<Shared>, cx: &mut Cx) -> AnyElement {
        let c = colors(cx);
        match &m.content {
            Content::Text(t) => text(format!("testo-{}", m.id), t, cx),
            Content::Gone => weak("Messaggio eliminato", cx).into_any_element(),
            Content::New => weak("Aggiorna l'app per vedere questo messaggio", cx).into_any_element(),
            Content::Locked(why) => weak(format!("Messaggio cifrato: {why}"), cx).into_any_element(),
            Content::Task { text, who, due } => {
                let to = who.as_ref().map(|w| s.names.get(w).cloned().unwrap_or_else(|| "qualcuno".into()));
                let done = m.done.as_ref().map(|w| s.names.get(w).cloned().unwrap_or_else(|| "Qualcuno".into()));
                self.task_row(m, text, to, due.as_deref(), done, &s.with, cx).into_any_element()
            }
            Content::Poll { question, options, many } => {
                let mine = m.votes.get(&s.me).cloned().unwrap_or_default();
                let total = m.votes.values().filter(|v| !v.is_empty()).count();
                let mut all = kit::column().gap_2().min_w(u(260.0)).child(strong(question.clone()));
                for (i, o) in options.iter().enumerate() {
                    let (on, n) = (mine.contains(&(i as u8)), m.count(i as u8));
                    let mut picks = if *many { mine.clone() } else { Vec::new() };
                    picks.retain(|p| *p != i as u8);
                    if !on {
                        picks.push(i as u8);
                    }
                    let (with, to) = (s.with.clone(), m.id.clone());
                    let part = if total > 0 { n as f32 / total as f32 } else { 0.0 };
                    let label = format!("{o} ({n})");
                    let b = div().id(("risposta", i)).role(Role::Button).aria_label(label.clone()).aria_selected(on);
                    let b = b.test_support().relative().overflow_hidden().cursor_pointer().rounded_md().px_2().py_1();
                    let b = b.border_1().border_color(if on { c.accent } else { c.line }).focusable().tab_stop(true);
                    let fill = div().absolute().left_0().top_0().bottom_0().w(relative(part));
                    let b = b.child(fill.bg(c.accent.opacity(0.18))).child(div().relative().child(label));
                    all = all.child(b.on_click(does(cx, move |a, _, _| {
                        a.attempt(|l| l.say(&with, Body::Vote { to: to.clone(), picks: picks.clone() }));
                    })));
                }
                let more = if *many { ", anche più di una risposta" } else { "" };
                all.child(weak(format!("Risposte: {total}{more}"), cx)).into_any_element()
            }
            Content::File { path: Some(p), voice: Some(n), .. } if p.is_file() => {
                let part = self.talk.player.as_ref().filter(|p| p.0 == m.id).map(|p| p.1.part());
                let (id, path) = (m.id.clone(), p.clone());
                let (drawing, name) = if part.is_some() { ("square", "Ferma") } else { ("play", "Ascolta") };
                let play = tool(drawing, name, part.is_some(), cx);
                let play = play.on_click(does(cx, move |a, _, _| a.hear(&id, &path)));
                let bar = div().w(u(180.0)).child(kit::progress("ascolto", part.unwrap_or(0.0)));
                let line = row().child(play).child(bar).child(weak(format!("{}:{:02}", n / 60, n % 60), cx));
                let all = kit::column().gap_1().child(line);
                let all = match &m.heard {
                    Some(t) => all.child(text(format!("sentito-{}", m.id), t, cx)),
                    None if s.writing.contains(&m.id) => all.child(weak("Lo sto trascrivendo…", cx)),
                    None => {
                        let (id, with) = (m.id.clone(), s.with.clone());
                        let b = button("Trascrivi").xsmall().tooltip("Lo fa questo computer");
                        all.child(row().child(b.on_click(does(cx, move |a, _, _| {
                            let speech = a.record.speech();
                            a.attempt(|l| {
                                let none = "prima scarica un modello: in Impostazioni, Audio, Trascrizione";
                                let (model, language) = speech.ok_or(none)?;
                                l.transcribe(&with, &id, model, language);
                                Ok(())
                            });
                        }))))
                    }
                };
                all.into_any_element()
            }
            Content::File { name, size, path, .. } => {
                let mut line = row().child(icon("file", 18.0, c.soft));
                line = line.child(say(format!("{name} ({})", chat::size(*size))));
                match path {
                    Some(p) if p.is_file() => {
                        // Un programma ricevuto non parte con un clic distratto.
                        if !chat::risky(name) {
                            let p = p.clone();
                            line = line.child(button("Apri").small().on_click(does(cx, move |a, _, _| {
                                a.attempt(|_| reveal(&p));
                            })));
                        }
                        let dir = p.parent().map(PathBuf::from).unwrap_or_default();
                        line = line.child(button("Cartella").small().on_click(does(cx, move |a, _, _| {
                            a.attempt(|_| reveal(&dir));
                        })));
                    }
                    Some(_) => line = line.child(weak("non c'è più", cx)),
                    None => {
                        let (with, id) = (s.with.clone(), m.id.clone());
                        line = line.child(button("Scarica").small().on_click(does(cx, move |a, _, _| {
                            a.with(|l| l.fetch(&with, &id));
                        })));
                    }
                }
                line.into_any_element()
            }
        }
    }

    /// Ascolta un vocale, o lo ferma.
    fn hear(&mut self, id: &str, path: &std::path::Path) {
        if self.talk.player.take().is_some_and(|p| p.0 == id) {
            return;
        }
        let read = || {
            let bytes = std::fs::read(path).map_err(|e| format!("il messaggio non si legge: {e}"))?;
            video::ogg::read(&bytes).map_err(|e| e.to_string())
        };
        match read() {
            Ok(p) => {
                let player = Player::start(p, self.squad.prefs.sound.clone(), self.waker.all());
                self.talk.player = Some((id.into(), player));
            }
            Err(e) => self.talk.error = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_i_link_web() {
        let t = "vedi https://a.it/b e\nhttp://c.it file:///etc smb://x";
        let found: Vec<&str> = links(t).into_iter().map(|r| &t[r]).collect();
        assert_eq!(found, ["https://a.it/b", "http://c.it"]);
    }

    #[test]
    fn la_lista_cambia_solo_dove_serve() {
        let v = |t: &str| t.chars().map(String::from).collect::<Vec<_>>();
        for (old, new) in [("abc", "abcd"), ("cd", "abcd"), ("abc", "ac"), ("", "ab"), ("aba", "abaa"), ("ab", "cd")] {
            let (old, new) = (v(old), v(new));
            let (range, count) = change(&old, &new).unwrap();
            let mut got = old.clone();
            got.splice(range.clone(), new[range.start..range.start + count].iter().cloned());
            assert_eq!(got, new);
        }
        assert_eq!(change(&v("ab"), &v("ab")), None);
    }
}
