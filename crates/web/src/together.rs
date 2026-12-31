//! In chiamata: le faccine, e i sottotitoli scritti dall'app di un collega.

use crate::dom::*;
use crate::look::named;
use std::cell::RefCell;
use std::collections::HashMap;
use video::chat::Call;
use video::look::Icon;
use video::team::{Ask, CAPTION_MS, CHEERS, CHEER_MS};
use web_sys::HtmlElement;

#[derive(Default)]
struct Together {
    picking: bool,
    /// Per posto: la faccina e quando è arrivata.
    cheers: HashMap<u32, (String, f64)>,
    captions: bool,
    said: Vec<(String, f64)>,
}

thread_local! {
    static NOW: RefCell<Together> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Together) -> T) -> T {
    NOW.with_borrow_mut(f)
}

pub fn setup() {
    on("ccheer", "click", || pick(with(|t| !t.picking)));
    let all = CHEERS.map(|e| {
        button("", e, move || {
            pick(false);
            if let Some(share) = crate::team::calling() {
                crate::team::ask(Ask::Cheer { share, emoji: e.into() });
            }
        })
    });
    fill(&get("cheers"), all);
    on("ccaptions", "click", || {
        with(|t| t.captions = !t.captions);
        crate::team::calls();
    });
}

fn pick(open: bool) {
    with(|t| t.picking = open);
    show("cheers", open);
    pressed("ccheer", open);
}

pub fn cheered(seat: u32, emoji: String) {
    with(|t| t.cheers.insert(seat, (emoji, now())));
    crate::team::calls();
    later(CHEER_MS as i32 + 50, crate::team::calls);
}

/// La faccina di questo posto, se è appena arrivata.
pub fn cheer(seat: u32) -> Option<String> {
    with(|t| t.cheers.get(&seat).filter(|c| now() - c.1 < CHEER_MS as f64).map(|c| c.0.clone()))
}

pub fn said(name: &str, words: &str) {
    with(|t| {
        t.said.push((format!("{name}: {words}"), now()));
        let extra = t.said.len().saturating_sub(3);
        t.said.drain(..extra);
    });
    crate::team::calls();
    later(CAPTION_MS as i32 + 50, crate::team::calls);
}

/// La chiamata è cambiata, o è passato del tempo.
pub fn draw(call: Option<&Call>) {
    named("ccheer", Icon::Emoji, "Reagisci");
    named("ccaptions", Icon::Captions, "Sottotitoli");
    if call.is_none() {
        pick(false);
        with(|t| *t = Together::default());
    }
    // In due e senza server ognuno li fa per sé: qui non arriva niente.
    let writer = call.filter(|c| !(c.direct && c.people.len() == 2));
    let writer = writer.and_then(|c| c.people.iter().find(|p| p.captions)).map(|p| p.name.clone());
    show("ccaptions", writer.is_some());
    let on = with(|t| t.captions);
    pressed("ccaptions", on);
    let mut lines = with(|t| {
        t.said.retain(|s| now() - s.1 < CAPTION_MS as f64);
        t.said.iter().map(|s| s.0.clone()).collect::<Vec<_>>()
    });
    if let Some(w) = writer.as_ref().filter(|_| lines.is_empty()) {
        lines.push(format!("I sottotitoli li scrive il computer di {w}."));
    }
    show("subs", on && !lines.is_empty() && writer.is_some());
    let subs: HtmlElement = get("subs");
    if subs.text_content().unwrap_or_default() != lines.concat() {
        fill(&subs, lines.iter().map(|l| el("p", "", l)));
    }
}
