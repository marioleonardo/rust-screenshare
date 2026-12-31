//! Ctrl+K: persone, room, messaggi e sezioni in un campo solo.

use super::kit::{colors, does, modal, u, weak, Shape};
use super::*;
use video::chat::{is_group, EVERYONE};
use video::look::rank;

#[derive(Default)]
pub struct Jump {
    query: Option<String>,
    at: usize,
    /// Invio premuto: si va dov'è il segno.
    pub go: bool,
    scroll: ScrollHandle,
}

#[derive(Clone)]
enum To {
    Tab(Tab),
    Talk(String, String),
    Message(String, String, String),
    Server(String),
}

struct Place {
    name: String,
    kind: String,
    to: To,
}

impl Jump {
    pub fn open(&mut self) {
        (self.query, self.at) = (Some(String::new()), 0);
    }

    /// Frecce, Invio ed Esc quando è aperto.
    pub fn key(&mut self, k: &Keystroke) -> bool {
        if self.query.is_none() || k.modifiers.modified() {
            return false;
        }
        match k.key.as_str() {
            "down" => self.at += 1,
            "up" => self.at = self.at.saturating_sub(1),
            "enter" => self.go = true,
            "escape" => self.query = None,
            _ => return false,
        }
        self.scroll.scroll_to_item(self.at);
        true
    }
}

impl App {
    fn places(&self, q: &str, look: &video::look::Look) -> Vec<Place> {
        let mut all: Vec<(usize, Place)> = Vec::new();
        let mut add = |name: &str, kind: &str, to: To| {
            if let Some(r) = rank(q, name) {
                all.push((r, Place { name: name.into(), kind: kind.into(), to }));
            }
        };
        let sites: Vec<_> = self.squad.all().iter().map(|l| (l, l.state(), self.squad.label(l))).collect();
        for (l, state, site) in &sites {
            let kind = |k: &str| if site.is_empty() { k.to_string() } else { format!("{k} · {site}") };
            let Some(me) = &state.me else { continue };
            for c in state.contacts.iter().filter(|c| c.tag != me.tag) {
                add(&c.name, &kind("Persona"), To::Talk(l.server.clone(), c.tag.clone()));
            }
            for o in &state.office.outside {
                add(&o.name, &kind("Altra azienda"), To::Talk(l.server.clone(), o.card.tag.clone()));
            }
            for g in &state.office.groups {
                add(&g.name, &kind("Room"), To::Talk(l.server.clone(), g.id.clone()));
            }
            add("Tutto il team", &kind("Room"), To::Talk(l.server.clone(), EVERYONE.into()));
            if !site.is_empty() {
                add(site, "Server", To::Server(l.server.clone()));
            }
        }
        for t in Tab::ALL.into_iter().filter(|t| t.shown(look)) {
            add(t.label(), "Sezione", To::Tab(t));
        }
        all.sort_by_key(|a| a.0);
        let mut all: Vec<Place> = all.into_iter().map(|a| a.1).take(8).collect();
        let q = q.trim().to_lowercase();
        if q.chars().count() < 2 {
            return all;
        }
        let mut found: Vec<(u64, Place)> = Vec::new();
        for (l, state, site) in &sites {
            let name = |w: &str| match w {
                EVERYONE => "Tutto il team".into(),
                w if is_group(w) => {
                    state.office.groups.iter().find(|g| g.id == w).map_or("Room di prima".into(), |g| g.name.clone())
                }
                w => state.title(w).unwrap_or_else(|| "Persona".into()),
            };
            l.book(|b| {
                let all = b.threads().iter().flat_map(|(w, t)| t.messages.iter().map(move |m| (w, m)));
                let mut all: Vec<_> = all.filter(|(_, m)| m.has(&q)).collect();
                all.sort_by_key(|(_, m)| std::cmp::Reverse(m.at));
                for (w, m) in all.into_iter().take(6) {
                    let kind = match site.as_str() {
                        "" => format!("Messaggio, {}", name(w)),
                        site => format!("Messaggio, {} · {site}", name(w)),
                    };
                    let to = To::Message(l.server.clone(), w.to_string(), m.id.clone());
                    found.push((m.at, Place { name: m.preview(), kind, to }));
                }
            });
        }
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        all.extend(found.into_iter().take(6).map(|f| f.1));
        all
    }

    pub(super) fn jump_there(&mut self, cx: &mut Cx) {
        self.jump.go = false;
        let Some(q) = self.jump.query.clone() else { return };
        let all = self.places(&q, &kit::look(cx));
        if let Some(p) = all.get(self.jump.at.min(all.len().saturating_sub(1))) {
            self.jump_to(p.to.clone());
        }
    }

    fn jump_to(&mut self, to: To) {
        (self.jump.query, self.jump.at) = (None, 0);
        match to {
            To::Tab(t) => self.tab = t,
            To::Server(server) => self.go_to(&server),
            To::Talk(server, tag) => {
                self.open_chat(&server, tag, None);
                self.tab = Tab::Chat;
            }
            To::Message(server, tag, id) => {
                self.open_chat(&server, tag, Some(id));
                self.tab = Tab::Chat;
            }
        }
    }

    pub(super) fn jump_window(&mut self, w: &mut Window, cx: &mut Cx) -> Option<impl IntoElement> {
        let q = self.jump.query.clone()?;
        let c = colors(cx);
        let shape = Shape { hint: "Persone, room, messaggi, sezioni".into(), focus: true, ..Shape::default() };
        let field = self.field("vai", "Cerca", &q, shape, w, cx, |a, t| (a.jump.query, a.jump.at) = (Some(t), 0));
        let all = self.places(&q, &kit::look(cx));
        self.jump.at = self.jump.at.min(all.len().saturating_sub(1));
        let mut list = div().id("trovati").max_h(u(420.0)).overflow_y_scroll().track_scroll(&self.jump.scroll);
        if all.is_empty() {
            list = list.child(weak("Niente con questo nome.", cx));
        }
        for (i, p) in all.into_iter().enumerate() {
            let on = i == self.jump.at;
            let r =
                div().id(("posto", i)).role(Role::Button).aria_label(p.name.clone()).aria_selected(on).test_support();
            let r = r.flex().items_center().gap_3().px_3().h(u(38.0)).rounded_lg().cursor_pointer();
            let r = r.when(on, |d| d.bg(c.accent.opacity(0.16))).hover(move |s| s.bg(c.accent.opacity(0.1)));
            let r = r.child(div().flex_1().min_w_0().truncate().child(p.name)).child(weak(p.kind, cx).flex_none());
            list = list.child(r.on_click(does(cx, move |a, _, _| a.jump_to(p.to.clone()))));
        }
        let all = div().flex().flex_col().gap_2().child(field).child(list);
        Some(modal(540.0, true, w, cx, |a| a.jump.query = None, all))
    }
}
