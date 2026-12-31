//! Come si tengono in ordine le chat: cartelle, messaggi salvati, attività, bozze.

use super::kit::{
    self, alert, button, colors, does, go, icon, named, pill, primary, row, say, tool, u, weak, Item, Shape,
};
use super::*;
use crate::chat::{Message, View};
use crate::team::{Phase, State};
use gpui_kit::component::{Disableable, Sizable};
use jiff::civil::Date;
use jiff::{ToSpan, ZonedDateTime};
use video::chat::{Body, Wishes, EVERYONE, MAX_MESSAGE_CHARS};

#[derive(Clone, PartialEq)]
pub enum Shelf {
    Folder(String),
    Saved,
}

impl Shelf {
    pub fn holds(&self, w: &Wishes, with: &str) -> bool {
        match self {
            Shelf::Folder(n) => w.folders.iter().any(|f| f.name == *n && f.chats.iter().any(|c| c == with)),
            Shelf::Saved => false,
        }
    }
}

/// Una cosa da fare che si sta scrivendo.
#[derive(Clone, Default)]
pub struct Chore {
    text: String,
    who: Option<String>,
    due: Option<Date>,
}

fn today() -> Date {
    ZonedDateTime::now().date()
}

impl App {
    /// Le bozze si salvano un attimo dopo che si è smesso di scrivere.
    pub(super) fn keep_drafts(&mut self) {
        if !self.talk.loaded {
            if let Some(old) = self.with(|l| l.book(|b| b.drafts())).flatten() {
                self.talk.loaded = true;
                for (k, v) in old {
                    self.talk.drafts.entry(k).or_insert(v);
                }
            }
        }
        match self.talk.stale {
            Some(t) if t.elapsed() > Duration::from_millis(900) => {
                self.talk.stale = None;
                let mut all = self.talk.drafts.clone();
                // Quella di una correzione non è una bozza.
                if let (Some(super::talk::Answer::Edit(_)), Some(w)) = (&self.talk.answer, &self.talk.with) {
                    all.remove(&self.talk.slot(w));
                }
                self.with(|l| l.book(|b| b.keep_drafts(&all)));
            }
            Some(_) => self.later(1000),
            None => {}
        }
    }

    pub(super) fn shelves(&self, here: &Lobby, cx: &mut Cx) -> Vec<gpui_kit::component::button::Button> {
        let mine = here.state().office.mine;
        let mut all: Vec<Shelf> = mine.folders.iter().map(|f| Shelf::Folder(f.name.clone())).collect();
        all.extend((!mine.saved.is_empty()).then_some(Shelf::Saved));
        let one = |s: Shelf| {
            let on = self.talk.shelf.as_ref() == Some(&s);
            let name = match &s {
                Shelf::Folder(n) => n.clone(),
                Shelf::Saved => "Salvati".into(),
            };
            pill(name, on, cx, move |a, _, _| a.talk.shelf = (!on).then(|| s.clone())).rounded_full().xsmall()
        };
        all.into_iter().map(one).collect()
    }

    /// I messaggi salvati, dall'ultimo.
    pub(super) fn saved(&self, here: &Lobby, cx: &mut Cx) -> Vec<AnyElement> {
        let s = here.state();
        let c = colors(cx);
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let read = |b: &mut crate::chat::Book| {
            let all = s.office.mine.saved.iter().rev();
            all.map(|k| (k.clone(), b.thread(&k.with).and_then(|t| t.find(&k.id)).cloned())).collect::<Vec<_>>()
        };
        let all = here.book(read).unwrap_or_default();
        if all.is_empty() {
            return vec![weak("Nessun messaggio salvato.", cx).p_2().into_any_element()];
        }
        let row = |(k, m): (video::chat::Mark, Option<Message>)| {
            let place = match &k.with {
                w if *w == me => "Note per me".into(),
                w if w == EVERYONE => "Tutto il team".into(),
                w => s.title(w).unwrap_or_else(|| "Conversazione di prima".into()),
            };
            let text = m.as_ref().map_or("Messaggio che qui non c'è".into(), |m| m.preview());
            let who = m.map(|m| if m.mine { "Tu".into() } else { m.from.name }).unwrap_or_default();
            let (server, id) = (here.server.clone(), k.id.clone());
            let drop = tool("x", "Togli dai salvati", false, cx).small().on_click(does(cx, move |a, _, _| {
                a.with(|l| l.prefer(|w| w.mark("", &id)));
            }));
            let open = div().id(SharedString::from(k.id.clone())).role(Role::Button).aria_label(text.clone());
            let open = open.test_support().flex_1().min_w_0().px_2().py_1().rounded_lg().cursor_pointer();
            let open = open.focusable().tab_stop(true).hover(move |s| s.bg(c.accent.opacity(0.08)));
            let open = open.child(weak(format!("{who} · {place}"), cx).truncate()).child(say(text).truncate());
            let open = open.on_click(does(cx, move |a, _, _| {
                a.open_chat(&server, k.with.clone(), Some(k.id.clone()));
            }));
            div().flex().flex_none().items_center().gap_1().child(open).child(drop).into_any_element()
        };
        all.into_iter().map(row).collect()
    }

