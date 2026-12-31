//! Le persone dell'organizzazione, per chi le amministra.

use crate::dom::*;
use crate::look::face;
use crate::team::ask;
use std::cell::RefCell;
use video::admin::{Act, Company, Desk, Member};
use video::team::Ask;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlButtonElement, HtmlElement, HtmlInputElement};

/// Cosa si sta per eliminare, col nome da riscrivere. Senza `user` è l'organizzazione.
#[derive(Clone)]
struct Doomed {
    user: Option<String>,
    name: String,
}

#[derive(Default)]
struct People {
    asked: bool,
    waiting: bool,
    /// Quello che è scritto nei campi non serve più.
    clean: bool,
    desk: Option<Desk>,
    adding: bool,
    menu: Option<String>,
    doomed: Option<Doomed>,
}

thread_local! {
    static PEOPLE: RefCell<People> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut People) -> T) -> T {
    PEOPLE.with_borrow_mut(f)
}

/// Uscendo dal team non resta niente.
pub fn forget() {
    PEOPLE.take();
}

fn send(act: Act) {
    with(|p| p.waiting = true);
    text("sstate", "Un attimo…");
    ask(Ask::Admin { act });
    again();
}

/// Ridisegna anche se il fuoco è in un campo.
fn again() {
    let _ = document().active_element().map(|a| a.unchecked_into::<HtmlElement>().blur());
    crate::setup::draw();
}

fn set(f: impl FnOnce(&mut People)) {
    with(f);
    again();
}

pub fn event(desk: Option<Box<Desk>>, message: &str, ok: bool) {
    with(|p| {
        p.waiting = false;
        if let Some(d) = desk {
            p.desk = Some(*d);
        }
        if ok {
            (p.clean, p.adding, p.menu, p.doomed) = (true, false, None, None);
        }
    });
    text("sstate", message);
    again();
}

fn org() -> String {
    with(|p| p.desk.as_ref().map(|d| d.org.clone()).unwrap_or_default())
}

/// Un campo col suo nome. Ridisegnando resta quello che si era scritto.
pub fn field(id: &str, name: &str, most: u32) -> Element {
    let old = document().get_element_by_id(id).filter(|_| !with(|p| p.clean));
    let old = old.map(|e| e.unchecked_into::<HtmlInputElement>().value());
    let l = el("label", "", name);
    let i: HtmlInputElement = el("input", "", "").unchecked_into();
    i.set_id(id);
    let _ = i.set_attribute("autocomplete", "off");
    let _ = i.set_attribute("maxlength", &most.to_string());
    i.set_value(&old.unwrap_or_default());
    let _ = l.append_child(&i);
    l
}

pub fn row(all: impl IntoIterator<Item = Element>) -> Element {
    let r = el("div", "chips", "");
    all.into_iter().for_each(|e| drop(r.append_child(&e)));
    r
}

/// I campi disegnati adesso si possono di nuovo riempire.
pub fn cleaned() {
    with(|p| p.clean = false);
}

pub fn draw() -> Vec<Element> {
    if !with(|p| std::mem::replace(&mut p.asked, true)) {
        with(|p| p.waiting = true);
        ask(Ask::Admin { act: Act::List { org: String::new() } });
    }
    let Some(d) = with(|p| p.desk.clone()) else {
        return vec![el("span", "hint", "Un attimo…")];
    };
    let all = match with(|p| p.doomed.clone()) {
        Some(x) => sure(x),
        None => list(&d),
    };
    with(|p| p.clean = false);
    if with(|p| p.waiting) {
        for e in &all {
            let b = e.query_selector_all("button").unwrap();
            let inner = (0..b.length()).filter_map(|i| b.item(i)).map(|n| n.unchecked_into::<Element>());
            for b in inner.chain([e.clone()]).filter(|e| e.tag_name() == "BUTTON") {
                b.unchecked_ref::<HtmlButtonElement>().set_disabled(true);
            }
        }
    }
    all
}

fn list(d: &Desk) -> Vec<Element> {
    let mut out = Vec::new();
    if d.owner {
        companies(&mut out, &d.org, &d.companies);
    }
    add(&mut out);
    out.push(el("strong", "", &format!("Persone ({})", d.people.len())));
    if d.people.len() > 8 {
        let f = field("s-find", "Cerca una persona", 80);
        let c = Closure::<dyn FnMut()>::new(sift).into_js_value();
        f.last_element_child().unwrap().unchecked_ref::<HtmlElement>().set_oninput(Some(c.unchecked_ref()));
        out.push(f);
        later(0, sift);
    }
    out.extend(d.people.iter().map(one));
    out
}

/// Nasconde chi non corrisponde, senza rifare l'elenco sotto le dita.
fn sift() {
    let Some(q) = document().get_element_by_id("s-find") else { return };
    let q = q.unchecked_into::<HtmlInputElement>().value().to_lowercase();
    let all = document().query_selector_all("#topic .member").unwrap();
    for e in (0..all.length()).filter_map(|i| all.item(i)) {
        let hit = e.text_content().unwrap_or_default().to_lowercase().contains(&q);
        e.unchecked_into::<HtmlElement>().set_hidden(!hit);
    }
}

