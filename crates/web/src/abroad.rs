//! Persone di altre aziende: cercarle, accettarle o bloccarle. E le aziende collegate, per chi amministra.

use crate::dom::*;
use crate::people::{cleaned, field, row};
use crate::setup::check;
use crate::team::ask;
use std::cell::RefCell;
use video::ally::{address, Allow, Bond, Deal, Link, Links, Outside, FIRST};
use video::chat::Contact;
use video::team::Ask;
use web_sys::{Element, HtmlElement};

thread_local! {
    /// L'azienda che si sta per scollegare.
    static LEAVING: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn setup() {
    on("faraway", "click", || {
        let open = get::<HtmlElement>("find").hidden();
        show("find", open);
        pressed("faraway", open);
        if open {
            set_value("fwho", "");
            text("fstate", "");
            let _ = get::<HtmlElement>("fwho").focus();
        }
    });
    on("find", "submit", || {
        let who = value("fwho");
        if address(&who).is_none() {
            return text("fstate", "Serve l'indirizzo completo, come mario.rossi@chat.example.com.");
        }
        text("fstate", "Un attimo…");
        ask(Ask::Find { address: who });
    });
}

/// Il mio indirizzo. Vuoto se non posso parlare con altre aziende.
pub fn mine(address: &str) {
    show("faraway", !address.is_empty());
    text("fmine", address);
    if address.is_empty() {
        show("find", false);
    }
}

/// Una risposta mentre si cerca. Falso se non si stava cercando.
pub fn answer(message: &str) -> bool {
    let open = !get::<HtmlElement>("find").hidden();
    if open {
        text("fstate", message);
    }
    open
}

pub fn met(tag: &str) {
    show("find", false);
    pressed("faraway", false);
    crate::chat::open(tag);
}

/// Sopra i messaggi di una persona di fuori: a che punto si è.
pub fn bar(o: &Outside) -> Option<Element> {
    let answer = |class: &str, name: &str, yes: bool| {
        let tag = o.card.tag.clone();
        button(class, name, move || ask(Ask::Bond { tag: tag.clone(), yes }))
    };
    let (t, all) = match o.bond {
        Bond::Open => return None,
        Bond::Asked => (format!("Non ha ancora accettato. Puoi scrivere al massimo {FIRST} messaggi."), vec![]),
        Bond::Room => (format!("Siete solo nella stessa room. Per scrivervi da soli cercala: {}", o.address), vec![]),
        Bond::Asking => (
            format!("{} ({}) vuole parlarti. Finché non accetti non sa se ci sei.", o.name, o.address),
            vec![answer("primary", "Accetta", true), answer("danger", "Blocca", false)],
        ),
        Bond::Blocked => (
            "Hai bloccato questa persona: quello che scrive non arriva.".into(),
            vec![answer("small", "Sblocca", true)],
        ),
        Bond::Cut => ("Le due aziende non sono collegate: qui si può solo rileggere.".into(), vec![]),
    };
    let r = el("div", "chips all", "");
    r.set_id("bond");
    let _ = r.append_child(&el("span", "", &t));
    all.iter().for_each(|b| drop(r.append_child(b)));
    Some(r)
}

/// Non le si può scrivere, qualunque cosa si faccia.
pub fn shut(o: &Outside) -> bool {
    matches!(o.bond, Bond::Cut | Bond::Blocked | Bond::Room)
}

fn deal(deal: Deal) {
    text("sstate", "Un attimo…");
    ask(Ask::Deal { deal });
}

fn leave(host: Option<String>) {
    LEAVING.set(host);
    crate::setup::draw();
}

fn label(t: &str) -> Element {
    el("strong", "", t)
}

fn hint(t: &str) -> Element {
    el("span", "hint", t)
}

pub fn draw(k: &Links, me: &str, contacts: Vec<Contact>) -> Vec<Element> {
    let mut out = vec![
        el("span", "", "Le persone di due aziende si parlano solo se tutte e due si aggiungono. Ognuna resta sul suo server, e può smettere quando vuole."),
        label("Il vostro indirizzo"),
        el("code", "", &k.here),
        hint(&format!("Codice da confrontare a voce: {}", k.code)),
        label("Aziende collegate"),
    ];
    if k.all.is_empty() {
        out.push(hint("Nessuna."));
    }
    out.extend(k.all.iter().map(company));
    out.push(label("Aggiungi un'azienda"));
    let (host, name) = (
        field("s-ally", "Indirizzo del suo server", 200),
        field("s-allyname", "Nome, come lo vedranno i colleghi", 60),
    );
    out.extend([host, name]);
    out.push(row([button("primary", "Aggiungi", || {
        deal(Deal::Add { host: value("s-ally"), name: value("s-allyname") })
    })]));
    out.push(label("Chi può parlare con l'esterno"));
    let (allow, me) = (k.allow.clone(), me.to_string());
    let rest = allow.clone();
    out.push(check("Tutti", allow.only.is_none(), move |on| {
        let only = (!on).then(|| vec![me.clone()]);
        deal(Deal::Allow { allow: Allow { only, ..rest.clone() } })
    }));
    if let Some(some) = &allow.only {
        out.push(row(contacts.into_iter().map(|p| {
            let (on, some, rest) = (some.contains(&p.tag), some.clone(), allow.clone());
            let b = button("", &p.name, move || {
                let mut some = some.clone();
                match on {
                    true => some.retain(|t| *t != p.tag),
                    false => some.push(p.tag.clone()),
                }
                deal(Deal::Allow { allow: Allow { only: Some(some), ..rest.clone() } });
            });
            let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
            b
        })));
    }
    out.push(label("Cosa si può fare insieme"));
    for (label, get) in Allow::RULES {
        let rest = allow.clone();
        out.push(check(label, *get(&mut allow.clone()), move |on| {
            let mut allow = rest.clone();
            *get(&mut allow) = on;
            deal(Deal::Allow { allow });
        }));
    }
    out.push(hint("Per i dati personali scambiati tra aziende sentite chi segue la vostra parte legale."));
    cleaned();
    out
}

fn company(x: &Link) -> Element {
    let r = el("div", "stack ally", "");
    let state = if x.on { "Collegata".to_string() } else { format!("Non collegata: {}", x.why) };
    let _ = r.append_child(&el("span", "", &x.name));
    let _ = r.append_child(&hint(&format!("{} · {state}", x.host)));
    let _ = r.append_child(&hint(&format!("Codice: {}", x.code)));
    let host = x.host.clone();
    let buttons = if LEAVING.with_borrow(|l| l.as_ref() == Some(&x.host)) {
        let t = format!("Da subito nessuno potrà più scrivere a {}, né ricevere.", x.name);
        let _ = r.append_child(&label(&t));
        let yes = button("danger", "Sì, interrompi", move || {
            leave(None);
            deal(Deal::Remove { host: host.clone() });
        });
        row([yes, button("", "No", || leave(None))])
    } else {
        let stop = button("small", "Interrompi…", move || leave(Some(host.clone())));
        let _ = stop.set_attribute("aria-label", &format!("Interrompi con {}", x.name));
        row([stop])
    };
    let _ = r.append_child(&buttons);
    r
}
