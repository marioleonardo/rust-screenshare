//! Le persone dell'organizzazione, per chi le amministra.

use super::kit::{alert, button, danger, does, go, menu, person, primary, row, strong, weak, Item, Shape};
use super::*;
use crate::team::State;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Sizable};
use video::admin::{Act, Company, Member};
use video::team::Ask;

/// Cosa si sta per eliminare, col nome da riscrivere.
#[derive(Clone)]
struct Doomed {
    act: fn(String, String, String) -> Act,
    id: String,
    name: String,
    what: &'static str,
    typed: String,
}

#[derive(Default)]
pub struct People {
    asked: bool,
    waiting: bool,
    /// Organizzazione scelta; vuota = la propria.
    org: String,
    search: String,
    adding: bool,
    name: String,
    surname: String,
    email: String,
    admin: bool,
    company: String,
    doomed: Option<Doomed>,
}

fn most(n: usize) -> Shape {
    Shape { most: n, ..Shape::default() }
}

impl App {
    fn admin(&mut self, act: Act) {
        self.setup.people.waiting = true;
        self.with(|l| {
            l.forget_ruled();
            l.ask(Ask::Admin { act });
        });
    }

    pub(super) fn show_people(&mut self, s: &State, w: &mut Window, cx: &mut Cx) -> Div {
        let mut page = kit::column().gap_4();
        if !std::mem::replace(&mut self.setup.people.asked, true) {
            self.admin(Act::List { org: String::new() });
        }
        if let Some((m, ok)) = &s.ruled {
            let p = &mut self.setup.people;
            if p.waiting && *ok {
                // Fatto: si ricomincia da un modulo vuoto.
                let (org, search) = (std::mem::take(&mut p.org), std::mem::take(&mut p.search));
                *p = People { asked: true, org, search, ..People::default() };
            }
            p.waiting = false;
            page = match ok {
                _ if m.is_empty() => page,
                true => page.child(say(m.clone())),
                false => page.child(alert(m.clone(), cx)),
            };
        }
        let waiting = self.setup.people.waiting;
        let Some(d) = &s.desk else { return page.when(waiting, |p| p.child(Spinner::new())) };
        self.setup.people.org.clone_from(&d.org);
        if let Some(d) = self.setup.people.doomed.clone() {
            return page.child(self.sure(&d, w, cx));
        }
        if d.owner {
            page = page.child(self.companies(&d.companies, w, cx)).child(kit::line(cx));
        }
        page = page.child(self.add_person(w, cx)).child(kit::line(cx));
        page = page.child(strong(format!("Persone ({})", d.people.len())));
        if d.people.len() > 8 {
            let q = self.setup.people.search.clone();
            page = page.child(
                self.entry("persona", "Cerca una persona", &q, most(80), w, cx, |a, t| a.setup.people.search = t),
            );
        }
        let q = self.setup.people.search.to_lowercase();
        let fits = |m: &&Member| m.name.to_lowercase().contains(&q) || m.email.to_lowercase().contains(&q);
        page.children(d.people.iter().filter(fits).map(|m| self.member(m, cx)))
    }

    fn companies(&mut self, all: &[Company], w: &mut Window, cx: &mut Cx) -> Div {
        let mine = self.setup.people.org.clone();
        let mut list = row();
        for c in all {
            let org = c.id.clone();
            list = list.child(kit::pick(
                SharedString::from(c.id.clone()),
                c.name.clone(),
                c.id == mine,
                cx,
                move |a, _, _| a.admin(Act::List { org: org.clone() }),
            ));
        }
        let name = self.setup.people.company.clone();
        let new = self
            .entry("organizzazione", "Nuova organizzazione", &name, most(80), w, cx, |a, t| a.setup.people.company = t);
        let ready = !name.trim().is_empty() && !self.setup.people.waiting;
        let add = button("Crea organizzazione").disabled(!ready);
        let add = add.on_click(does(cx, move |a, _, _| a.admin(Act::AddCompany { name: name.clone() })));
        let mut page = kit::column().child(strong("Organizzazioni")).child(list).child(new).child(row().child(add));
        if let Some(c) = all.iter().find(|c| c.id == mine && !c.main) {
            let name = c.name.clone();
            page =
                page.child(row().child(button(format!("Elimina {}…", c.name)).on_click(does(cx, move |a, _, _| {
                    a.setup.people.doomed = Some(Doomed {
                        act: |org, _, confirm| Act::RemoveCompany { org, confirm },
                        id: String::new(),
                        name: name.clone(),
                        what: "Si eliminano l'organizzazione e tutte le sue persone, anche da Zitadel.",
                        typed: String::new(),
                    });
                }))));
        }
        page
    }

