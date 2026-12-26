//! La chat nel browser: le stesse conversazioni dell'app. Quello che resta qui si cancella uscendo dal team.

use crate::dom::window;
use crate::dom::*;
use crate::look::{face, go, icon, look, tab, tool};
use crate::team::ask;
use seal::talk::*;
use seal::{Ring, Standing};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use video::chat::*;
use video::look::{Clock, Filter, Icon, Part, Tab};
use video::team::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

const KEEP: usize = 2000;
const PAGE: usize = 150;
const MAX_FILE: f64 = 20e6;
const QUICK: [&str; 4] = ["👍", "❤", "😂", "🎉"];

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    lines: Vec<(String, Line)>,
}

#[derive(Clone)]
enum Answer {
    Reply(String, String),
    Edit(String),
}

/// Quello che chiede una conferma.
#[derive(Clone, PartialEq)]
enum Sure {
    Forget,
    Purge,
    Quit,
    Delete(String),
}

#[derive(Default)]
struct Chat {
    me: Contact,
    kept: Kept,
    threads: BTreeMap<String, Thread>,
    contacts: Vec<Contact>,
    people: Vec<Person>,
    office: Office,
    ring: Ring,
    with: Option<String>,
    filter: Filter,
    pass: String,
    /// Numero di consegna dei file non ancora scaricati: finché non si conferma il server li tiene.
    files: HashMap<String, u64>,
    typing: HashMap<String, (String, f64)>,
    typed: f64,
    /// Conversazioni di cui si è chiesta la cronologia, e se ce n'è ancora.
    more: HashMap<String, bool>,
    shown: usize,
    /// Messaggio con le azioni aperte, o scelta di un'emoji per lui.
    menu: Option<(String, bool)>,
    head: bool,
    digits: bool,
    find: Option<String>,
    jump: Option<String>,
    answer: Option<Answer>,
    sure: Option<Sure>,
    group: Option<Group>,
    drafts: HashMap<String, String>,
}

thread_local! {
    static CHAT: RefCell<Chat> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Chat) -> T) -> T {
    CHAT.with_borrow_mut(f)
}

fn mark(what: &str) -> String {
    with(|c| format!("{what}-{}", c.me.tag))
}

fn save() {
    let k = mark("chat");
    with(|c| {
        let extra = c.kept.lines.len().saturating_sub(KEEP);
        c.kept.lines.drain(..extra);
        keep(&k, &c.kept);
    });
}

fn save_ring() {
    let k = mark("chat-chiavi");
    with(|c| keep(&k, &c.ring));
}

/// Il codice di recupero sta nella scheda, o nel browser se lo si vuole.
fn session() -> Option<Storage> {
    window().session_storage().ok().flatten()
}

pub fn code() -> Option<String> {
    let k = mark("chat-codice");
    session().and_then(|s| s.get_item(&k).ok().flatten()).or_else(|| kept(&k))
}

fn set_code(code: &str, stay: bool) {
    let k = mark("chat-codice");
    if stay {
        keep(&k, &code);
    }
    let _ = session().map(|s| s.set_item(&k, code));
    with(|c| c.ring.unlock(code));
    reload();
}

impl Chat {
    fn write(&mut self, with: &str, l: Line) {
        self.threads.entry(with.into()).or_default().apply(&self.me.tag, &self.ring, l.clone());
        self.kept.lines.push((with.into(), l));
    }

    fn sealed(&self, with: &str) -> bool {
        self.ring.must(&self.office, with)
    }

    fn name(&self, with: &str) -> String {
        if with == EVERYONE {
            return "Tutto il team".into();
        }
        let g = self.office.groups.iter().find(|g| g.id == with).map(|g| g.name.clone());
        let p = g.or_else(|| self.contacts.iter().find(|c| c.tag == with).map(|c| c.name.clone()));
        let old = || {
            let m = self.threads.get(with)?.messages.iter().rev().find(|m| m.from.tag == with)?;
            Some(m.from.name.clone())
        };
        p.or_else(old).unwrap_or_else(|| "Conversazione di prima".into())
    }

    fn card(&self, tag: &str) -> Card {
        self.office.cards.iter().find(|c| c.tag == tag).cloned().unwrap_or_default()
    }

    fn online(&self, tag: &str) -> bool {
        self.people.iter().any(|p| p.tag == tag)
    }
}

/// Rilegge tutto, per esempio quando arriva il codice di recupero.
fn reload() {
    with(|c| {
        c.threads.clear();
        for (w, l) in &c.kept.lines {
            c.threads.entry(w.clone()).or_default().apply(&c.me.tag, &c.ring, l.clone());
        }
    });
    draw();
}

pub fn signed_in(me: &Person) {
    let new = with(|c| c.me.tag != me.tag);
    if new {
        with(|c| {
            *c = Chat { me: Contact { tag: me.tag.clone(), name: me.name.clone() }, shown: PAGE, ..Chat::default() }
        });
        let (old, ring) = (kept(&mark("chat")), kept(&mark("chat-chiavi")));
        with(|c| {
            c.kept = old.unwrap_or_default();
            c.ring = ring.unwrap_or_else(|| Ring::new(&me.tag));
        });
        if let Some(k) = code() {
            with(|c| c.ring.unlock(&k));
        }
        reload();
    }
    with(|c| c.more.clear());
    ask(Ask::Inbox { keeps: false });
}

/// Uscendo dal team non resta niente nel browser.
pub fn forget() {
    for k in ["chat", "chat-chiavi", "chat-codice"].map(mark) {
        for s in [window().local_storage().ok().flatten(), session()].into_iter().flatten() {
            let _ = s.remove_item(&k);
        }
    }
    with(|c| *c = Chat::default());
    draw();
}

pub fn unread() -> usize {
    with(|c| c.threads.values().map(Thread::unread).sum())
}

/// Titolo della chiamata e chi deve squillare.
fn callees() -> (String, Vec<String>) {
    with(|c| match c.with.as_deref() {
        None | Some(EVERYONE) => ("Chiamata del team".to_string(), vec![]),
        Some(w) => match c.office.groups.iter().find(|g| g.id == w) {
            Some(g) => (g.name.clone(), g.members.iter().filter(|m| **m != c.me.tag).cloned().collect()),
            None => (format!("{} e {}", c.me.name, c.name(w)), vec![w.to_string()]),
        },
    })
}

fn id() -> String {
    window().crypto().map(|c| c.random_uuid()).unwrap_or_default()
}

fn clock() -> u64 {
    js_sys::Date::now() as u64
}

fn report(r: Result<(), String>) {
    text("cstate", &r.err().unwrap_or_default());
}