fn companies(out: &mut Vec<Element>, org: &str, all: &[Company]) {
    out.push(el("strong", "", "Organizzazioni"));
    out.push(row(all.iter().map(|c| {
        let id = c.id.clone();
        let b = button("", &c.name, move || send(Act::List { org: id.clone() }));
        let _ = b.set_attribute("aria-pressed", if c.id == org { "true" } else { "false" });
        b
    })));
    out.push(field("s-company", "Nuova organizzazione", 80));
    let mut both = vec![button("", "Crea organizzazione", || {
        let name = value("s-company");
        if !name.is_empty() {
            send(Act::AddCompany { name });
        }
    })];
    if let Some(c) = all.iter().find(|c| c.id == org && !c.main) {
        let name = c.name.clone();
        both.push(button("", &format!("Elimina {name}…"), move || {
            set(|p| p.doomed = Some(Doomed { user: None, name: name.clone() }));
        }));
    }
    out.push(row(both));
}

fn add(out: &mut Vec<Element>) {
    if !with(|p| p.adding) {
        return out.push(button("primary", "Aggiungi una persona", || set(|p| p.adding = true)));
    }
    out.push(el("strong", "", "Aggiungi una persona"));
    out.push(field("s-name", "Nome", 80));
    out.push(field("s-surname", "Cognome", 80));
    out.push(field("s-email", "Indirizzo di posta", 200));
    let old = document().get_element_by_id("s-admin").is_some_and(|e| e.unchecked_into::<HtmlInputElement>().checked());
    let check = crate::setup::check("È un amministratore", old, |_| {});
    if let Some(i) = check.first_element_child() {
        i.set_id("s-admin");
    }
    out.push(check);
    out.push(el("span", "hint", "Riceverà un invito per scegliere la password."));
    out.push(row([
        button("primary", "Manda l'invito", || {
            let [name, surname, email] = ["s-name", "s-surname", "s-email"].map(value);
            if [&name, &surname, &email].iter().any(|t| t.is_empty()) {
                return text("sstate", "Servono nome, cognome e indirizzo.");
            }
            send(Act::AddPerson { org: org(), name, surname, email, admin: checked("s-admin") });
        }),
        button("", "Lascia stare", || set(|p| (p.adding, p.clean) = (false, true))),
    ]));
}

fn one(m: &Member) -> Element {
    let li = el("div", "member stack", "");
    let head = el("div", "row", "");
    let who = el("span", "stack", "");
    let _ = who.append_child(&el("span", "", &m.name));
    let mut notes = vec![m.email.as_str()];
    notes.extend(m.admin.then_some("amministratore"));
    notes.extend((!m.active).then_some("disattivato"));
    notes.extend((m.active && m.waiting).then_some("invito in attesa"));
    notes.extend((!m.enters && !m.admin).then_some("senza permesso di entrare"));
    let _ = who.append_child(&el("span", "hint", &notes.join(" · ")));
    let _ = head.append_child(&who);
    let _ = head.prepend_with_node_1(&face(&m.id, &m.name, None));
    let _ = li.append_child(&head);
    if m.locked {
        return li;
    }
    let (id, open) = (m.id.clone(), with(|p| p.menu.as_ref() == Some(&m.id)));
    let b = button("small", "Gestisci", move || set(|p| p.menu = (!open).then(|| id.clone())));
    let _ = b.set_attribute("aria-label", &format!("Gestisci {}", m.name));
    let _ = b.set_attribute("aria-expanded", if open { "true" } else { "false" });
    let _ = head.append_child(&b);
    if !open {
        return li;
    }
    let act = |name: &str, act: Act| button("small", name, move || send(act.clone()));
    let (org, user) = (org(), m.id.clone());
    let mut all = vec![act(
        if m.admin { "Togli da amministratore" } else { "Fai amministratore" },
        Act::SetAdmin { org: org.clone(), user: user.clone(), on: !m.admin },
    )];
    if m.waiting {
        all.push(act("Rimanda l'invito", Act::Invite { org: org.clone(), user: user.clone() }));
    }
    let on = !m.active;
    all.push(act(if on { "Riattiva" } else { "Disattiva" }, Act::Active { org, user: user.clone(), on }));
    let name = m.name.clone();
    all.push(button("small", "Elimina…", move || {
        set(|p| p.doomed = Some(Doomed { user: Some(user.clone()), name: name.clone() }));
    }));
    let _ = li.append_child(&row(all));
    li
}

fn sure(d: Doomed) -> Vec<Element> {
    let what = match d.user {
        Some(_) => "L'accesso si elimina anche da Zitadel, e non si può tornare indietro.",
        None => "Si eliminano l'organizzazione e tutte le sue persone, anche da Zitadel.",
    };
    let name = d.name.clone();
    let go = button("danger", "Elimina", move || {
        let confirm = value("s-confirm");
        if confirm != d.name {
            return text("sstate", "Il nome non è scritto allo stesso modo.");
        }
        let org = org();
        send(match d.user.clone() {
            Some(user) => Act::Remove { org, user, confirm },
            None => Act::RemoveCompany { org, confirm },
        });
    });
    vec![
        el("strong", "", &format!("Eliminare {name}?")),
        el("span", "", what),
        field("s-confirm", &format!("Per confermare scrivi: {name}"), 80),
        row([go, button("", "Lascia stare", || set(|p| (p.doomed, p.clean) = (None, true)))]),
    ]
}
