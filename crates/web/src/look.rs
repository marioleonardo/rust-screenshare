//! L'aspetto e le sezioni: gli stessi dell'app, scritti in CSS.

use crate::dom::*;
use std::cell::RefCell;
use video::look::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement};

thread_local! {
    static LOOK: RefCell<Look> = RefCell::default();
    static NOW: RefCell<Tab> = const { RefCell::new(Tab::Watch) };
}

pub fn look() -> Look {
    LOOK.with_borrow(Look::clone)
}

pub fn change(f: impl FnOnce(&mut Look)) {
    LOOK.with_borrow_mut(f);
    keep("aspetto", &look());
    apply();
    rail(crate::chat::unread());
    crate::chat::draw();
}

pub fn setup() {
    if let Some(l) = kept("aspetto") {
        LOOK.set(l);
    }
    apply();
    rail(0);
    let _ = get::<HtmlElement>("cshow").prepend_with_node_1(&icon(Tab::Cast.icon()));
    for (id, i, name) in [
        ("palette", Icon::Search, "Cerca o vai a…"),
        ("faraway", Icon::Contact, "Cerca una persona di un'altra azienda"),
        ("newgroup", Icon::New, "Crea una room"),
        ("showemoji", Icon::Emoji, "Emoji"),
        ("clip", Icon::Clip, "Allega file"),
        ("showpoll", Icon::Poll, "Sondaggio"),
        ("showtask", Icon::Tasks, "Attività"),
        ("showmemo", Icon::Mic, "Messaggio vocale"),
        ("showlater", Icon::Clock, "Manda più tardi"),
        ("send", Icon::Send, "Invia"),
        ("cmic", Icon::Muted, "Microfono chiuso"),
        ("chear", Icon::Sound, "Audio acceso"),
        ("ccam", Icon::Camera, "Webcam"),
        ("cboard", Icon::Board, "Lavagna"),
        ("crooms", Icon::Rooms, "Stanze"),
        ("cdirect", Icon::Direct, "Diretta in due"),
        ("hand", Icon::Hand, "Alza la mano"),
        ("ccheer", Icon::Emoji, "Reagisci"),
        ("ccaptions", Icon::Captions, "Sottotitoli"),
        ("hangup", Icon::Hang, "Esci"),
    ] {
        // Davanti, senza toccare quello che c'è già dentro.
        let _ = get::<HtmlElement>(id).prepend_with_node_1(&icon(i.strokes()));
        let _ = get::<HtmlElement>(id).set_attribute("title", name);
    }
}