fn send(to: &str, body: Body) -> Result<(), String> {
    let id = id();
    let body = with(|c| match c.sealed(to) {
        true => c.ring.wrap(&c.office, to, &id, &body),
        false => Ok(body.clone()),
    })?;
    if !body.letter() && !crate::team::linked() {
        return Err("non sei collegato: riprova tra poco".into());
    }
    // Anche reazioni, correzioni ed eliminazioni: il server non le rimanda a chi le ha fatte.
    let said = Said { id: id.clone(), from: with(|c| c.me.clone()), to: to.into(), at: clock(), body: body.clone() };
    with(|c| c.write(to, Line::Said { said }));
    save();
    ask(Ask::Say { id, to: to.into(), body });
    draw();
    Ok(())
}

fn here(body: Body) {
    if let Some(w) = with(|c| c.with.clone()) {
        report(send(&w, body));
    }
}

pub fn open(tag: &str) {
    with(|c| {
        if let Some(old) = c.with.replace(tag.into()) {
            c.drafts.insert(old, get::<HtmlTextAreaElement>("msg").value());
        }
        (c.shown, c.menu, c.head, c.find, c.answer, c.sure, c.group) = (PAGE, None, false, None, None, None, None);
        c.digits = false;
    });
    let draft = with(|c| c.drafts.remove(tag)).unwrap_or_default();
    get::<HtmlTextAreaElement>("msg").set_value(&draft);
    report(Ok(()));
    go(Tab::Chat);
}

/// Tutte le conversazioni possibili: chi, nome, che cos'è.
pub fn places() -> Vec<(String, String, &'static str)> {
    with(|c| {
        if c.me.tag.is_empty() {
            return Vec::new();
        }
        let people =
            c.contacts.iter().filter(|p| p.tag != c.me.tag).map(|p| (p.tag.clone(), p.name.clone(), "Persona"));
        let groups = c.office.groups.iter().map(|g| (g.id.clone(), g.name.clone(), "Gruppo"));
        people.chain(groups).chain([(EVERYONE.into(), "Tutto il team".into(), "Canale")]).collect()
    })
}

/// I messaggi più recenti con quelle parole: conversazione, nome, numero, testo.
pub fn search(q: &str) -> Vec<(String, String, String, String)> {
    let q = q.to_lowercase();
    with(|c| {
        let all = c.threads.iter().flat_map(|(w, t)| t.messages.iter().filter(|m| m.has(&q)).map(move |m| (w, m)));
        let mut all: Vec<_> = all.collect();
        all.sort_by_key(|(_, m)| std::cmp::Reverse(m.at));
        all.iter().take(6).map(|(w, m)| (w.to_string(), c.name(w), m.id.clone(), m.preview())).collect()
    })
}

pub fn show_message(tag: &str, id: &str) {
    with(|c| c.jump = Some(id.into()));
    open(tag);
}

/// La prossima conversazione da leggere: prima quelle in cui ti hanno nominato.
pub fn next_unread() {
    let next = with(|c| {
        let new = c.threads.iter().filter(|(w, t)| t.unread() > 0 && c.with.as_ref() != Some(w));
        new.min_by_key(|(_, t)| (!t.called(&c.me.tag), t.messages.last().map(|m| m.at))).map(|(w, _)| w.clone())
    });
    if let Some(w) = next {
        open(&w);
    }
}

pub fn setup() {
    fill(
        &get("emoji"),
        EMOJI.iter().map(|e| {
            button("", e, move || {
                let m = get::<HtmlTextAreaElement>("msg");
                m.set_value(&format!("{}{e}", m.value()));
                let _ = m.focus();
            })
        }),
    );
    on("say", "submit", submit);
    let msg: HtmlTextAreaElement = get("msg");
    let c = Closure::<dyn FnMut(KeyboardEvent)>::new(|e: KeyboardEvent| {
        let send = if look().enter { !e.shift_key() } else { e.ctrl_key() || e.meta_key() };
        // Mentre si compone un carattere, Invio lo conferma e basta.
        if e.key() == "Enter" && send && !e.is_composing() {
            e.prevent_default();
            submit();
        }
    });
    let _ = msg.add_event_listener_with_callback("keydown", c.as_ref().unchecked_ref());
    c.forget();
    on("msg", "input", typing);
    on("myself", "click", || go(Tab::Settings));
    on("showemoji", "click", || show("emoji", get::<HtmlElement>("emoji").hidden()));
    on("showpoll", "click", || show("poll", true));
    on("nopoll", "click", || show("poll", false));
    on("poll", "submit", || {
        let options: Vec<String> =
            get::<HtmlTextAreaElement>("options").value().lines().map(|l| l.trim().into()).collect();
        let options: Vec<String> = options.into_iter().filter(|o: &String| !o.is_empty()).collect();
        if !(2..=10).contains(&options.len()) {
            return text("cstate", "Scrivi da due a dieci risposte.");
        }
        here(Body::Poll { question: value("question"), options, many: checked("many") });
        get::<HtmlTextAreaElement>("options").set_value("");
        set_value("question", "");
        show("poll", false);
    });
    on("nocontext", "click", || {
        if let Some(Answer::Edit(_)) = with(|c| c.answer.take()) {
            get::<HtmlTextAreaElement>("msg").set_value("");
        }
        draw();
    });
    on("newgroup", "click", || edit_group(Group::default()));
    on("nogroup", "click", || {
        with(|c| c.group = None);
        draw();
    });
    on("group", "submit", || {
        if let Some(mut g) = with(|c| c.group.take()) {
            g.name = value("gtopic");
            ask(Ask::Group { group: g });
        }
        draw();
    });
    on("file", "change", || {
        let input: HtmlInputElement = get("file");
        let file = input.files().and_then(|f| f.get(0));
        let to = with(|c| c.with.clone());
        if let Some((f, to)) = file.zip(to) {
            spawn_local(async move {
                text("cstate", "Invio del file…");
                let sealed = with(|c| c.sealed(&to));
                let key = sealed.then(seal::new_file_key);
                let r = upload(&f, key.as_deref()).await.and_then(|file| {
                    // Intanto la conversazione può essere diventata cifrata: in chiaro non deve partire.
                    if with(|c| c.sealed(&to)) != sealed {
                        return Err("la conversazione è cambiata, riprova".into());
                    }
                    send(&to, Body::File { name: f.name(), size: f.size() as u64, file, key })
                });
                report(r.map_err(|e| format!("File non inviato: {e}")));
            });
        }
        input.set_value("");
    });
    // Letti solo se la pagina è davvero sotto gli occhi.
    let c = Closure::<dyn FnMut()>::new(draw);
    let _ = document().add_event_listener_with_callback("visibilitychange", c.as_ref().unchecked_ref());
    c.forget();
}

