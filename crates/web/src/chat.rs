//! La chat nel browser, ridotta: gli ultimi messaggi restano qui e si cancellano uscendo dal team.

use crate::dom::window;
use crate::dom::*;
use crate::team::ask;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use video::chat::*;
use video::team::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

const KEEP: usize = 300;
const MAX_FILE: f64 = 20e6;

#[derive(Serialize, Deserialize)]
struct Item {
    said: Said,
    /// "inviato", "arrivato", "letto"…
    tick: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    all: Vec<Item>,
    read: HashMap<String, u64>,
}

#[derive(Default)]
struct Chat {
    me: Contact,
    kept: Kept,
    contacts: Vec<Contact>,
    with: String,
    pass: String,
    /// Numero di consegna dei file non ancora scaricati: finché non si conferma il server li tiene.
    files: HashMap<String, u64>,
}

thread_local! {
    static CHAT: RefCell<Chat> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Chat) -> T) -> T {
    CHAT.with_borrow_mut(f)
}

fn store() -> Option<Storage> {
    window().local_storage().ok().flatten()
}

fn save() {
    let (k, v) = with(|c| {
        let extra = c.kept.all.len().saturating_sub(KEEP);
        c.kept.all.drain(..extra);
        (format!("chat-{}", c.me.tag), json(&c.kept))
    });
    let _ = store().map(|s| s.set_item(&k, &v));
}

pub fn signed_in(me: &Person) {
    with(|c| {
        if c.me.tag != me.tag {
            let old = store().and_then(|s| s.get_item(&format!("chat-{}", me.tag)).ok().flatten());
            c.kept = old.and_then(|o| parse(&o).ok()).unwrap_or_default();
        }
        c.me = Contact { tag: me.tag.clone(), name: me.name.clone() };
    });
    ask(Ask::Inbox { keeps: false });
}

/// Uscendo dal team non resta niente nel browser.
pub fn forget() {
    let k = with(|c| format!("chat-{}", std::mem::take(c).me.tag));
    let _ = store().map(|s| s.remove_item(&k));
    draw();
}

pub fn chosen() -> (String, String) {
    with(|c| {
        let name = c.contacts.iter().find(|p| p.tag == c.with).map(|p| p.name.clone());
        (c.with.clone(), name.unwrap_or_default())
    })
}

fn id() -> String {
    window().crypto().map(|c| c.random_uuid()).unwrap_or_default()
}

fn send(to: String, body: Body) {
    let said = Said { id: id(), from: with(|c| c.me.clone()), to, at: js_sys::Date::now() as u64, body };
    let a = Ask::Say { id: said.id.clone(), to: said.to.clone(), body: said.body.clone() };
    if matches!(said.body, Body::Text { .. } | Body::File { .. }) {
        with(|c| c.kept.all.push(Item { said, tick: "in attesa".into() }));
        save();
    }
    ask(a);
    draw();
}

pub fn setup() {
    let pick: HtmlElement = get("emoji");
    for e in EMOJI {
        let Ok(b) = document().create_element("button") else { return };
        b.set_text_content(Some(e));
        let _ = b.set_attribute("type", "button");
        let add = Closure::<dyn FnMut()>::new(move || {
            set_value("msg", &format!("{}{e}", get::<HtmlInputElement>("msg").value()));
            let _ = get::<HtmlElement>("msg").focus();
        });
        b.unchecked_ref::<HtmlElement>().set_onclick(Some(add.as_ref().unchecked_ref()));
        add.forget();
        let _ = pick.append_child(&b);
    }
    on("say", "submit", || {
        let text = value("msg");
        if !text.is_empty() {
            set_value("msg", "");
            send(with(|c| c.with.clone()), Body::Text { text });
        }
    });
    on("cwith", "change", || {
        with(|c| c.with = get::<HtmlSelectElement>("cwith").value());
        draw();
    });
    on("file", "change", || {
        let input: HtmlInputElement = get("file");
        let file = input.files().and_then(|f| f.get(0));
        let to = with(|c| c.with.clone());
        if let Some(f) = file {
            spawn_local(async move {
                let r = upload(&f).await;
                match r {
                    Ok(file) => send(to, Body::File { name: f.name(), size: f.size() as u64, file }),
                    Err(e) => text("cstate", &format!("File non inviato: {e}")),
                }
            });
        }
        input.set_value("");
    });
    // Letti solo se la pagina è davvero sotto gli occhi.
    let c = Closure::<dyn FnMut()>::new(draw);
    let _ = document().add_event_listener_with_callback("visibilitychange", c.as_ref().unchecked_ref());
    c.forget();
}

