//! Le persone dell'organizzazione, per chi le amministra.

use super::*;
use crate::team::State;
use video::admin::{Act, Company, Member};
use video::team::Ask;

/// Cosa si sta per eliminare, col nome da riscrivere.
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

fn field(ui: &mut egui::Ui, name: &str, text: &mut String, most: usize) -> egui::Response {
    let label = ui.weak(name);
    ui.add(egui::TextEdit::singleline(text).char_limit(most)).labelled_by(label.id)
}

impl People {
    fn send(&mut self, l: &Lobby, act: Act) {
        self.waiting = true;
        l.forget_ruled();
        l.ask(Ask::Admin { act });
    }

    pub fn show(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State) {
        if !std::mem::replace(&mut self.asked, true) {
            self.send(l, Act::List { org: String::new() });
        }
        if let Some((m, ok)) = &s.ruled {
            if self.waiting && *ok {
                // Fatto: si ricomincia da un modulo vuoto.
                let (org, search) = (std::mem::take(&mut self.org), std::mem::take(&mut self.search));
                *self = People { asked: true, org, search, ..People::default() };
            }
            self.waiting = false;
            match ok {
                _ if m.is_empty() => {}
                true => drop(ui.label(m)),
                false => alert(ui, m),
            }
        }
        let Some(d) = &s.desk else {
            if self.waiting {
                ui.spinner();
            }
            return;
        };
        self.org.clone_from(&d.org);
        if self.doomed.is_some() {
            return self.sure(ui, l);
        }
        ui.add_enabled_ui(!self.waiting, |ui| {
            if d.owner {
                self.companies(ui, l, &d.companies);
                ui.separator();
            }
            self.add(ui, l);
            ui.separator();
            ui.strong(format!("Persone ({})", d.people.len()));
            if d.people.len() > 8 {
                field(ui, "Cerca una persona", &mut self.search, 80);
            }
            let q = self.search.to_lowercase();
            let fits = |m: &&Member| m.name.to_lowercase().contains(&q) || m.email.to_lowercase().contains(&q);
            for m in d.people.iter().filter(fits) {
                self.one(ui, l, m);
            }
        });
    }

    fn companies(&mut self, ui: &mut egui::Ui, l: &Lobby, all: &[Company]) {
        ui.strong("Organizzazioni");
        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            for c in all {
                if ui.selectable_label(c.id == self.org, &c.name).clicked() {
                    open = Some(c.id.clone());
                }
            }
        });
        if let Some(org) = open {
            self.send(l, Act::List { org });
        }
        ui.horizontal_wrapped(|ui| {
            field(ui, "Nuova organizzazione", &mut self.company, 80);
            let ready = !self.company.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("Crea organizzazione")).clicked() {
                self.send(l, Act::AddCompany { name: self.company.clone() });
            }
        });
        if let Some(c) = all.iter().find(|c| c.id == self.org && !c.main) {
            if ui.button(format!("Elimina {}…", c.name)).clicked() {
                self.doomed = Some(Doomed {
                    act: |org, _, confirm| Act::RemoveCompany { org, confirm },
                    id: String::new(),
                    name: c.name.clone(),
                    what: "Si eliminano l'organizzazione e tutte le sue persone, anche da Zitadel.",
                    typed: String::new(),
                });
            }
        }
    }

    fn add(&mut self, ui: &mut egui::Ui, l: &Lobby) {
        if !self.adding {
            self.adding = ui.add(primary(ui, "Aggiungi una persona")).clicked();
            return;
        }
        ui.strong("Aggiungi una persona");
        field(ui, "Nome", &mut self.name, 80);
        field(ui, "Cognome", &mut self.surname, 80);
        field(ui, "Indirizzo di posta", &mut self.email, 200);
        ui.checkbox(&mut self.admin, "È un amministratore");
        ui.weak("Riceverà un invito per scegliere la password.");
        ui.horizontal(|ui| {
            let full = [&self.name, &self.surname, &self.email].iter().all(|t| !t.trim().is_empty());
            if ui.add_enabled(full, primary(ui, "Manda l'invito")).clicked() {
                let act = Act::AddPerson {
                    org: self.org.clone(),
                    name: self.name.clone(),
                    surname: self.surname.clone(),
                    email: self.email.clone(),
                    admin: self.admin,
                };
                self.send(l, act);
            }
            self.adding = !ui.button("Lascia stare").clicked();
        });
    }

    fn one(&mut self, ui: &mut egui::Ui, l: &Lobby, m: &Member) {
        let (org, user) = (self.org.clone(), m.id.clone());
        let c = parts::colors(ui);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            parts::avatar(ui.painter(), r.center(), 32.0, &m.id, &m.name, None, &c);
            ui.vertical(|ui| {
                let mut notes = Vec::new();
                notes.extend(m.admin.then_some("amministratore"));
                notes.extend((!m.active).then_some("disattivato"));
                notes.extend((m.active && m.waiting).then_some("invito in attesa"));
                notes.extend((!m.enters && !m.admin).then_some("senza permesso di entrare"));
                ui.label(&m.name);
                ui.weak([&[m.email.as_str()][..], &notes].concat().join(" · "));
            });
            if m.locked {
                return;
            }
            ui.menu_button("Gestisci", |ui| {
                let name = if m.admin { "Togli da amministratore" } else { "Fai amministratore" };
                if ui.button(name).clicked() {
                    self.send(l, Act::SetAdmin { org: org.clone(), user: user.clone(), on: !m.admin });
                }
                if m.waiting && ui.button("Rimanda l'invito").clicked() {
                    self.send(l, Act::Invite { org: org.clone(), user: user.clone() });
                }
                if ui.button(if m.active { "Disattiva" } else { "Riattiva" }).clicked() {
                    self.send(l, Act::Active { org: org.clone(), user: user.clone(), on: !m.active });
                }
                if ui.button("Elimina…").clicked() {
                    self.doomed = Some(Doomed {
                        act: |org, user, confirm| Act::Remove { org, user, confirm },
                        id: user,
                        name: m.name.clone(),
                        what: "L'accesso si elimina anche da Zitadel, e non si può tornare indietro.",
                        typed: String::new(),
                    });
                }
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Gestisci {}", m.name)));
        });
    }

    fn sure(&mut self, ui: &mut egui::Ui, l: &Lobby) {
        let Some(d) = &mut self.doomed else { return };
        ui.strong(format!("Eliminare {}?", d.name));
        ui.label(d.what);
        field(ui, &format!("Per confermare scrivi: {}", d.name), &mut d.typed, 80);
        let (mut go, mut stop) = (false, false);
        ui.horizontal(|ui| {
            go = ui.add_enabled(d.typed.trim() == d.name && !self.waiting, danger("Elimina")).clicked();
            stop = ui.button("Lascia stare").clicked();
        });
        if go {
            let act = (d.act)(self.org.clone(), d.id.clone(), d.typed.clone());
            self.send(l, act);
        } else if stop {
            self.doomed = None;
        }
    }
}