fn submit() {
    let m: HtmlTextAreaElement = get("msg");
    let t = m.value().trim().to_string();
    let Some(w) = with(|c| c.with.clone()).filter(|_| !t.is_empty()) else { return };
    let mentions = with(|c| mentions(&t, &c.contacts));
    let body = match with(|c| c.answer.clone()) {
        Some(Answer::Edit(to)) => Body::Edit { to, text: t },
        Some(Answer::Reply(to, _)) => Body::Text { text: t, reply: Some(to), mentions },
        None => Body::Text { text: t, reply: None, mentions },
    };
    let r = send(&w, body);
    // Se non parte, quello che si è scritto resta lì.
    if r.is_ok() {
        m.set_value("");
        with(|c| (c.answer, c.typed) = (None, 0.0));
        typing();
        draw();
    }
    report(r);
}

/// Avvisa che si sta scrivendo e propone chi nominare.
fn typing() {
    let m: HtmlTextAreaElement = get("msg");
    let t = m.value();
    if let Some(to) = with(|c| {
        let due = !t.is_empty() && now() - c.typed > 3000.0;
        c.with.clone().filter(|_| due).inspect(|_| c.typed = now())
    }) {
        ask(Ask::Typing { to });
    }
    let word = t.rfind('@').map(|i| (i, t[i + 1..].to_lowercase()));
    let word = word.filter(|(_, w)| !w.contains([' ', '\n']) && w.chars().count() < 30);
    let found: Vec<(usize, String)> = word.map_or(Vec::new(), |(i, w)| {
        with(|c| {
            let all = c.contacts.iter().filter(|p| p.tag != c.me.tag).map(|p| p.name.clone()).chain(["tutti".into()]);
            all.filter(|n| n.to_lowercase().starts_with(&w)).take(5).map(|n| (i, n)).collect()
        })
    });
    let chips = found.into_iter().map(|(i, n)| {
        button("small", &format!("@{n}"), move || {
            let m: HtmlTextAreaElement = get("msg");
            m.set_value(&format!("{}@{n} ", m.value().get(..i).unwrap_or_default()));
            let _ = m.focus();
            typing();
        })
    });
    fill(&get("names"), chips);
}