    /// In quali cartelle sta una conversazione.
    pub(super) fn folders(&self, mine: &Wishes, with: &str) -> Item {
        let one = |f: &video::chat::Folder| {
            let (name, with) = (f.name.clone(), with.to_string());
            kit::tick(f.name.clone(), f.chats.iter().any(|c| c == with.as_str()), move |a, _, _| {
                a.with(|l| l.prefer(|w| w.file(&name, &with)));
                a.tidy_shelf();
            })
        };
        let mut all: Vec<Item> = mine.folders.iter().map(one).collect();
        if mine.folders.len() < video::chat::MAX_FOLDERS {
            all.push(go("Nuova cartella", |a, _, _| a.talk.folder = Some(String::new())));
        }
        Item::More("Cartella".into(), all)
    }

    /// Una cartella svuotata sparisce, e con lei la scelta.
    fn tidy_shelf(&mut self) {
        let mine = self.with(|l| l.state().office.mine).unwrap_or_default();
        self.talk.shelf.take_if(|s| matches!(s, Shelf::Folder(n) if !mine.folders.iter().any(|f| f.name == *n)));
    }

    pub(super) fn new_folder(&mut self, with: &str, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let name = self.talk.folder.clone()?;
        let shape = Shape { hint: "Clienti, Progetti…".into(), most: 40, focus: true, ..Shape::default() };
        let field = self.field("cartella", "Nome della cartella", &name, shape, w, cx, |a, t| a.talk.folder = Some(t));
        let (with, name) = (with.to_string(), name.trim().to_string());
        let save = primary("Crea").disabled(name.is_empty()).on_click(does(cx, move |a, _, _| {
            a.talk.folder = None;
            a.with(|l| {
                l.prefer(|w| {
                    if !w.folders.iter().any(|f| f.name == name && f.chats.contains(&with)) {
                        w.file(&name, &with);
                    }
                })
            });
        }));
        let close = button("Lascia stare").on_click(does(cx, |a, _, _| a.talk.folder = None));
        Some(row().pb_1().child(div().flex_1().min_w_0().child(field)).child(save).child(close))
    }

