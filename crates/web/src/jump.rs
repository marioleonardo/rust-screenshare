//! Ctrl+K: da qui si arriva a persone, room, messaggi e sezioni senza cercarli.

use crate::chat;
use crate::dom::*;
use crate::look::{go, look};
use std::cell::Cell;
use video::chat::room_code;
use video::look::{rank, Tab};
use video::team::Ask;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlDialogElement, HtmlElement, KeyboardEvent};

thread_local! {
    static AT: Cell<u32> = const { Cell::new(0) };
}

pub fn setup() {
    on("palette", "click", open);
    on("where", "input", || {
        AT.set(0);
        draw();
    });
    let c = Closure::<dyn FnMut(KeyboardEvent)>::new(|e: KeyboardEvent| {
        let rail = !get::<HtmlElement>("rail").hidden() && !get::<HtmlElement>("home").hidden();
        let ctrl = e.ctrl_key() || e.meta_key();
        if ctrl && !e.shift_key() && crate::team::key(&e.code(), e.alt_key()) {
            return e.prevent_default();
        }
        // Su certi Mac Alt e un numero scrivono un simbolo: conta il tasto, non la lettera.
        let number = e.code().strip_prefix("Digit").and_then(|n| n.parse::<usize>().ok());
        if let Some(n) = number.filter(|_| e.alt_key() && !ctrl && !e.shift_key() && rail) {
            let l = look();
            let Some(t) = Tab::ALL.into_iter().filter(|t| t.shown(&l)).nth(n.wrapping_sub(1)) else { return };
            go(t);
            return e.prevent_default();
        }
        match e.key().as_str() {
            "k" | "K" if ctrl && rail => open(),
            "/" if ctrl && rail => {
                crate::setup::show_keys();
                go(Tab::Settings);
            }
            "ArrowDown" if e.alt_key() && rail => chat::next_unread(),
            _ => return,
        }
        e.prevent_default();
    });
    let _ = document().add_event_listener_with_callback("keydown", c.as_ref().unchecked_ref());
    c.forget();
    let c = Closure::<dyn FnMut(KeyboardEvent)>::new(|e: KeyboardEvent| {
        let n = get::<HtmlElement>("places").child_element_count();
        match e.key().as_str() {
            "ArrowDown" => AT.set((AT.get() + 1).min(n.saturating_sub(1))),
            "ArrowUp" => AT.set(AT.get().saturating_sub(1)),
            "Enter" => {
                let b = get::<HtmlElement>("places").children().item(AT.get()).and_then(|l| l.first_element_child());
                if let Some(b) = b {
                    b.unchecked_into::<HtmlElement>().click();
                }
            }
            _ => return,
        }
        e.prevent_default();
        point();
    });
    let _ = get::<HtmlElement>("where").add_event_listener_with_callback("keydown", c.as_ref().unchecked_ref());
    c.forget();
    // Un clic fuori la chiude.
    let c = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(|e: web_sys::MouseEvent| {
        if e.target().and_then(|t| t.dyn_into::<HtmlDialogElement>().ok()).is_some() {
            get::<HtmlDialogElement>("jump").close();
        }
    });
    let _ = get::<HtmlElement>("jump").add_event_listener_with_callback("click", c.as_ref().unchecked_ref());
    c.forget();
}

fn open() {
    let d: HtmlDialogElement = get("jump");
    if !d.open() {
        set_value("where", "");
        AT.set(0);
        draw();
        let _ = d.show_modal();
    }
}

fn place(name: &str, kind: &str, face: Option<Element>, f: impl Fn() + 'static) -> Element {
    let li = el("li", "", "");
    let b = button("", "", move || {
        get::<HtmlDialogElement>("jump").close();
        f();
    });
    if let Some(e) = face {
        let _ = b.append_child(&e);
    }
    let _ = b.append_child(&el("span", "what", name));
    let _ = b.append_child(&el("span", "hint", kind));
    let _ = li.append_child(&b);
    li
}

fn draw() {
    let q = value("where");
    let l = look();
    let mut all: Vec<(usize, Element)> = Vec::new();
    for (tag, name, kind) in chat::places() {
        if let Some(r) = rank(&q, &name) {
            let face = crate::look::face(&tag, &name, None);
            all.push((r, place(&name, kind, Some(face), move || chat::open(&tag))));
        }
    }
    for t in Tab::ALL.into_iter().filter(|t| t.shown(&l)) {
        if let Some(r) = rank(&q, t.label()) {
            all.push((r, place(t.label(), "Sezione", Some(crate::look::icon(t.icon())), move || go(t))));
        }
    }
    if let Some(code) = room_code(&q) {
        let name = format!("Entra nella room {code}");
        all.push((0, place(&name, "Codice", None, move || crate::team::ask(Ask::Room { code: code.clone() }))));
    }
    all.sort_by_key(|a| a.0);
    all.truncate(8);
    if q.chars().count() > 1 {
        for (tag, name, id, what) in chat::search(&q) {
            all.push((9, place(&what, &format!("Messaggio, {name}"), None, move || chat::show_message(&tag, &id))));
        }
    }
    fill(&get("places"), all.into_iter().map(|a| a.1));
    point();
}

fn point() {
    let all = get::<HtmlElement>("places").children();
    for i in 0..all.length() {
        let Some(e) = all.item(i) else { continue };
        let _ = e.class_list().toggle_with_force("at", i == AT.get());
        if i == AT.get() {
            e.scroll_into_view_with_bool(false);
        }
    }
}