async fn call(method: &str, path: &str, body: Option<&JsValue>) -> Result<Response, String> {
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

async fn bytes(b: &Blob) -> Result<Vec<u8>, String> {
    let r = Response::new_with_opt_blob(Some(b)).and_then(|r| r.array_buffer()).map_err(|e| explain(&e))?;
    let b = JsFuture::from(r).await.map_err(|e| explain(&e))?;
    Ok(js_sys::Uint8Array::new(&b).to_vec())
}

async fn upload(f: &File, key: Option<&str>) -> Result<String, String> {
    if f.size() > MAX_FILE {
        return Err("dal browser si arriva a 20 MB, per quelli più grandi usa l'app".into());
    }
    let body: JsValue = match key {
        Some(k) => js_sys::Uint8Array::from(&seal::seal_file(k, &bytes(f).await?)?[..]).into(),
        None => f.into(),
    };
    let r = call("POST", "/team/file", Some(&body)).await?;
    let t = JsFuture::from(r.text().map_err(|e| explain(&e))?).await.map_err(|e| explain(&e))?;
    let t = t.as_string().unwrap_or_default();
    if r.ok() {
        Ok(t)
    } else {
        Err(t)
    }
}

async fn download(said: String, file: String, name: String, key: Option<String>) -> Result<(), String> {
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
    let mut blob: Blob = JsFuture::from(r.blob().map_err(js)?).await.map_err(js)?.unchecked_into();
    if let Some(k) = key {
        let open = js_sys::Uint8Array::from(&seal::open_file(&k, &bytes(&blob).await?)?[..]);
        blob = Blob::new_with_u8_array_sequence(&js_sys::Array::of1(&open)).map_err(js)?;
    }
    let url = Url::create_object_url_with_blob(&blob).map_err(js)?;
    let a = el("a", "", "");
    let _ = a.set_attribute("href", &url);
    let _ = a.set_attribute("download", &name);
    a.unchecked_ref::<HtmlElement>().click();
    later(10_000, move || drop(Url::revoke_object_url(&url)));
    got();
    Ok(())
}

/// Chi è collegato adesso.
pub fn people(all: &[Person]) {
    with(|c| c.people = all.to_vec());
    draw();
}

fn received(n: Option<u64>, said: Said) {
    let me = with(|c| c.me.tag.clone());
    let (mine, w) = (said.from.tag == me, said.with(&me).to_string());
    if let Some(n) = n {
        match said.body.file() {
            Some(_) if !mine => drop(with(|c| c.files.insert(said.id.clone(), n))),
            _ => ask(Ask::Got { n }),
        }
    }
    if with(|c| c.threads.get(&w).is_some_and(|t| t.knows(&said.id))) {
        return;
    }
    let (id, at, letter) = (said.id.clone(), said.at, said.body.letter());
    with(|c| c.write(&w, Line::Said { said }));
    if !letter {
        return;
    }
    if mine {
        return with(|c| c.write(&w, Line::Sent { id, at }));
    }
    if n.is_none() {
        return;
    }
    if w != EVERYONE && !is_group(&w) {
        let body = Body::Seen { ids: vec![id.clone()], read: false };
        ask(Ask::Say { id: self::id(), to: w.clone(), body });
    }
    let note = with(|c| {
        c.typing.remove(&w);
        let quiet = c.card(&me).status == Status::Quiet;
        let m = c.threads.get(&w)?.find(&id)?;
        let called = m.names_me(&me);
        let place = if w == EVERYONE || is_group(&w) { format!(" in {}", c.name(&w)) } else { String::new() };
        let show = !quiet && (called || !c.office.mine.mute.contains(&w));
        show.then(|| (format!("{}{place}", m.from.name), m.preview()))
    });
    if let Some((title, body)) = note.filter(|_| document().hidden()) {
        crate::setup::notify(&title, if look().preview { &body } else { "Nuovo messaggio" });
    }
}

pub fn event(m: Tell) {
    match m {
        Tell::Ready { pass, .. } => {
            with(|c| c.pass = pass);
            // Quello che non era partito parte adesso.
            let old: Vec<(String, String, Body)> = with(|c| {
                let said = |id: &str| {
                    c.kept.lines.iter().find_map(|(w, l)| match l {
                        Line::Said { said } if said.id == id => Some((w.clone(), id.to_string(), said.body.clone())),
                        _ => None,
                    })
                };
                let waiting = c.threads.values().flat_map(|t| &t.messages);
                waiting
                    .filter(|m| m.mine && m.tick == Tick::Waiting && m.error.is_none())
                    .filter_map(|m| said(&m.id))
                    .collect()
            });
            old.into_iter().for_each(|(to, id, body)| ask(Ask::Say { id, to, body }));
        }
        Tell::Contacts { contacts } => with(|c| c.contacts = contacts),
        Tell::Cards { cards } => {
            with(|c| c.office.cards = cards);
            learn();
        }
        Tell::Office { office } => {
            with(|c| {
                let cards = std::mem::take(&mut c.office.cards);
                c.office = Office { cards, ..*office };
                for (w, at) in c.office.read.clone() {
                    if c.threads.get(&w).is_some_and(|t| t.read < at) {
                        c.write(&w, Line::Read { at });
                    }
                }
            });
            learn();
        }
        Tell::Typing { with: w, by } => {
            with(|c| c.typing.insert(w, (by.name, now())));
            later(5100, draw);
        }
        Tell::Notice { message } => {
            text("cstate", &message);
            text("sstate", &message);
        }
        Tell::Past { with: w, said, more } => {
            with(|c| c.more.insert(w, more));
            said.into_iter().for_each(|s| received(None, s));
            save();
        }
        Tell::Sent { id, at } => {
            let w = with(|c| c.threads.iter().find(|(_, t)| t.find(&id).is_some()).map(|(w, _)| w.clone()));
            if let Some(w) = w {
                with(|c| c.write(&w, Line::Sent { id, at }));
                save();
            }
        }
        Tell::Unsent { id, message } => {
            let found =
                with(|c| c.threads.values_mut().find_map(|t| t.find_mut(&id)).map(|m| m.error = Some(message.clone())));
            if found.is_none() {
                text("cstate", &message);
            }
        }
        Tell::Said { n, said } => {
            received(Some(n), said);
            save();
        }
        _ => return,
    }
    draw();
}

fn learn() {
    if with(|c| c.ring.learn(&c.office)) {
        save_ring();
    }
    if with(|c| c.ring.standing(&c.office)) == Standing::Unpublished {
        if let Some(key) = with(|c| c.ring.public()) {
            ask(Ask::Key { key, replace: false });
        }
    }
    if tab() == Tab::Settings {
        crate::setup::draw();
    }
}

pub fn office() -> (Office, Contact, Standing) {
    with(|c| (c.office.clone(), c.me.clone(), c.ring.standing(&c.office)))
}

pub fn contacts() -> Vec<Contact> {
    with(|c| c.contacts.iter().filter(|p| p.tag != c.me.tag).cloned().collect())
}

pub fn prefer(f: impl FnOnce(&mut Wishes)) {
    let wishes = with(|c| {
        f(&mut c.office.mine);
        c.office.mine.clone()
    });
    ask(Ask::Prefer { wishes });
}

/// Usa il codice fatto altrove, o ne crea uno.
pub fn enter_code(code: &str, stay: bool) -> Result<(), String> {
    let k = seal::Keys::from_code(code).ok_or("il codice non è scritto bene: controllalo")?;
    let mine = with(|c| c.card(&c.me.tag.clone()).key);
    if !mine.is_empty() && mine != k.public() {
        return Err("questo codice non è l'ultimo che hai creato".into());
    }
    set_code(code, stay);
    learn();
    Ok(())
}

pub fn new_code(stay: bool) {
    set_code(&seal::new_code(), stay);
    if let Some(key) = with(|c| c.ring.public()) {
        ask(Ask::Key { key, replace: true });
    }
}

fn hour(ms: u64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    let (h, m) = (d.get_hours(), d.get_minutes());
    match look().clock {
        Clock::Day => format!("{h:02}:{m:02}"),
        Clock::Half => format!("{}:{m:02} {}", (h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" }),
    }
}

fn day(ms: u64) -> String {
    let f = |ms: f64| js_sys::Date::new(&JsValue::from_f64(ms));
    let show = |d: js_sys::Date| (d.get_date(), d.get_month() + 1, d.get_full_year());
    let (d, today) = (show(f(ms as f64)), js_sys::Date::now());
    match d {
        d if d == show(f(today)) => "Oggi".into(),
        d if d == show(f(today - 864e5)) => "Ieri".into(),
        (d, m, y) => format!("{d}/{m}/{y}"),
    }
}

fn color(online: bool, s: Status) -> &'static str {
    match (online, s) {
        (false, _) => "#8a919c",
        (_, Status::Free) => "#2ea05a",
        (_, Status::Away) => "#d99a1c",
        _ => "#d03a30",
    }
}

/// Una persona con iniziali e stato, per l'elenco del team.
pub fn person(p: &Person) -> Element {
    let card = with(|c| c.card(&p.tag));
    let li = el("li", "", "");
    let _ = li.append_child(&face(&p.tag, &p.name, Some(color(true, card.status))));
    let _ = li.append_child(&el("span", "", &p.name));
    let state = card.status.label();
    let state = if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) };
    let _ = li.append_child(&el("span", "hint", &state));
    let tag = p.tag.clone();
    let _ = li.append_child(&button("small", "Scrivi", move || open(&tag)));
    li
}

fn edit_group(g: Group) {
    text("gtitle", if g.id.is_empty() { "Nuovo gruppo" } else { "Modifica gruppo" });
    set_value("gtopic", &g.name);
    with(|c| c.group = Some(g));
    draw();
}

fn members() {
    let all = contacts();
    let Some(g) = with(|c| c.group.clone()) else { return };
    // Un canale già aperto resta aperto.
    let fixed = !g.id.is_empty() && g.members.is_empty();
    let chips = all.into_iter().filter(|_| !fixed).map(|p| {
        let on = g.members.contains(&p.tag);
        let b = button("", &p.name, move || {
            with(|c| {
                let Some(g) = &mut c.group else { return };
                match on {
                    true => g.members.retain(|m| *m != p.tag),
                    false => g.members.push(p.tag.clone()),
                }
            });
            members();
        });
        let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
        b
    });
    fill(&get("members"), chips);
}

pub fn draw() {
    let now_tab = tab();
    let signed = with(|c| !c.me.tag.is_empty());
    crate::look::badge(unread());
    show("myself", signed);
    if signed {
        let (me, card) = with(|c| (c.me.clone(), c.card(&c.me.tag.clone())));
        fill(&get("myself"), [face(&me.tag, &me.name, Some(color(true, card.status)))]);
    }
    if now_tab != Tab::Chat {
        return;
    }
    let (open, group) = with(|c| (c.with.clone(), c.group.is_some()));
    show("list", signed);
    show("group", signed && group);
    show("thread", signed && !group && open.is_some());
    show("nochat", !signed || !group && open.is_none());
    text(
        "nochat",
        if signed {
            "Scegli una persona, un gruppo, o scrivi a tutto il team."
        } else {
            "Per scrivere ai colleghi entra prima nel team."
        },
    );
    let _ = get::<HtmlElement>("p-chat").class_list().toggle_with_force("talking", group || open.is_some());
    if !signed {
        return;
    }
    if group {
        members();
    }
    if let Some(w) = open.filter(|_| !group) {
        read(&w);
        thread(&w);
    }
    talks();
}