async fn call(method: &str, path: &str, body: Option<&File>) -> Result<Response, String> {
    let init = RequestInit::new();
    init.set_method(method);
    if let Some(b) = body {
        init.set_body(b);
    }
    let h = js_sys::Object::new();
    let pass = with(|c| format!("Bearer {}", c.pass));
    let _ = js_sys::Reflect::set(&h, &"Authorization".into(), &pass.into());
    init.set_headers(&h);
    let r = JsFuture::from(window().fetch_with_str_and_init(path, &init)).await.map_err(|e| explain(&e))?;
    Ok(r.unchecked_into())
}

async fn upload(f: &File) -> Result<String, String> {
    if f.size() > MAX_FILE {
        return Err("dal browser si arriva a 20 MB, per quelli più grandi usa l'app".into());
    }
    let r = call("POST", "/team/file", Some(f)).await?;
    let t = JsFuture::from(r.text().map_err(|e| explain(&e))?).await.map_err(|e| explain(&e))?;
    let t = t.as_string().unwrap_or_default();
    if r.ok() {
        Ok(t)
    } else {
        Err(t)
    }
}

async fn download(said: String, file: String, name: String) -> Result<(), String> {
    let r = call("GET", &format!("/team/file/{file}"), None).await?;
    let got = || {
        if let Some(n) = with(|c| c.files.remove(&said)) {
            ask(Ask::Got { n });
        }
    };
    if r.status() == 404 {
        got();
        return Err("il file sul server non c'è più".into());
    }
    if !r.ok() {
        return Err(format!("errore {}", r.status()));
    }
    let js = |e: JsValue| explain(&e);
    let blob: Blob = JsFuture::from(r.blob().map_err(js)?).await.map_err(js)?.unchecked_into();
    let url = Url::create_object_url_with_blob(&blob).map_err(js)?;
    let a = document().create_element("a").map_err(js)?;
    let _ = a.set_attribute("href", &url);
    let _ = a.set_attribute("download", &name);
    a.unchecked_ref::<HtmlElement>().click();
    later(10_000, move || drop(Url::revoke_object_url(&url)));
    got();
    Ok(())
}

pub fn event(m: Tell) {
    match m {
        Tell::Ready { pass, .. } => with(|c| c.pass = pass),
        Tell::Contacts { contacts } => with(|c| c.contacts = contacts),
        Tell::Sent { id, at } => {
            with(|c| {
                if let Some(i) = c.kept.all.iter_mut().find(|i| i.said.id == id) {
                    (i.tick, i.said.at) = ("inviato".into(), at);
                }
            });
            save();
        }
        Tell::Unsent { id, message } => {
            with(|c| {
                if let Some(i) = c.kept.all.iter_mut().find(|i| i.said.id == id) {
                    i.tick = format!("non inviato: {message}");
                }
            });
            save();
        }
        Tell::Said { n, said } => {
            let mine = with(|c| said.from.tag == c.me.tag);
            let known = with(|c| c.kept.all.iter().any(|i| i.said.id == said.id));
            if let Body::File { .. } = said.body {
                with(|c| c.files.insert(said.id.clone(), n));
            } else {
                ask(Ask::Got { n });
            }
            if let Body::Seen { ids, read } = &said.body {
                with(|c| {
                    for i in c.kept.all.iter_mut().filter(|i| ids.contains(&i.said.id)) {
                        if !mine && i.tick != "letto" {
                            i.tick = if *read { "letto" } else { "arrivato" }.into();
                        }
                    }
                });
            } else if !known {
                if !mine && said.to != EVERYONE && !matches!(said.body, Body::React { .. }) {
                    let body = Body::Seen { ids: vec![said.id.clone()], read: false };
                    ask(Ask::Say { id: id(), to: said.from.tag.clone(), body });
                }
                with(|c| c.kept.all.push(Item { said, tick: "inviato".into() }));
            }
            save();
        }
        _ => return,
    }
    draw();
}