fn apply() {
    let l = look();
    let (light, dark) = (l.accent.colors(false), l.accent.colors(true));
    let one = |name: &str, a: Rgb, b: Rgb| {
        let h = |c: Rgb| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        format!("--{name}:light-dark({},{});", h(a), h(b))
    };
    let scheme = match l.theme {
        Theme::System => "light dark",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    let (gap, high) = match l.density {
        Density::Compact => (6, 32),
        Density::Normal => (12, 40),
        Density::Airy => (18, 48),
    };
    let css = [
        format!("color-scheme:{scheme};font-size:{}%;--gap:{gap}px;--high:{high}px;", l.zoom),
        one("back", light.back, dark.back),
        one("card", light.card, dark.card),
        one("side", light.side, dark.side),
        one("line", light.line, dark.line),
        one("text", light.text, dark.text),
        one("soft", light.soft, dark.soft),
        one("accent", light.accent, dark.accent),
        one("on", light.on, dark.on),
        one("danger", light.danger, dark.danger),
    ];
    let html = document().document_element().unwrap();
    // Dal codice, e non con un attributo: così vale anche con regole severe sulla pagina.
    html.unchecked_ref::<HtmlElement>().style().set_css_text(&css.concat());
    let body = document().body().unwrap().class_list();
    for (name, on) in
        [("lines", l.shape == Shape::Lines), ("nolabels", !l.shows(Part::Labels)), ("nofaces", !l.shows(Part::Avatars))]
    {
        let _ = body.toggle_with_force(name, on);
    }
}

pub fn icon(all: &[Stroke]) -> Element {
    let ns = Some("http://www.w3.org/2000/svg");
    let make = |tag: &str| document().create_element_ns(ns, tag).unwrap();
    let svg = make("svg");
    let _ = svg.set_attribute("viewBox", "0 0 24 24");
    let _ = svg.set_attribute("aria-hidden", "true");
    for s in all {
        let e = match s {
            Stroke::Line(l) => {
                let e = make("polyline");
                let p: Vec<String> = l.iter().map(|(x, y)| format!("{x},{y}")).collect();
                let _ = e.set_attribute("points", &p.join(" "));
                e
            }
            Stroke::Ring(x, y, r) => {
                let e = make("circle");
                for (k, v) in [("cx", x), ("cy", y), ("r", r)] {
                    let _ = e.set_attribute(k, &v.to_string());
                }
                e
            }
        };
        let _ = svg.append_child(&e);
    }
    svg
}

/// Un comando col solo disegno: il nome lo dicono il suggerimento e i lettori di schermo.
pub fn tool(i: Icon, name: &str, f: impl FnMut() + 'static) -> Element {
    let b = button("tool", "", f);
    let _ = b.append_child(&icon(i.strokes()));
    let _ = b.set_attribute("title", name);
    let _ = b.set_attribute("aria-label", name);
    b
}

/// Un comando fisso della pagina, col disegno sopra il nome.
pub fn named(id: &str, i: Icon, name: &str) {
    let b: HtmlElement = get(id);
    if b.text_content().as_deref() != Some(name) || b.query_selector("svg").ok().flatten().is_none() {
        fill(&b, [icon(i.strokes()), el("span", "", name)]);
    }
}

const PAGES: [(Tab, &str); 6] = [
    (Tab::Team, "p-team"),
    (Tab::Chat, "p-chat"),
    (Tab::Calendar, "p-calendar"),
    (Tab::Cast, "p-cast"),
    (Tab::Watch, "p-watch"),
    (Tab::Settings, "p-settings"),
];

pub fn rail(unread: usize) {
    let (l, now) = (look(), tab());
    let rail = get::<HtmlElement>("rail");
    let all: Vec<Element> = PAGES
        .iter()
        .filter(|(t, _)| t.shown(&l))
        .map(|(t, page)| {
            let b = el("button", "", "");
            b.set_id(&page.replace("p-", "tab-"));
            let _ = b.append_child(&icon(t.icon()));
            let _ = b.append_child(&el("span", "", t.label()));
            let _ = b.set_attribute("title", t.label());
            if *t == now {
                let _ = b.set_attribute("aria-current", "page");
            }
            if *t == Tab::Chat && unread > 0 {
                let _ = b.append_child(&el("b", "", &unread.to_string()));
                let _ = b.set_attribute("aria-label", &format!("Chat ({unread})"));
            }
            let t = *t;
            click(&b, move || go(t));
            b
        })
        .collect();
    fill(&rail, all);
}

/// Quanti messaggi da leggere, senza rifare la barra se non cambia.
pub fn badge(n: usize) {
    let old = get::<HtmlElement>("tab-chat").query_selector("b").ok().flatten().and_then(|b| b.text_content());
    if old.unwrap_or_else(|| "0".into()) != n.to_string() {
        rail(n);
    }
}

pub fn tab() -> Tab {
    NOW.with_borrow(|t| *t)
}

pub fn go(t: Tab) {
    NOW.set(t);
    for (x, page) in PAGES {
        show(page, x == t);
    }
    let _ = get::<HtmlElement>("home").set_attribute("data-tab", PAGES.iter().find(|p| p.0 == t).unwrap().1);
    if t == Tab::Settings {
        crate::setup::draw();
    }
    rail(crate::chat::unread());
    crate::chat::draw();
}

/// Un ospite non ha sezioni: solo la riunione.
pub fn bare() {
    show("rail", false);
    show("top", false);
    PAGES.iter().for_each(|(_, p)| show(p, false));
}

/// Il tondo con le iniziali.
pub fn face(tag: &str, name: &str, dot: Option<&str>) -> Element {
    let e = el("span", "face", &initials(name));
    let [r, g, b] = tint(tag);
    let _ = e.set_attribute("aria-hidden", "true");
    let _ = e.unchecked_ref::<HtmlElement>().style().set_property("background", &format!("rgb({r},{g},{b})"));
    if let Some(d) = dot {
        let i = el("i", "", "");
        let _ = i.unchecked_ref::<HtmlElement>().style().set_property("background", d);
        let _ = e.append_child(&i);
    }
    e
}