    fn add_person(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let p = &self.setup.people;
        if !p.adding {
            let add = primary("Aggiungi una persona").disabled(p.waiting);
            return row().child(add.on_click(does(cx, |a, _, _| a.setup.people.adding = true)));
        }
        let (name, surname, email, admin) = (p.name.clone(), p.surname.clone(), p.email.clone(), p.admin);
        let full = [&name, &surname, &email].iter().all(|t| !t.trim().is_empty()) && !p.waiting;
        let form = kit::column().child(strong("Aggiungi una persona"));
        let form = form
            .child(self.entry("nome", "Nome", &name, most(80), w, cx, |a, t| a.setup.people.name = t))
            .child(self.entry("cognome", "Cognome", &surname, most(80), w, cx, |a, t| a.setup.people.surname = t))
            .child(self.entry("email", "Indirizzo di posta", &email, most(200), w, cx, |a, t| a.setup.people.email = t))
            .child(kit::check("È un amministratore", admin, cx, |a, on, _, _| a.setup.people.admin = on))
            .child(weak("Riceverà un invito per scegliere la password.", cx));
        let send = primary("Manda l'invito").disabled(!full).on_click(does(cx, move |a, _, _| {
            let (org, name, surname) = (a.setup.people.org.clone(), name.clone(), surname.clone());
            a.admin(Act::AddPerson { org, name, surname, email: email.clone(), admin });
        }));
        let stop = button("Lascia stare").on_click(does(cx, |a, _, _| a.setup.people.adding = false));
        form.child(row().child(send).child(stop))
    }

    fn member(&mut self, m: &Member, cx: &mut Cx) -> impl IntoElement {
        let mut notes = Vec::new();
        notes.extend(m.admin.then_some("amministratore"));
        notes.extend((!m.active).then_some("disattivato"));
        notes.extend((m.active && m.waiting).then_some("invito in attesa"));
        notes.extend((!m.enters && !m.admin).then_some("senza permesso di entrare"));
        let info = weak([&[m.email.as_str()][..], &notes].concat().join(" · "), cx);
        let text = div().flex_1().min_w_0().child(say(m.name.clone())).child(info);
        let line = div().id(SharedString::from(m.id.clone())).flex().items_center().gap_3();
        let line = line.child(person(&m.id, &m.name, 34.0, None, cx)).child(text);
        if m.locked {
            return line;
        }
        let act = |name: &'static str, f: fn(String, String, bool) -> Act, on: bool| {
            let user = m.id.clone();
            go(name, move |a, _, _| {
                let org = a.setup.people.org.clone();
                a.admin(f(org, user.clone(), on));
            })
        };
        let admin = if m.admin { "Togli da amministratore" } else { "Fai amministratore" };
        let mut all = vec![act(admin, |org, user, on| Act::SetAdmin { org, user, on }, !m.admin)];
        if m.waiting {
            all.push(act("Rimanda l'invito", |org, user, _| Act::Invite { org, user }, true));
        }
        let active = if m.active { "Disattiva" } else { "Riattiva" };
        all.push(act(active, |org, user, on| Act::Active { org, user, on }, !m.active));
        let (id, name) = (m.id.clone(), m.name.clone());
        let doom = kit::run(move |a, _, _| {
            a.setup.people.doomed = Some(Doomed {
                act: |org, user, confirm| Act::Remove { org, user, confirm },
                id: id.clone(),
                name: name.clone(),
                what: "L'accesso si elimina anche da Zitadel, e non si può tornare indietro.",
                typed: String::new(),
            });
        });
        all.extend([Item::Line, Item::Red("Elimina…".into(), doom)]);
        let b = Button::new("gestisci").label("Gestisci").outline().small().disabled(self.setup.people.waiting);
        line.child(menu(b.accessibility_label(format!("Gestisci {}", m.name)), all, cx))
    }

    fn sure(&mut self, d: &Doomed, w: &mut Window, cx: &mut Cx) -> Div {
        let ask = format!("Per confermare scrivi: {}", d.name);
        let field = self.field("conferma", ask.clone(), &d.typed, most(80), w, cx, |a, t| {
            if let Some(d) = &mut a.setup.people.doomed {
                d.typed = t;
            }
        });
        let ready = d.typed.trim() == d.name && !self.setup.people.waiting;
        let one = d.clone();
        let yes = danger("Elimina").disabled(!ready).on_click(does(cx, move |a, _, _| {
            let org = a.setup.people.org.clone();
            a.admin((one.act)(org, one.id.clone(), one.typed.clone()));
        }));
        let no = button("Lascia stare").on_click(does(cx, |a, _, _| a.setup.people.doomed = None));
        let page = kit::column().child(strong(format!("Eliminare {}?", d.name))).child(say(d.what));
        page.child(kit::named(ask, field, cx).w_full()).child(row().child(yes).child(no))
    }
}