    /// Cosa si sta guardando, quando non sono tutti i messaggi.
    pub(super) fn view_bar(&mut self, cx: &mut Cx) -> Option<Div> {
        let c = colors(cx);
        if self.talk.view == View::All {
            return None;
        }
        let back = tool("arrow-left", "Torna ai messaggi", false, cx);
        let bar = div().flex().flex_none().items_center().gap_2().px_4().py_1().border_b_1().border_color(c.line);
        let bar = bar.bg(c.card).child(back.on_click(does(cx, |a, _, _| a.talk.look(View::All))));
        if self.talk.view.under().is_some() {
            return Some(bar.child(icon("messages-square", 14.0, c.soft)).child(say("Risposte sotto un messaggio")));
        }
        let one = |name: &'static str, v: View| {
            let on = self.talk.view == v;
            pill(name, on, cx, move |a, _, _| a.talk.look(v.clone())).rounded_full().xsmall()
        };
        Some(bar.child(one("Attività", View::Tasks)).child(one("File", View::Files)))
    }

    /// Una cosa da fare, con la casella per segnarla.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn task_row(
        &mut self,
        m: &Message,
        text: &str,
        to: Option<String>,
        due: Option<&str>,
        done: Option<String>,
        with: &str,
        cx: &mut Cx,
    ) -> Div {
        let (with, id, on) = (with.to_string(), m.id.clone(), done.is_some());
        let tick = kit::check(text.to_string(), on, cx, move |a, on, _, _| {
            let picks = if on { vec![0] } else { vec![] };
            a.attempt(|l| l.say(&with, Body::Vote { to: id.clone(), picks }));
        });
        let mut notes: Vec<String> =
            to.map(|t| if t == "Tu" { "Per te".into() } else { format!("Per {t}") }).into_iter().collect();
        let day = due.and_then(|d| d.parse::<Date>().ok());
        notes.extend(day.map(|d| format!("entro {}", super::agenda::long(d))));
        notes.extend(done.map(|w| format!("fatta, segnata da {}", if w == "Tu" { "te" } else { &w })));
        let late = !on && day.is_some_and(|d| d < today());
        let notes = notes.join(" · ");
        let all = kit::column().gap_1().min_w(u(220.0)).child(tick);
        match notes.is_empty() {
            true => all,
            false if late => all.child(alert(format!("{notes}, scaduta"), cx)),
            false => all.child(weak(notes, cx)),
        }
    }

    pub(super) fn new_task(&mut self, s: &State, with: &str, w: &mut Window, cx: &mut Cx) -> Div {
        let foot = kit::column().px_4().pb_3().pt_1();
        if s.level < 6 {
            return foot.child(weak("Per le attività va aggiornato il server.", cx));
        }
        let Some(t) = self.talk.task.clone() else {
            let new = primary("Nuova attività").on_click(does(cx, |a, _, _| a.talk.task = Some(Chore::default())));
            return foot.child(row().child(new));
        };
        fn change(a: &mut App, f: impl FnOnce(&mut Chore)) {
            if let Some(t) = &mut a.talk.task {
                f(t)
            }
        }
        let shape = Shape { most: MAX_MESSAGE_CHARS, focus: true, ..Shape::default() };
        let what = self.entry("attivita", "Cosa c'è da fare", &t.text, shape, w, cx, |a, x| change(a, |t| t.text = x));
        // Chi c'è in questa conversazione.
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let group = s.office.groups.iter().find(|g| g.id == with).filter(|g| !g.members.is_empty());
        let open = with == EVERYONE || video::chat::is_group(with) && group.is_none();
        let there = |tag: &str| open || tag == with || group.is_some_and(|g| g.members.iter().any(|m| m == tag));
        let mut all = vec![(None, "Di chi la prende".to_string()), (Some(me.clone()), "Me".into())];
        let others = s.contacts.iter().filter(|c| c.tag != me && there(&c.tag));
        all.extend(others.map(|c| (Some(c.tag.clone()), c.name.clone())));
        let now = all.iter().find(|p| p.0 == t.who).map(|p| p.1.clone()).unwrap_or_default();
        let who = all
            .into_iter()
            .map(|(tag, name)| kit::tick(name, tag == t.who, move |a, _, _| change(a, |t| t.who = tag.clone())));
        let who = kit::choose("chi", now, who.collect(), cx);
        let step = |n: i64| {
            does(cx, move |a: &mut App, _, _| {
                change(a, |t| t.due = t.due.map(|d| d.checked_add(n.days()).unwrap_or(d).max(today())));
            })
        };
        let mut when = row().child(kit::check("Entro", t.due.is_some(), cx, |a, on, _, _| {
            change(a, |t| t.due = on.then(|| today().tomorrow().unwrap_or(today())));
        }));
        if let Some(d) = t.due {
            when = when.child(tool("chevron-left", "Giorno prima", false, cx).on_click(step(-1)));
            when = when.child(say(super::agenda::long(d)));
            when = when.child(tool("chevron-right", "Giorno dopo", false, cx).on_click(step(1)));
        }
        let ready = !t.text.trim().is_empty() && s.phase == Phase::Online;
        let to = with.to_string();
        let send = primary("Aggiungi").disabled(!ready).on_click(does(cx, move |a, _, _| {
            let Some(t) = a.talk.task.clone() else { return };
            let body = Body::Task { text: t.text.trim().into(), who: t.who, due: t.due.map(|d| d.to_string()) };
            if a.attempt(|l| l.say(&to, body)) {
                a.talk.task = None;
            }
        }));
        let close = button("Lascia stare").on_click(does(cx, |a, _, _| a.talk.task = None));
        let form = kit::panel(cx).child(what).child(row().items_end().child(named("Di chi è", who, cx)).child(when));
        foot.child(form.child(row().child(send).child(close)))
    }
}