/// Si sta guardando questa conversazione: gli altri lo vengono a sapere.
fn read(w: &str) {
    if document().hidden() {
        return;
    }
    let Some((ids, at)) = with(|c| c.threads.get(w).and_then(Thread::to_read)) else { return };
    with(|c| c.write(w, Line::Read { at }));
    save();
    ask(Ask::Read { with: w.into(), at });
    if w != EVERYONE && !is_group(w) {
        ask(Ask::Say { id: id(), to: w.into(), body: Body::Seen { ids, read: true } });
    }
    crate::look::badge(unread());
}

fn talks() {
    let l = look();
    let now_filter = with(|c| c.filter);
    let pills = Filter::ALL.iter().map(|f| toggle(f.label(), *f == now_filter, |_| set(|c| c.filter = *f)));
    fill(&get("filters"), pills);
    let all = with(|c| {
        let mut tags: HashSet<String> = c.contacts.iter().map(|p| p.tag.clone()).collect();
        tags.extend(c.office.groups.iter().map(|g| g.id.clone()));
        tags.extend(c.threads.keys().cloned());
        tags.insert(EVERYONE.into());
        tags.remove(&c.me.tag);
        let mut all: Vec<_> = tags
            .into_iter()
            .map(|w| {
                let t = c.threads.get(&w);
                let last = t.and_then(|t| t.messages.last());
                let writing =
                    c.typing.get(&w).filter(|t| now() - t.1 < 5000.0).map(|t| format!("{} sta scrivendo…", t.0));
                let draft = c.drafts.get(&w).filter(|d| !d.trim().is_empty() && c.with.as_ref() != Some(&w));
                let writing = writing.or_else(|| draft.map(|d| format!("Bozza: {d}")));
                let under =
                    writing.or_else(|| last.map(|m| format!("{}{}", if m.mine { "Tu: " } else { "" }, m.preview())));
                let card = c.card(&w);
                let person = w != EVERYONE && !is_group(&w);
                let dot = person.then(|| color(c.online(&w), card.status));
                let (unread, called) = t.map_or((0, false), |t| (t.unread(), t.called(&c.me.tag)));
                let at = last.map_or(0, |m| m.at);
                (
                    at,
                    c.name(&w),
                    under.unwrap_or(card.note),
                    unread,
                    called,
                    c.sealed(&w),
                    dot,
                    c.with.as_ref() == Some(&w),
                    w,
                )
            })
            // Quella aperta resta, anche se intanto si è letta.
            .filter(|t| t.7 || now_filter.keeps(t.8.is_empty() || is_group(&t.8), t.3, t.4))
            .collect();
        all.sort_by(|a, b| (!a.8.is_empty(), b.0, &a.1).cmp(&(!b.8.is_empty(), a.0, &b.1)));
        all
    });
    let none = all.is_empty();
    let rows = all.into_iter().map(|(at, name, under, unread, called, sealed, dot, on, tag)| {
        let li = el("li", "", "");
        let b = el("button", "", "");
        let _ = b.append_child(&face(&tag, &name, dot));
        let who = el("span", "who", "");
        let first = el("span", "line", "");
        let _ = first.append_child(&el("span", if unread > 0 { "name new" } else { "name" }, &name));
        if sealed {
            let _ = first.append_child(&icon(Icon::Lock.strokes()));
        }
        if at > 0 {
            let when = day(at);
            let when =
                if when == "Oggi" { hour(at) } else { when.rsplit_once('/').map_or(when.clone(), |d| d.0.into()) };
            let _ = first.append_child(&el("small", "", &when));
        }
        let _ = who.append_child(&first);
        if l.shows(Part::Previews) && !under.is_empty() {
            let _ = who.append_child(&el("small", if under.starts_with("Bozza: ") { "draft" } else { "" }, &under));
        }
        let _ = b.append_child(&who);
        if called {
            let _ = b.append_child(&el("strong", "", "@"));
        }
        if unread > 0 {
            let _ = b.append_child(&el("b", "", &unread.to_string()));
        }
        if on {
            let _ = b.set_attribute("aria-current", "true");
        }
        click(&b, move || open(&tag));
        let _ = li.append_child(&b);
        li
    });
    let rows: Vec<Element> = rows.collect();
    fill(&get("talks"), rows);
    if none {
        let _ = get::<HtmlElement>("talks").append_child(&el("li", "hint", "Niente da mostrare con questo filtro."));
    }
}

/// Una scelta che si accende e si spegne.
fn toggle(name: &str, on: bool, mut f: impl FnMut(bool) + 'static) -> Element {
    let b = button("small", name, move || f(!on));
    let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
    b
}

fn set(f: impl FnOnce(&mut Chat)) {
    with(f);
    draw();
}

