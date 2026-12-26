//! Il calendario nel browser: riunioni in programma e una nuova.

use crate::dom::*;
use crate::team::ask;
use video::chat::{Every, Meeting};
use video::team::Ask;
use wasm_bindgen::prelude::*;
use web_sys::Element;

pub fn setup() {
    options("mevery", Every::ALL.iter().map(|e| e.label()));
    on("newmeeting", "click", || {
        // La prossima ora piena, scritta come la vuole il campo.
        let d = js_sys::Date::new(&JsValue::from_f64(js_sys::Date::now() + 36e5));
        let (m, g, h) = (d.get_month() + 1, d.get_date(), d.get_hours());
        set_value("mwhen", &format!("{}-{m:02}-{g:02}T{h:02}:00", d.get_full_year()));
        show("lmlink", crate::chat::office().0.rules.guests);
        show("plan", true);
        show("newmeeting", false);
    });
    on("noplan", "click", close);
    on("plan", "submit", || {
        let start = js_sys::Date::new(&value("mwhen").into()).get_time() / 1000.0;
        let note = get::<web_sys::HtmlTextAreaElement>("mnote").value();
        let meeting = Meeting {
            title: value("mtitle"),
            note,
            start: start.max(0.0) as u64,
            minutes: value("mlong").parse().unwrap_or(30),
            link: checked("mlink").then(String::new),
            every: Every::ALL[selected("mevery")],
            zone: zone(),
            ..Meeting::default()
        };
        ask(Ask::Plan { meeting });
    });
}

fn zone() -> String {
    let f = js_sys::Intl::DateTimeFormat::new(&js_sys::Array::new(), &js_sys::Object::new());
    js_sys::Reflect::get(&f.resolved_options(), &"timeZone".into()).ok().and_then(|z| z.as_string()).unwrap_or_default()
}

fn close() {
    show("plan", false);
    show("newmeeting", true);
}

pub fn planned(message: &str, ok: bool) {
    text("mstate", message);
    if ok {
        close();
        set_value("mtitle", "");
        get::<web_sys::HtmlTextAreaElement>("mnote").set_value("");
    }
}

pub fn draw(all: &[Meeting], me: &str) {
    show("newmeeting", get::<web_sys::HtmlElement>("plan").hidden());
    let today = (js_sys::Date::now() / 1000.0) as u64;
    let rows: Vec<Element> = all.iter().filter(|m| m.end() > today).map(|m| row(m, me)).collect();
    text("mstate", if rows.is_empty() { "Nessuna riunione in programma." } else { "" });
    fill(&get("meetings"), rows);
}

fn row(m: &Meeting, me: &str) -> Element {
    let li = el("li", "stack", "");
    let _ = li.append_child(&el("strong", "", &format!("{}  {}", crate::team::when(m.start), m.title)));
    let mut info = format!("{} minuti, di {}", m.minutes, m.by.name);
    if m.every != Every::Never {
        info += &format!(". {}", m.every.label());
    }
    let _ = li.append_child(&el("span", "hint", &info));
    if !m.note.is_empty() {
        let _ = li.append_child(&el("span", "hint", &m.note));
    }
    let row = el("div", "chips", "");
    let id = m.id.clone();
    let _ = row.append_child(&button("", "Inizia o entra", move || crate::team::begin(&id)));
    let origin = web_sys::window().unwrap().location().origin().unwrap_or_default();
    if let Some(u) = m.url(&origin).filter(|_| web_sys::window().unwrap().is_secure_context()) {
        let _ = row.append_child(&button("", "Copia link", move || {
            let _ = web_sys::window().unwrap().navigator().clipboard().write_text(&u);
            text("mstate", "Link copiato: chi lo apre entra senza account.");
        }));
    }
    if m.by.tag == me {
        let id = m.id.clone();
        let _ = row.append_child(&button("", "Annulla riunione", move || {
            let sure = web_sys::window().unwrap().confirm_with_message("Annullare la riunione per tutti?");
            if sure.unwrap_or(false) {
                ask(Ask::Cancel { meeting: id.clone() });
            }
        }));
    }
    let _ = li.append_child(&row);
    li
}
