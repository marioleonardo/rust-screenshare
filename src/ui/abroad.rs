//! Persone di altre aziende: cercarle, accettarle o bloccarle. E le aziende collegate, per chi amministra.

use super::kit::{alert, button, danger, does, primary, row, strong, weak, Shape};
use super::team::strip;
use super::*;
use crate::team::{Phase, State};
use gpui_kit::component::{Disableable, Sizable};
use video::ally::{address, Allow, Bond, Deal, Link, Links, FIRST};
use video::team::Ask;

#[derive(Default)]
pub struct Abroad {
    host: String,
    name: String,
    /// L'azienda che si sta per scollegare.
    leaving: Option<String>,
}

fn most(n: usize, hint: &str) -> Shape {
    Shape { most: n, hint: hint.to_string().into(), ..Shape::default() }
}

impl App {
    /// Dall'indirizzo alla conversazione.
    pub(super) fn find_form(&mut self, s: &State, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let who = self.talk.abroad.clone().filter(|_| !s.office.address.is_empty())?;
        let shape = Shape { focus: true, ..most(300, "mario.rossi@chat.example.com") };
        let name = "Indirizzo di una persona di un'altra azienda";
        let field = self.field("indirizzo", name, &who, shape, w, cx, |a, t| a.talk.abroad = Some(t));
        let right = address(&who).is_some() && s.phase == Phase::Online;
        let find = primary("Cerca").disabled(!right).on_click(does(cx, move |a, _, _| {
            if let Some(address) = a.talk.abroad.clone() {
                a.with(|l| l.ask(Ask::Find { address }));
            }
        }));
        let form = div().flex().gap_2().child(div().flex_1().min_w_0().child(field)).child(find);
        let mine = kit::column().gap_1().child(weak("Il tuo, da dare agli altri:", cx));
        let mine = mine.child(kit::copyable("mio-indirizzo", s.office.address.clone()));
        Some(kit::column().gap_2().px_3().pt_2().child(form).child(mine))
    }

    /// Trovata: si apre la conversazione.
    pub(super) fn met(&mut self) {
        let Some(l) = self.squad.lobby.clone() else { return };
        if let Some(tag) = l.take(|s| &mut s.found) {
            self.talk.abroad = None;
            self.talk.open(tag, None);
            self.tab = Tab::Chat;
        }
    }

    /// Sopra i messaggi di una persona di fuori: a che punto si è.
    pub(super) fn bond_bar(&mut self, s: &State, with: &str, cx: &mut Cx) -> Option<Div> {
        let o = s.office.outsider(with)?;
        let answer = |yes: bool| {
            let tag = with.to_string();
            does(cx, move |a: &mut App, _, _| {
                a.with(|l| l.ask(Ask::Bond { tag: tag.clone(), yes }));
            })
        };
        let bar = strip(cx);
        Some(match o.bond {
            Bond::Open => return None,
            Bond::Asked => {
                bar.child(say(format!("Non ha ancora accettato. Puoi scrivere al massimo {FIRST} messaggi.")))
            }
            Bond::Room => {
                bar.child(say(format!("Siete solo nella stessa room. Per scrivervi da soli cercala: {}", o.address)))
            }
            Bond::Asking => bar
                .child(say(format!("{} ({}) vuole parlarti. Finché non accetti non sa se ci sei.", o.name, o.address)))
                .child(primary("Accetta").small().on_click(answer(true)))
                .child(danger("Blocca").small().on_click(answer(false))),
            Bond::Blocked => bar
                .child(say("Hai bloccato questa persona: quello che scrive non arriva."))
                .child(button("Sblocca").small().on_click(answer(true))),
            Bond::Cut => bar.child(say("Le due aziende non sono collegate: qui si può solo rileggere.")),
        })
    }

    fn deal(&mut self, deal: Deal) {
        self.with(|l| {
            l.forget_ruled();
            l.ask(Ask::Deal { deal });
        });
    }