fn header(w: &str) {
    let (office, me, name) = with(|c| (c.office.clone(), c.me.tag.clone(), c.name(w)));
    let (head, digits, sealed, changed) = with(|c| (c.head, c.digits, c.sealed(w), c.ring.changed(w)));
    let kept = office.kept.iter().any(|k| k == w);
    let group = office.groups.iter().find(|g| g.id == w).cloned();
    let person = w != EVERYONE && !is_group(w);
    let (card, on) = with(|c| (c.card(w), c.online(w)));
    let back = tool(Icon::Back, "Indietro", || set(|c| c.with = None));
    back.set_class_name("tool back");
    let mut all = vec![back, face(w, &name, person.then(|| color(on, card.status))), el("strong", "", &name)];
    if person {
        let state = if on { card.status.label() } else { "Non collegato" };
        let t = if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) };
        all.push(el("span", "hint", &t));
    } else if let Some(g) = &group {
        let t =
            if g.members.is_empty() { "canale aperto al team".into() } else { format!("{} persone", g.members.len()) };
        all.push(el("span", "hint", &t));
    }
    if sealed {
        let e = el("span", "hint pill", "");
        let _ = e.append_child(&icon(Icon::Lock.strokes()));
        let _ = e.append_child(&el("span", "", "Cifrata"));
        all.push(e);
    }
    if kept {
        all.push(el("span", "hint pill", "Sul server"));
    }
    all.push(el("span", "gap", ""));
    all.push(tool(Icon::Search, "Cerca nei messaggi", || set(|c| c.find = Some(String::new()))));
    let ring = tool(Icon::Call, "Chiama", || {
        let (title, only) = callees();
        ask(Ask::Call { title, only, meeting: None });
    });
    ring.set_id("ring");
    all.push(ring);
    let more = tool(Icon::More, "Altro", move || set(|c| c.head = !head));
    let _ = more.set_attribute("aria-pressed", if head { "true" } else { "false" });
    all.push(more);
    if head {
        let row = el("div", "chips all", "");
        let add = |e: Element| drop(row.append_child(&e));
        let flip = |f: fn(&mut Wishes) -> &mut Vec<String>| {
            let w = w.to_string();
            move |on: bool| {
                prefer(|x| {
                    f(x).retain(|k| *k != w);
                    if on {
                        f(x).push(w.clone());
                    }
                });
                draw();
            }
        };
        let (rules, mine) = (&office.rules, &office.mine);
        add(toggle("Silenziosa", mine.mute.iter().any(|k| k == w), flip(|x| &mut x.mute)));
        if rules.history == Rule::Choice && !mine.keep_all {
            add(toggle("Conserva sul server", mine.keeps(w), flip(|x| &mut x.keep)));
        }
        let open = w == EVERYONE || group.as_ref().is_some_and(|g| g.members.is_empty());
        if rules.seal == Rule::Choice && !open && !mine.seal_all {
            add(toggle("Cifra questa conversazione", mine.seals(w), flip(|x| &mut x.seal)));
        }
        if sealed && !mine.seals(w) && !office.sealed.iter().any(|k| k == w) && rules.seal != Rule::On {
            let w = w.to_string();
            add(button("small", "Torna a scrivere in chiaro", move || {
                with(|c| c.ring.relax(&c.office, &w));
                save_ring();
                draw();
            }));
        }
        if person && sealed {
            add(button("small", "Confronta le cifre", || set(|c| (c.digits, c.head) = (true, false))));
        }
        if let Some(g) = group {
            if g.by == me {
                add(button("small", "Modifica gruppo", move || edit_group(g.clone())));
            }
            add(button("small", "Esci dal gruppo", || set(|c| (c.sure, c.head) = (Some(Sure::Quit), false))));
        }
        add(button("small", "Cancella da qui", || set(|c| (c.sure, c.head) = (Some(Sure::Forget), false))));
        if kept {
            add(button("small", "Cancella dal server", || set(|c| (c.sure, c.head) = (Some(Sure::Purge), false))));
        }
        all.push(row);
    }
    if changed || digits {
        let row = el("div", "stack all", "");
        if changed {
            let t = format!("La chiave di {name} è cambiata: di solito è un codice di recupero nuovo. Chiama per confrontare le cifre prima di fidarti.");
            let _ = row.append_child(&el("strong", "", &t));
        }
        match with(|c| c.ring.digits(w)) {
            Some(d) => {
                let t = format!("Leggetevi a voce queste cifre. Se {name} vede le stesse, nessuno è in mezzo.");
                let _ = row.append_child(&el("span", "hint", &t));
                let _ = row.append_child(&el("code", "", &d));
            }
            None => {
                let _ = row.append_child(&el(
                    "span",
                    "hint",
                    "Le cifre ci sono quando tutti e due avete la cifratura attiva.",
                ));
            }
        }
        if changed {
            let w = w.to_string();
            let _ = row.append_child(&button("danger", "Sono le stesse, mi fido", move || {
                with(|c| c.ring.trust(&w));
                save_ring();
                reload();
            }));
        } else {
            let _ = row.append_child(&button("", "Chiudi", || set(|c| c.digits = false)));
        }
        all.push(row);
    }
    if let Some(q) = with(|c| c.sure.clone()) {
        let (t, yes) = match &q {
            Sure::Forget => ("Cancellare la conversazione da questo browser?", "Sì, cancella"),
            Sure::Purge => ("Cancellare dal server tutta la conversazione, per tutti?", "Sì, cancella per tutti"),
            Sure::Quit => ("Uscire dal gruppo? Non riceverai più i messaggi.", "Sì, esci"),
            Sure::Delete(_) => ("Eliminare il messaggio per tutti?", "Sì, elimina"),
        };
        let row = el("div", "chips all", "");
        let _ = row.append_child(&el("span", "", t));
        let w = w.to_string();
        let _ = row.append_child(&button("danger", yes, move || {
            with(|c| c.sure = None);
            match q.clone() {
                Sure::Forget => {
                    with(|c| {
                        c.threads.remove(&w);
                        c.kept.lines.retain(|(x, _)| *x != w);
                    });
                    save();
                }
                Sure::Purge => ask(Ask::Purge { with: w.clone() }),
                Sure::Quit => {
                    ask(Ask::Quit { group: w.clone() });
                    with(|c| c.with = None);
                }
                Sure::Delete(to) => report(send(&w, Body::Delete { to })),
            }
            draw();
        }));
        let _ = row.append_child(&button("", "No", || set(|c| c.sure = None)));
        all.push(row);
    }
    // Il campo di ricerca non si rifà mentre ci si scrive.
    let old = document().get_element_by_id("find");
    if let Some(f) = with(|c| c.find.clone()) {
        let i = old.unwrap_or_else(|| {
            let i = el("input", "all", "");
            i.set_id("find");
            let _ = i.set_attribute("placeholder", "Cerca nei messaggi");
            let _ = i.set_attribute("aria-label", "Cerca nei messaggi");
            let c = Closure::<dyn FnMut()>::new(|| {
                let f = value("find");
                with(|c| c.find = Some(f));
                draw();
            });
            i.unchecked_ref::<HtmlElement>().set_oninput(Some(c.into_js_value().unchecked_ref()));
            i
        });
        all.push(i);
        all.push(button("", "Chiudi la ricerca", || set(|c| c.find = None)));
        fill(&get("chead"), all);
        if f.is_empty() || document().active_element().is_none_or(|a| a.tag_name() == "BODY") {
            let _ = get::<HtmlElement>("find").focus();
        }
        return;
    }
    fill(&get("chead"), all);
}

