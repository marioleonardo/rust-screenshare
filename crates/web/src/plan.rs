//! Il calendario nel browser: riunioni in programma e una nuova.

use crate::dom::*;
use crate::team::ask;
use std::cell::RefCell;
use video::chat::{free, work_hours, Every, Meeting};
use video::team::Ask;
use wasm_bindgen::prelude::*;
use web_sys::Element;

thread_local! {
    static INVITED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Le ore di lavoro in cui si sta cercando, e per quanti minuti.
    static OPEN: RefCell<(Vec<(u64, u64)>, u32)> = const { RefCell::new((Vec::new(), 0)) };
}

/// La data come la vuole il campo.
fn field(d: &js_sys::Date) -> String {
    let (m, g, h) = (d.get_month() + 1, d.get_date(), d.get_hours());
    format!("{}-{m:02}-{g:02}T{h:02}:{:02}", d.get_full_year(), d.get_minutes())
}

fn minutes() -> u32 {
    value("mlong").parse().unwrap_or(30)
}

/// Gli orari trovati non valgono più.
fn stale() {
    OPEN.with_borrow_mut(|o| o.0.clear());
    fill(&get("mslots"), []);
    text("mfound", "");
}

fn who() {
    let one = |tag: Option<String>, name: &str| {
        let on = INVITED.with_borrow(|i| tag.as_ref().map_or(i.is_empty(), |t| i.contains(t)));
        let b = button("", name, move || {
            INVITED.with_borrow_mut(|i| match &tag {
                None => i.clear(),
                Some(t) if on => i.retain(|x| x != t),
                Some(t) => i.push(t.clone()),
            });
            stale();
            who();
        });
        let _ = b.set_attribute("type", "button");
        let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
        b
    };
    let all = crate::chat::contacts();
    fill(
        &get("mwho"),
        std::iter::once(one(None, "Tutti")).chain(all.iter().map(|c| one(Some(c.tag.clone()), &c.name))),
    );
}

/// Chiede quando sono occupati, da oggi o dal giorno scelto, per dieci giorni di lavoro.
fn find() {
    let from = js_sys::Date::new(&value("mwhen").into()).get_time().max(js_sys::Date::now());
    if from.is_nan() {
        return;
    }
    let d = js_sys::Date::new(&from.into());
    let at = |day: i32, hour: u32| {
        js_sys::Date::new_with_year_month_day_hr(d.get_full_year(), d.get_month() as i32, day, hour as i32)
    };
    let days = (0..).map(|n| d.get_date() as i32 + n).filter(|n| !matches!(at(*n, 12).get_day(), 0 | 6)).take(10);
    let secs = |d: js_sys::Date| (d.get_time() / 1000.0) as u64;
    let hours = |n: i32| work_hours(minutes()).iter().map(move |(a, b)| (n, *a, *b));
    let open: Vec<_> = days.flat_map(hours).map(|(n, a, b)| (secs(at(n, a)), secs(at(n, b)))).collect();
    let mut people = INVITED.with_borrow(|i| i.clone());
    if people.is_empty() {
        people = crate::chat::contacts().into_iter().map(|c| c.tag).take(99).collect();
    }
    people.push(crate::chat::office().1.tag);
    people.truncate(100);
    let (from, to) = (open[0].0, open[open.len() - 1].1);
    fill(&get("mslots"), []);
    text("mfound", "Guardo i calendari…");
    OPEN.set((open, minutes()));
    ask(Ask::Busy { people, from, to, except: String::new() });
}

pub fn busy(all: &[(u64, u64)]) {
    let now = (js_sys::Date::now() / 1000.0) as u64;
    let found = OPEN.with_borrow(|(open, minutes)| (!open.is_empty()).then(|| free(all, open, *minutes, now)));
    // Intanto è cambiato qualcosa.
    let Some(found) = found else { return };
    text(
        "mfound",
        if found.is_empty() {
            "Nei prossimi dieci giorni di lavoro non c'è un orario libero per tutti."
        } else {
            "Liberi tutti:"
        },
    );
    let one = |t: &u64| {
        let d = js_sys::Date::new(&JsValue::from_f64(*t as f64 * 1000.0));
        let day = ["dom", "lun", "mar", "mer", "gio", "ven", "sab"][d.get_day() as usize];
        let name = format!("{day} {} alle {:02}:{:02}", d.get_date(), d.get_hours(), d.get_minutes());
        let b = button("", &name, || {});
        let _ = b.set_attribute("type", "button");
        let _ = b.set_attribute("aria-pressed", "false");
        let me = b.clone();
        click(&b, move || {
            set_value("mwhen", &field(&d));
            let all = get::<web_sys::HtmlElement>("mslots").children();
            for x in (0..all.length()).filter_map(|i| all.item(i)) {
                let _ = x.set_attribute("aria-pressed", if x == me { "true" } else { "false" });
            }
        });
        b
    };
    fill(&get("mslots"), found.iter().map(one));
}

pub fn setup() {
    on("mfind", "click", find);
    on("mlong", "input", stale);
    options("mevery", Every::ALL.iter().map(|e| e.label()));
    on("newmeeting", "click", || {
        // La prossima ora piena, scritta come la vuole il campo.
        let d = js_sys::Date::new(&JsValue::from_f64(js_sys::Date::now() + 36e5));
        d.set_minutes(0);
        set_value("mwhen", &field(&d));
        INVITED.take();
        stale();
        who();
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
            minutes: minutes(),
            invited: INVITED.with_borrow(|i| i.clone()),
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