fn draw() {
    let visible = !document().hidden();
    let (people, items, seen, unread) = with(|c| {
        let me = c.me.tag.clone();
        let talk = |i: &&Item| matches!(i.said.body, Body::Text { .. } | Body::File { .. });
        let last = c.kept.all.iter().filter(|i| i.said.with(&me) == c.with).map(|i| i.said.at).max().unwrap_or(0);
        let read = c.kept.read.get(&c.with).copied().unwrap_or(0);
        let mut seen = Vec::new();
        if visible && last > read {
            let new = c.kept.all.iter().filter(talk).filter(|i| i.said.at > read && i.said.from.tag != me);
            seen = new.filter(|i| i.said.with(&me) == c.with).map(|i| i.said.id.clone()).take(200).collect();
            c.kept.read.insert(c.with.clone(), last);
        }
        let count = |tag: &str| {
            let read = c.kept.read.get(tag).copied().unwrap_or(0);
            let new = c.kept.all.iter().filter(talk).filter(|i| i.said.at > read && i.said.from.tag != me);
            new.filter(|i| i.said.with(&me) == tag).count()
        };
        let mut people = vec![(EVERYONE.to_string(), "Tutto il team".to_string(), count(EVERYONE))];
        let others = c.contacts.iter().filter(|p| p.tag != me);
        people.extend(others.map(|p| (p.tag.clone(), p.name.clone(), count(&p.tag))));
        let unread: usize = people.iter().map(|p| p.2).sum();
        let mut items: Vec<_> = Vec::new();
        for i in c.kept.all.iter().filter(talk).filter(|i| i.said.with(&me) == c.with) {
            let mut all: HashMap<&str, &str> = HashMap::new();
            for r in &c.kept.all {
                if let Body::React { to, emoji } = &r.said.body {
                    if *to == i.said.id {
                        all.insert(&r.said.from.tag, emoji);
                    }
                }
            }
            let emoji: String = all.values().copied().collect();
            let who = if i.said.from.tag == me { "Tu".to_string() } else { i.said.from.name.clone() };
            let mine = i.said.from.tag == me;
            items.push((i.said.clone(), who, mine, if mine { i.tick.clone() } else { String::new() }, emoji));
        }
        items.sort_by_key(|i| i.0.at);
        (people, items, seen, unread)
    });
    text("ctitle", &if unread > 0 { format!("Chat ({unread})") } else { "Chat".into() });
    let select: HtmlSelectElement = get("cwith");
    select.set_text_content(None);
    for (tag, name, n) in people {
        let Ok(o) = document().create_element("option") else { return };
        let _ = o.set_attribute("value", &tag);
        o.set_text_content(Some(&if n > 0 { format!("{name} ({n})") } else { name }));
        let _ = select.append_child(&o);
    }
    select.set_value(&with(|c| c.with.clone()));
    let log: HtmlElement = get("log");
    log.set_text_content(None);
    for (said, who, mine, tick, emoji) in items {
        let (Ok(li), Ok(head)) = (document().create_element("li"), document().create_element("small")) else { return };
        if mine {
            let _ = li.set_attribute("class", "mine");
        }
        head.set_text_content(Some([who, crate::team::when(said.at / 1000), tick].join("  ").trim_end()));
        let _ = li.append_child(&head);
        match said.body {
            Body::Text { text } => {
                let Ok(p) = document().create_element("p") else { return };
                p.set_text_content(Some(&text));
                let _ = li.append_child(&p);
            }
            Body::File { name, file, .. } if !mine => {
                let Ok(b) = document().create_element("button") else { return };
                b.set_text_content(Some(&format!("Scarica {name}")));
                let id = said.id;
                let click = Closure::<dyn FnMut()>::new(move || {
                    let (id, file, name) = (id.clone(), file.clone(), name.clone());
                    spawn_local(async move {
                        if let Err(e) = download(id, file, name).await {
                            text("cstate", &format!("File non scaricato: {e}"));
                        }
                    });
                });
                b.unchecked_ref::<HtmlElement>().set_onclick(Some(&click.into_js_value().unchecked_into()));
                let _ = li.append_child(&b);
            }
            Body::File { name, .. } => {
                let Ok(p) = document().create_element("p") else { return };
                p.set_text_content(Some(&format!("File: {name}")));
                let _ = li.append_child(&p);
            }
            _ => {}
        }
        if !emoji.is_empty() {
            let Ok(p) = document().create_element("p") else { return };
            p.set_text_content(Some(&emoji));
            let _ = li.append_child(&p);
        }
        let _ = log.append_child(&li);
    }
    log.set_scroll_top(log.scroll_height().into());
    if !seen.is_empty() {
        save();
        let to = with(|c| c.with.clone());
        if to != EVERYONE {
            ask(Ask::Say { id: id(), to, body: Body::Seen { ids: seen, read: true } });
        }
    }
}