fn thread(w: &str) {
    header(w);
    if with(|c| c.office.kept.iter().any(|k| k == w) && !c.more.contains_key(w)) {
        with(|c| c.more.insert(w.into(), false));
        ask(Ask::Past { with: w.into(), before: u64::MAX });
    }
    let sealed = with(|c| c.sealed(w));
    if sealed && with(|c| c.ring.public().is_none()) {
        text(
            "cstate",
            "Questa conversazione è cifrata: per scrivere serve il tuo codice di recupero, in Impostazioni, Privacy.",
        );
    }
    let about = with(|c| c.answer.clone());
    show("context", about.is_some());
    match about {
        Some(Answer::Reply(_, t)) => text("about", &format!("Rispondi a: {t}")),
        Some(Answer::Edit(_)) => text("about", "Stai correggendo un messaggio"),
        None => {}
    }
    let find = with(|c| c.find.clone()).map(|f| f.to_lowercase()).filter(|f| !f.is_empty());
    let (all, hidden, pins, names, me) = with(|c| {
        let all = c.threads.get(w).map(|t| t.messages.as_slice()).unwrap_or_default();
        if let Some(i) = c.jump.as_ref().and_then(|j| all.iter().position(|m| m.id == *j)) {
            c.shown = c.shown.max(all.len() - i + 10);
        }
        let pins: Vec<Message> = all.iter().rev().filter(|m| m.pinned).take(20).cloned().collect();
        let mut names: HashMap<String, String> = c.contacts.iter().map(|p| (p.tag.clone(), p.name.clone())).collect();
        names.insert(c.me.tag.clone(), "Tu".into());
        let from = if find.is_some() { 0 } else { all.len().saturating_sub(c.shown) };
        let shown: Vec<Message> =
            all[from..].iter().filter(|m| find.as_ref().is_none_or(|f| m.has(f))).cloned().collect();
        (shown, from > 0, pins, names, c.me.tag.clone())
    });
    let log: HtmlElement = get("log");
    let low = log.scroll_height() - log.scroll_top() as i32 - log.client_height() < 60;
    let before = log.scroll_top();
    let other = log.get_attribute("data-with").as_deref() != Some(w);
    let _ = log.set_attribute("data-with", w);
    let mut out = Vec::new();
    if find.is_none() && !pins.is_empty() {
        let li = el("li", "day", if pins.len() == 1 { "Fissato: " } else { "Fissati: " });
        for p in pins {
            let id = p.id.clone();
            let _ = li.append_child(&button("quote", &p.preview(), move || set(|c| c.jump = Some(id.clone()))));
        }
        out.push(li);
    }
    let far = find.is_none() && with(|c| c.more.get(w) == Some(&true));
    if hidden || far {
        let w = w.to_string();
        let first = all.first().map_or(u64::MAX, |m| m.at);
        out.push(button("", "Messaggi precedenti", move || {
            with(|c| c.shown += PAGE);
            if !hidden {
                ask(Ask::Past { with: w.clone(), before: first });
            }
            draw();
        }));
    }
    if all.is_empty() {
        out.push(el(
            "li",
            "day",
            if find.is_some() { "Nessun messaggio trovato." } else { "Ancora nessun messaggio." },
        ));
    }
    let mut last: Option<&Message> = None;
    let jump = with(|c| c.jump.take());
    let mut aim = None;
    for m in &all {
        let date = day(m.at);
        if last.is_none_or(|l| day(l.at) != date) {
            out.push(el("li", "day", &date));
        }
        let same =
            last.is_some_and(|l| l.from.tag == m.from.tag && m.at.saturating_sub(l.at) < 300_000 && day(l.at) == date);
        let li = bubble(m, w, &me, &names, same, sealed);
        if jump.as_ref() == Some(&m.id) {
            aim = Some(li.clone());
        }
        out.push(li);
        last = Some(m);
    }
    let writing = with(|c| c.typing.get(w).filter(|t| now() - t.1 < 5000.0).map(|t| t.0.clone()));
    if let Some(n) = writing.filter(|_| look().shows(Part::Typing)) {
        out.push(el("li", "hint", &format!("{n} sta scrivendo…")));
    }
    fill(&log, out);
    if let Some(a) = aim {
        let o = ScrollIntoViewOptions::new();
        o.set_block(ScrollLogicalPosition::Center);
        a.scroll_into_view_with_scroll_into_view_options(&o);
    } else {
        log.set_scroll_top(if low || other { log.scroll_height().into() } else { before });
    }
}

fn bubble(m: &Message, w: &str, me: &str, names: &HashMap<String, String>, same: bool, sealed: bool) -> Element {
    let l = look();
    let mut class = String::from("m");
    for (on, name) in [(m.mine, " mine"), (same, " same"), (m.names_me(me), " called")] {
        class += if on { name } else { "" };
    }
    let li = el("li", &class, "");
    if !m.mine {
        let _ = li.append_child(&face(&m.from.tag, &m.from.name, None));
    }
    let b = el("div", "", "");
    let head = el("small", "", "");
    if !same {
        let _ = head.append_child(&el("strong", "", if m.mine { "Tu" } else { &m.from.name }));
        let _ = head.append_with_str_1("  ");
    }
    let mut info = vec![hour(m.at)];
    let gone = m.content == Content::Gone;
    if m.edited {
        info.push("corretto".into());
    }
    if m.mine && !gone && l.shows(Part::Ticks) {
        let many = w == EVERYONE || is_group(w);
        info.push(if many { m.tick.min_sent() } else { m.tick }.label().into());
    }
    if sealed && !m.sealed && !gone {
        info.push("in chiaro".into());
    }
    let _ = head.append_child(&el("span", "", &info.join(" · ")));
    let menu = with(|c| c.menu.clone()).filter(|x| x.0 == m.id);
    if !gone {
        // Compaiono passandoci sopra, senza spostare niente.
        let tools = el("div", "tools", "");
        if l.shows(Part::Quick) {
            for e in &QUICK[..3] {
                let to = m.id.clone();
                let b = button("tool quick", e, move || here(Body::React { to: to.clone(), emoji: (*e).into() }));
                let _ = b.set_attribute("aria-label", &format!("Reagisci {e}"));
                let _ = tools.append_child(&b);
            }
        }
        let (to, what) = (m.id.clone(), m.preview());
        let _ = tools.append_child(&tool(Icon::Reply, "Rispondi", move || reply(&to, &what)));
        let (id, on) = (m.id.clone(), menu.is_some());
        let dots = tool(Icon::More, "Altro", move || set(|c| c.menu = (!on).then(|| (id.clone(), false))));
        dots.set_class_name("tool dots");
        let _ = tools.append_child(&dots);
        let _ = b.append_child(&tools);
        // Due clic per rispondere.
        let (to, what) = (m.id.clone(), m.preview());
        let c = Closure::<dyn FnMut()>::new(move || reply(&to, &what)).into_js_value();
        b.unchecked_ref::<HtmlElement>().set_ondblclick(Some(c.unchecked_ref()));
    }
    let _ = b.append_child(&head);
    if let Some(r) = &m.reply {
        let of = with(|c| c.threads.get(w)?.find(r).map(|m| format!("{}: {}", m.from.name, m.preview())));
        let r = r.clone();
        let t = of.unwrap_or_else(|| "messaggio che qui non c'è".into());
        let _ = b.append_child(&button("quote", &t, move || set(|c| (c.jump, c.find) = (Some(r.clone()), None))));
    }
    for e in content(m, me) {
        let _ = b.append_child(&e);
    }
    if let Some(e) = &m.error {
        let row = el("div", "chips", &format!("Non inviato: {e} "));
        let (id, w) = (m.id.clone(), w.to_string());
        let _ = row.append_child(&button("small", "Riprova", move || again(&w, &id)));
        let _ = b.append_child(&row);
    }
    if !m.reactions.is_empty() {
        let row = el("div", "chips", "");
        for (e, who) in reactions(m, names) {
            let on = m.reactions.get(me) == Some(&e);
            let (id, label) = (m.id.clone(), format!("{e} {}", who.len()));
            let t = toggle(&label, on, move |on| {
                here(Body::React { to: id.clone(), emoji: if on { e.clone() } else { String::new() } });
            });
            let _ = t.set_attribute("title", &who.join(", "));
            let _ = row.append_child(&t);
        }
        let _ = b.append_child(&row);
    }
    if let Some((_, emoji)) = menu {
        let _ = b.append_child(&actions(m, emoji));
    }
    let _ = li.append_child(&b);
    li
}

