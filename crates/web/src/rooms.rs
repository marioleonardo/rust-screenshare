//! Stanze separate: chi ha cominciato la chiamata divide le persone e poi le riporta insieme.

use crate::dom::*;
use crate::team::ask;
use std::cell::RefCell;
use std::collections::HashMap;
use video::chat::Call;
use video::team::Ask;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

#[derive(Default)]
struct Rooms {
    open: bool,
    count: usize,
    places: HashMap<u32, usize>,
    calls: Vec<Call>,
    now: Option<u32>,
    me: u32,
    guest: bool,
}

thread_local! {
    static ROOMS: RefCell<Rooms> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Rooms) -> T) -> T {
    ROOMS.with_borrow_mut(f)
}

pub fn setup() {
    on("crooms", "click", || {
        with(|r| r.open = !r.open);
        draw();
    });
}

/// Le chiamate sono cambiate.
pub fn update(calls: &[Call], now: Option<u32>, me: u32, guest: bool) {
    let same = with(|r| {
        let same = r.calls == calls && r.now == now;
        if r.now != now {
            r.open = false;
        }
        (r.calls, r.now, r.me, r.guest) = (calls.to_vec(), now, me, guest);
        same
    });
    // Un menu aperto non si chiude da solo.
    if !same {
        draw();
    }
}

fn draw() {
    let (calls, now, me, guest, open) = with(|r| (r.calls.clone(), r.now, r.me, r.guest, r.open));
    let Some(c) = calls.iter().find(|c| Some(c.id) == now).filter(|_| !guest) else {
        show("crooms", false);
        return show("rooms", false);
    };
    let main = c.of.unwrap_or(c.id);
    let rooms: Vec<&Call> = calls.iter().filter(|x| x.of == Some(main)).collect();
    let family = calls.iter().filter(|x| x.id == main || x.of == Some(main));
    let gone = !family.flat_map(|x| &x.people).any(|p| p.person == c.by.id);
    let leads = c.by.id == me || gone;
    let shown = leads || !rooms.is_empty();
    show("crooms", shown);
    crate::look::named("crooms", video::look::Icon::Rooms, "Stanze");
    pressed("crooms", open);
    show("rooms", shown && open);
    if !(shown && open) {
        return;
    }
    let all = if rooms.is_empty() { split(c, me) } else { list(&calls, c, main, rooms, leads) };
    fill(&get("rooms"), all);
}

fn list(calls: &[Call], c: &Call, main: u32, rooms: Vec<&Call>, leads: bool) -> Vec<Element> {
    let mut out = vec![el("strong", "", "Stanze aperte")];
    let hall = calls.iter().find(|x| x.id == main).filter(|_| c.of.is_some());
    for r in hall.into_iter().chain(rooms) {
        let row = el("div", "chips", "");
        let id = r.id;
        let first = match id == c.id {
            true => el("span", "hint", "Sei qui"),
            false => button("small", "Entra", move || crate::team::move_to(id)),
        };
        let _ = row.append_child(&first);
        let who: Vec<&str> = r.people.iter().map(|p| p.name.as_str()).collect();
        let who = if who.is_empty() { "nessuno".into() } else { who.join(", ") };
        let _ = row.append_child(&el("span", "", &format!("{}: {who}", r.title)));
        out.push(row);
    }
    if leads {
        out.push(button("primary", "Riporta tutti nella riunione", move || {
            with(|r| r.open = false);
            ask(Ask::Reunite { share: main });
            draw();
        }));
    }
    out
}

/// Un menu a tendina che resta com'era quando si ridisegna.
fn choice(name: &str, all: impl Iterator<Item = String>, now: usize, f: impl Fn(usize) + 'static) -> Element {
    let label = el("label", "row", "");
    let _ = label.append_child(&el("span", "", name));
    let s: HtmlSelectElement = el("select", "", "").unchecked_into();
    for t in all {
        let _ = s.append_child(&el("option", "", &t));
    }
    s.set_selected_index(now as i32);
    let k = s.clone();
    let c = Closure::<dyn FnMut()>::new(move || f(k.selected_index().max(0) as usize)).into_js_value();
    s.set_onchange(Some(c.unchecked_ref()));
    let _ = label.append_child(&s);
    label
}

fn split(c: &Call, me: u32) -> Vec<Element> {
    let count = with(|r| {
        r.count = r.count.clamp(2, 20);
        r.count
    });
    let mut out = vec![
        el("strong", "", "Dividi in stanze"),
        el("span", "hint", "Ognuno va nella sua, poi li riporti tutti qui."),
        choice("Quante", (2..=20).map(|n: usize| n.to_string()), count - 2, |i| {
            with(|r| r.count = i + 2);
            draw();
        }),
    ];
    let mut others: Vec<(u32, String)> =
        c.people.iter().filter(|p| p.person != me).map(|p| (p.person, p.name.clone())).collect();
    // I dispositivi della stessa persona si spostano insieme.
    others.dedup_by_key(|p| p.0);
    for (i, (p, name)) in others.iter().enumerate() {
        let place = with(|r| {
            let at = r.places.entry(*p).or_insert(i % count);
            *at = (*at).min(count - 1);
            *at
        });
        let p = *p;
        let names = (1..=count).map(|n| format!("Stanza {n}"));
        out.push(choice(name, names, place, move |at| _ = with(|r| r.places.insert(p, at))));
    }
    if others.is_empty() {
        out.push(el("span", "hint", "Per ora ci sei solo tu."));
        return out;
    }
    let (share, people) = (c.id, others.into_iter().map(|p| p.0).collect::<Vec<_>>());
    out.push(button("primary", "Apri le stanze", move || {
        let places = with(|r| {
            r.open = false;
            std::mem::take(&mut r.places)
        });
        let room = |n| people.iter().copied().filter(|p| places.get(p) == Some(&n)).collect();
        ask(Ask::Rooms { share, rooms: (0..count).map(room).collect() });
        draw();
    }));
    out
}