    pub(super) fn show_allies(&mut self, s: &State, k: &Links, w: &mut Window, cx: &mut Cx) -> Div {
        let mut page = kit::column().gap_4();
        page = page.children(
            s.ruled.clone().filter(|r| !r.0.is_empty()).map(|(m, ok)| if ok { say(m) } else { alert(m, cx) }),
        );
        page = page.child(say("Le persone di due aziende si parlano solo se tutte e due si aggiungono. Ognuna resta sul suo server, e può smettere quando vuole."));
        let mine =
            kit::column().gap_1().child(strong("Il vostro indirizzo")).child(kit::copyable("qui", k.here.clone()));
        page = page.child(mine.child(weak(format!("Codice da confrontare a voce: {}", k.code), cx)));
        page = page.child(kit::line(cx)).child(strong("Aziende collegate"));
        if k.all.is_empty() {
            page = page.child(weak("Nessuna.", cx));
        }
        for x in &k.all {
            page = page.child(self.company_line(x, cx));
        }
        let a = &self.setup.abroad;
        let (host, name) = (a.host.clone(), a.name.clone());
        let ready = !host.trim().is_empty() && !name.trim().is_empty() && s.phase == Phase::Online;
        let hint = "Come la vedranno i colleghi";
        let form = kit::column()
            .child(strong("Aggiungi un'azienda"))
            .child(self.entry(
                "server-azienda",
                "Indirizzo del suo server",
                &host,
                most(200, "chat.example.com"),
                w,
                cx,
                |a, t| a.setup.abroad.host = t,
            ))
            .child(self.entry("nome-azienda", "Nome", &name, most(60, hint), w, cx, |a, t| a.setup.abroad.name = t));
        let add = primary("Aggiungi").disabled(!ready).on_click(does(cx, move |a, _, _| {
            a.setup.abroad = Abroad::default();
            a.deal(Deal::Add { host: host.clone(), name: name.clone() });
        }));
        page = page
            .child(form.child(row().child(add)))
            .child(kit::line(cx))
            .child(strong("Chi può parlare con l'esterno"));
        let allow = k.allow.clone();
        let (only, all) = (allow.only.clone(), allow.only.is_none());
        let me = s.me.as_ref().map(|m| m.tag.clone()).unwrap_or_default();
        let rest = allow.clone();
        let every = kit::check("Tutti", all, cx, move |a, on, _, _| {
            let only = (!on).then(|| vec![me.clone()]);
            a.deal(Deal::Allow { allow: Allow { only, ..rest.clone() } })
        });
        page = page.child(every);
        if let Some(some) = &only {
            let mut list = row();
            for c in &s.contacts {
                let (on, tag, some, rest) = (some.contains(&c.tag), c.tag.clone(), some.clone(), allow.clone());
                let name = SharedString::from(c.tag.clone());
                list = list.child(kit::pick(name, c.name.clone(), on, cx, move |a, _, _| {
                    let mut some = some.clone();
                    match on {
                        true => some.retain(|t| *t != tag),
                        false => some.push(tag.clone()),
                    }
                    a.deal(Deal::Allow { allow: Allow { only: Some(some), ..rest.clone() } });
                }));
            }
            page = page.child(list);
        }
        page = page.child(strong("Cosa si può fare insieme"));
        for (label, get) in Allow::RULES {
            let rest = allow.clone();
            page = page.child(kit::check(label, *get(&mut allow.clone()), cx, move |a, on, _, _| {
                let mut allow = rest.clone();
                *get(&mut allow) = on;
                a.deal(Deal::Allow { allow });
            }));
        }
        page.child(weak("Per i dati personali scambiati tra aziende sentite chi segue la vostra parte legale.", cx))
    }

    fn company_line(&mut self, x: &Link, cx: &mut Cx) -> Div {
        let state = if x.on { "Collegata".to_string() } else { format!("Non collegata: {}", x.why) };
        let info = weak(format!("{} · {state}", x.host), cx);
        let code = weak(format!("Codice: {}", x.code), cx);
        let text = div().flex_1().min_w_0().child(say(x.name.clone())).child(info).child(code);
        let host = x.host.clone();
        if self.setup.abroad.leaving.as_ref() != Some(&x.host) {
            let stop = button("Interrompi…").small().accessibility_label(format!("Interrompi con {}", x.name));
            let stop = stop.on_click(does(cx, move |a, _, _| a.setup.abroad.leaving = Some(host.clone())));
            return div().flex().items_center().gap_3().child(text).child(stop);
        }
        let yes = danger("Sì, interrompi").small().on_click(does(cx, move |a, _, _| {
            a.setup.abroad.leaving = None;
            a.deal(Deal::Remove { host: host.clone() });
        }));
        let no = button("No").small().on_click(does(cx, |a, _, _| a.setup.abroad.leaving = None));
        let sure = alert(format!("Da subito nessuno potrà più scrivere a {}, né ricevere.", x.name), cx);
        kit::column().child(text).child(sure).child(row().child(yes).child(no))
    }
}