fn reply(to: &str, what: &str) {
    set(|c| (c.answer, c.menu) = (Some(Answer::Reply(to.into(), what.into())), None));
    let _ = get::<HtmlElement>("msg").focus();
}

fn again(w: &str, id: &str) {
    let body = with(|c| {
        let m = c.threads.get_mut(w)?.find_mut(id)?;
        m.error = None;
        c.kept.lines.iter().find_map(|(_, l)| match l {
            Line::Said { said } if said.id == id => Some(said.body.clone()),
            _ => None,
        })
    });
    if let Some(body) = body {
        ask(Ask::Say { id: id.into(), to: w.into(), body });
    }
    draw();
}

fn content(m: &Message, me: &str) -> Vec<Element> {
    match &m.content {
        Content::Text(t) => vec![words(t)],
        Content::Gone => vec![el("p", "hint", "Messaggio eliminato")],
        Content::Locked(why) => vec![el("p", "hint", &format!("Messaggio cifrato: {why}"))],
        Content::File { name, size: n, .. } if m.mine => vec![el("p", "", &format!("File: {name} ({})", size(*n)))],
        Content::File { name, size: n, file, key, .. } => {
            let (id, file, name, key) = (m.id.clone(), file.clone(), name.clone(), key.clone());
            let label = format!("Scarica {name} ({})", size(*n));
            vec![button("", &label, move || {
                let (id, file, name, key) = (id.clone(), file.clone(), name.clone(), key.clone());
                spawn_local(async move {
                    let r = download(id, file, name, key).await;
                    report(r.map_err(|e| format!("File non scaricato: {e}")));
                });
            })]
        }
        Content::Poll { question, options, many } => {
            let mut out = vec![el("strong", "", question)];
            let mine = m.votes.get(me).cloned().unwrap_or_default();
            let total = m.votes.values().filter(|v| !v.is_empty()).count();
            for (i, o) in options.iter().enumerate() {
                let i = i as u8;
                let (on, n) = (mine.contains(&i), m.count(i));
                let mut picks = if *many { mine.clone() } else { Vec::new() };
                picks.retain(|p| *p != i);
                if !on {
                    picks.push(i);
                }
                let id = m.id.clone();
                out.push(toggle(&format!("{o} ({n})"), on, move |_| {
                    here(Body::Vote { to: id.clone(), picks: picks.clone() });
                }));
                let bar = el("meter", "", "");
                let _ = bar.set_attribute("max", &total.max(1).to_string());
                let _ = bar.set_attribute("value", &n.to_string());
                out.push(bar);
            }
            out.push(el("small", "", &format!("Risposte: {total}")));
            out
        }
    }
}

/// Il testo, con i link che si aprono in un'altra scheda.
fn words(t: &str) -> Element {
    let p = el("p", "", "");
    for w in t.split_inclusive(char::is_whitespace) {
        let u = w.trim();
        if u.starts_with("https://") || u.starts_with("http://") {
            let a = el("a", "", u);
            for (k, v) in [("href", u), ("target", "_blank"), ("rel", "noopener noreferrer")] {
                let _ = a.set_attribute(k, v);
            }
            let _ = p.append_child(&a);
            let _ = p.append_with_str_1(&w[w.trim_end().len()..]);
        } else {
            let _ = p.append_with_str_1(w);
        }
    }
    p
}

fn actions(m: &Message, emoji: bool) -> Element {
    let row = el("div", "chips", "");
    let add = |e: Element| drop(row.append_child(&e));
    let react = |e: &'static str| {
        let to = m.id.clone();
        button("small", e, move || {
            with(|c| c.menu = None);
            here(Body::React { to: to.clone(), emoji: e.into() });
        })
    };
    if emoji {
        EMOJI.iter().for_each(|e| add(react(e)));
        return row;
    }
    if look().shows(Part::Quick) {
        QUICK.iter().for_each(|e| add(react(e)));
    }
    let id = m.id.clone();
    add(button("small", "Altre emoji", move || set(|c| c.menu = Some((id.clone(), true)))));
    let answer = |name: &str, a: Answer, draft: Option<String>| {
        button("small", name, move || {
            if let Some(d) = &draft {
                get::<HtmlTextAreaElement>("msg").set_value(d);
            }
            set(|c| (c.answer, c.menu) = (Some(a.clone()), None));
            let _ = get::<HtmlElement>("msg").focus();
        })
    };
    add(answer("Rispondi", Answer::Reply(m.id.clone(), m.preview()), None));
    let (to, on) = (m.id.clone(), !m.pinned);
    add(button("small", if on { "Fissa in alto" } else { "Togli dai fissati" }, move || {
        with(|c| c.menu = None);
        here(Body::Pin { to: to.clone(), on });
    }));
    if let Content::Text(t) = &m.content {
        if window().is_secure_context() {
            let t = t.clone();
            add(button("small", "Copia", move || {
                let _ = window().navigator().clipboard().write_text(&t);
                set(|c| c.menu = None);
            }));
        }
        if m.mine {
            add(answer("Correggi", Answer::Edit(m.id.clone()), Some(t.clone())));
        }
    }
    if m.mine {
        let id = m.id.clone();
        add(button("small", "Elimina per tutti", move || {
            set(|c| (c.sure, c.menu) = (Some(Sure::Delete(id.clone())), None));
        }));
    }
    row
}
