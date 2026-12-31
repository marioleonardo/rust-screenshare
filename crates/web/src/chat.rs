//! La chat nel browser: le stesse conversazioni dell'app. Quello che resta qui si cancella uscendo dal team.

use crate::dom::window;
use crate::dom::*;
use crate::look::{face, go, icon, look, tab, tool};
use crate::team::ask;
use crate::voice;
use seal::talk::*;
use seal::{Ring, Standing};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use video::chat::*;
use video::look::{About, Clock, Filter, Icon, Note, Part, Tab};
use video::team::rtc::Parcel;
use video::team::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

const KEEP: usize = 2000;
const PAGE: usize = 150;
/// Un vocale dura al massimo dieci minuti.
const LONG: f64 = 600e3;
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

/// Un messaggio, quante risposte ha sotto e l'ultima, e sotto quale sta.
type Row = (Message, Option<(usize, u64)>, Option<String>);

/// Quello che chiede una conferma.
#[derive(Clone, PartialEq)]
enum Sure {
    Forget,
    Purge,
    Quit,
    Delete(String),
}

/// Il menu aperto sotto un messaggio.
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Main,
    Emoji,
    Remind,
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
    /// Al posto dei filtri: il nome di una cartella, o i messaggi salvati.
    folder: Option<String>,
    marked: bool,
    /// Cosa si guarda della conversazione aperta.
    view: View,
    /// Il server conosce attività, cartelle e messaggi salvati.
    level: u32,
    pass: String,
    /// Il file più grande che il server accetta.
    max_file: u64,
    /// Numero di consegna dei file non ancora scaricati: finché non si conferma il server li tiene.
    files: HashMap<String, u64>,
    typing: HashMap<String, (String, f64)>,
    typed: f64,
    /// Quante volte si è toccato quello che si scrive: si salva quando ci si ferma.
    stale: u32,
    /// Conversazioni di cui si è chiesta la cronologia, e se ce n'è ancora.
    more: HashMap<String, bool>,
    shown: usize,
    /// Messaggio con le azioni aperte, o scelta di un'emoji per lui.
    menu: Option<(String, Menu)>,
    head: bool,
    digits: bool,
    find: Option<String>,
    jump: Option<String>,
    answer: Option<Answer>,
    sure: Option<Sure>,
    group: Option<Group>,
    drafts: HashMap<String, String>,
    /// Quelli che partiranno più tardi.
    later: Vec<Said>,
    /// Per chi si sta registrando un vocale, e da quando.
    memo: Option<(String, f64)>,
    /// I vocali già scaricati, e quello che si sta ascoltando.
    voices: HashMap<String, String>,
    /// I file arrivati direttamente, per messaggio.
    near: HashMap<String, Blob>,
    playing: Option<(String, HtmlAudioElement)>,
}

thread_local! {
    static CHAT: RefCell<Chat> = RefCell::default();
    /// Da quando si tiene premuto, e se intanto c'era da ridisegnare.
    static HELD: Cell<(Option<f64>, bool)> = const { Cell::new((None, false)) };
}

/// Ridisegnare sotto il dito farebbe perdere il clic: si aspetta che lo si alzi.
fn held() -> bool {
    let (since, _) = HELD.get();
    let yes = since.is_some_and(|t| now() - t < 3000.0);
    if yes {
        HELD.set((since, true));
    }
    yes
}

fn hold(on: bool) {
    let (_, late) = HELD.replace((on.then(now), false));
    if late && !on {
        // Dopo il clic, che arriva subito dopo.
        later(0, draw);
    }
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

/// Le bozze restano anche ricaricando. Dove si scrive cifrato no: resterebbero in chiaro.
fn save_drafts() {
    let k = mark("chat-bozze");
    with(|c| {
        let open = |slot: &str| !c.sealed(slot.split('/').next().unwrap_or(slot));
        let mut all: BTreeMap<String, String> = c.drafts.clone().into_iter().collect();
        if let Some(w) = c.with.as_ref().filter(|_| !matches!(c.answer, Some(Answer::Edit(_)))) {
            all.insert(c.view.slot(w), get::<HtmlTextAreaElement>("msg").value());
        }
        all.retain(|s, t| !t.trim().is_empty() && open(s));
        keep(&k, &all);
    });
}

/// Mette da parte quello che si stava scrivendo e passa a un'altra conversazione, o a un'altra vista.
fn turn(to: Option<String>, view: View) {
    let msg: HtmlTextAreaElement = get("msg");
    let draft = with(|c| {
        if let Some(old) = &c.with {
            if !matches!(c.answer, Some(Answer::Edit(_))) {
                c.drafts.insert(c.view.slot(old), msg.value());
            }
        }
        (c.shown, c.menu, c.head, c.find, c.answer, c.sure) = (PAGE, None, false, None, None, None);
        (c.with, c.view) = (to, view);
        c.with.as_ref().and_then(|w| c.drafts.remove(&c.view.slot(w))).unwrap_or_default()
    });
    msg.set_value(&draft);
    let under = with(|c| c.view.under().is_some());
    let hint = if under { "Rispondi qui sotto" } else { "Scrivi un messaggio, @ per nominare" };
    msg.set_placeholder(hint);
    ["poll", "when", "emoji", "task", "newfolder"].iter().for_each(|f| show(f, false));
    fill(&get("names"), []);
    save_drafts();
}

fn look_at(view: View) {
    turn(with(|c| c.with.clone()), view);
    draw();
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
        if with == self.me.tag {
            return "Note per me".into();
        }
        let g = self.office.groups.iter().find(|g| g.id == with).map(|g| g.name.clone());
        let p = g.or_else(|| self.contacts.iter().find(|c| c.tag == with).map(|c| c.name.clone()));
        let old = || {
            let m = self.threads.get(with)?.messages.iter().rev().find(|m| m.from.tag == with)?;
            Some(m.from.name.clone())
        };
        let far = || self.office.outsider(with).map(|o| o.name.clone());
        p.or_else(far).or_else(old).unwrap_or_else(|| "Conversazione di prima".into())
    }

    /// Chi c'è in questa conversazione, io per primo.
    fn team_here(&self) -> Vec<(String, String)> {
        let Some(w) = &self.with else { return Vec::new() };
        let group = self.office.groups.iter().find(|g| g.id == *w).filter(|g| !g.members.is_empty());
        let open = *w == EVERYONE || is_group(w) && group.is_none();
        let there = |t: &String| open || t == w || group.is_some_and(|g| g.members.contains(t));
        let others = self.contacts.iter().filter(|p| p.tag != self.me.tag && there(&p.tag));
        let me = [(self.me.tag.clone(), "Me".to_string())].into_iter();
        me.chain(others.map(|p| (p.tag.clone(), p.name.clone()))).collect()
    }

    fn card(&self, tag: &str) -> Card {
        self.office.card(tag).cloned().unwrap_or_default()
    }

    fn online(&self, tag: &str) -> bool {
        self.people.iter().any(|p| p.tag == tag) || self.office.outsider(tag).is_some_and(|o| o.online)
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

pub fn signed_in(me: &Person, level: u32) {
    let new = with(|c| c.me.tag != me.tag);
    if new {
        with(|c| {
            *c = Chat { me: Contact { tag: me.tag.clone(), name: me.name.clone() }, shown: PAGE, ..Chat::default() }
        });
        let (old, ring) = (kept(&mark("chat")), kept(&mark("chat-chiavi")));
        let drafts = kept(&mark("chat-bozze"));
        with(|c| {
            c.drafts = drafts.unwrap_or_default();
            c.kept = old.unwrap_or_default();
            c.ring = ring.unwrap_or_else(|| Ring::new(&me.tag));
        });
        if let Some(k) = code() {
            with(|c| c.ring.unlock(&k));
        }
        reload();
    }
    with(|c| {
        c.more.clear();
        c.level = level;
    });
    ask(Ask::Inbox { keeps: false });
}

/// Uscendo dal team non resta niente nel browser.
pub fn forget() {
    for k in ["chat", "chat-chiavi", "chat-codice", "chat-bozze"].map(mark) {
        for s in [window().local_storage().ok().flatten(), session()].into_iter().flatten() {
            let _ = s.remove_item(&k);
        }
    }
    hush();
    voice::recorded();
    let voices = with(|c| std::mem::take(&mut c.voices));
    voices.values().for_each(|u| drop(Url::revoke_object_url(u)));
    crate::people::forget();
    with(|c| *c = Chat::default());
    show("memo", false);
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
    send_as(id(), to, body)
}

fn send_as(id: String, to: &str, body: Body) -> Result<(), String> {
    let body = with(|c| c.ring.dress(&c.office, c.threads.get(to), to, &id, &body))?;
    if !body.letter() && !crate::team::linked() {
        return Err("non sei collegato: riprova tra poco".into());
    }
    // Anche reazioni, correzioni ed eliminazioni: il server non le rimanda a chi le ha fatte.
    let said = Said { id: id.clone(), from: with(|c| c.me.clone()), to: to.into(), at: clock(), body: body.clone() };
    with(|c| c.write(to, Line::Said { said, far: false }));
    save();
    ask(Ask::Say { id, to: to.into(), body });
    draw();
    Ok(())
}

/// Lo tiene il server e parte da solo, anche a browser chiuso.
fn say_later(to: &str, body: Body, at: u64) -> Result<(), String> {
    if !crate::team::linked() {
        return Err("non sei collegato: riprova tra poco".into());
    }
    let id = if with(|c| c.me.tag == to) { format!("{REMINDER}{}", id()) } else { id() };
    let body = with(|c| c.ring.dress(&c.office, None, to, &id, &body))?;
    ask(Ask::Later { id, to: to.into(), body, at });
    Ok(())
}

/// I momenti più comodi, gli stessi dell'app.
fn soon() -> Vec<(String, u64)> {
    let now = js_sys::Date::new_0();
    let ms = now.get_time();
    let at = |days: u32, hour: u32| {
        let d = js_sys::Date::new(&ms.into());
        d.set_date(now.get_date() + days);
        d.set_hours(hour);
        d.set_minutes(0);
        d.set_seconds(0);
        d.get_time() as u64
    };
    let mut all =
        vec![("Tra 20 minuti".to_string(), ms as u64 + 1_200_000), ("Tra un'ora".into(), ms as u64 + 3_600_000)];
    if now.get_hours() < 17 {
        all.push(("Stasera alle 18".into(), at(0, 18)));
    }
    all.push(("Domani alle 9".into(), at(1, 9)));
    // La domenica conta zero.
    let monday = (7 - now.get_day()) % 7 + 1;
    if monday > 1 {
        all.push(("Lunedì alle 9".into(), at(monday, 9)));
    }
    all
}

fn moment(ms: u64) -> String {
    let at = match day(ms) {
        d if d == "Oggi" => "oggi".into(),
        _ if day(ms - 86_400_000) == "Oggi" => "domani".into(),
        d => format!("il {d}"),
    };
    format!("{at} alle {}", hour(ms))
}

fn here(body: Body) {
    if let Some(w) = with(|c| c.with.clone()) {
        report(send(&w, body));
    }
}

pub fn open(tag: &str) {
    turn(Some(tag.into()), View::All);
    with(|c| (c.group, c.digits) = (None, false));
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
        let groups = c.office.groups.iter().map(|g| (g.id.clone(), g.name.clone(), "Room"));
        let far = c.office.friends().map(|o| (o.card.tag.clone(), o.name.clone(), "Altra azienda"));
        people.chain(far).chain(groups).chain([(EVERYONE.into(), "Tutto il team".into(), "Room")]).collect()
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
    for (name, on) in [("pointerdown", true), ("pointerup", false), ("pointercancel", false)] {
        crate::team::listen(&document(), name, move |_: PointerEvent| hold(on));
    }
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
    on("say", "submit", || submit(None));
    on("showlater", "click", || {
        let open = get::<HtmlElement>("when").hidden();
        if open {
            let times = soon().into_iter().map(|(name, at)| button("small", &name, move || submit(Some(at))));
            fill(&get("times"), times);
        }
        show("when", open);
    });
    on("nowhen", "click", || show("when", false));
    on("when", "submit", || {
        let at = js_sys::Date::new(&value("at").into()).get_time();
        match at > js_sys::Date::now() {
            true => submit(Some(at as u64)),
            false => text("cstate", "Scegli un momento che deve ancora venire."),
        }
    });
    on("showmemo", "click", || {
        let Some(to) = with(|c| c.with.clone()).filter(|_| with(|c| c.memo.is_none())) else { return };
        if !voice::supported() {
            return text("cstate", "Questo browser non può registrare messaggi vocali: usa l'app.");
        }
        hush();
        voice::record(|r| match r {
            // Intanto si è usciti dal team.
            Ok(()) if with(|c| c.me.tag.is_empty()) => drop(voice::recorded()),
            Ok(()) => {
                with(|c| c.memo = Some((to, now())));
                text("cstate", "");
                show("memo", true);
                lasting();
            }
            Err(e) => text("cstate", &format!("Il microfono non si apre: {e}")),
        });
    });
    on("sendmemo", "click", send_memo);
    on("nomemo", "click", || {
        voice::recorded();
        with(|c| c.memo = None);
        show("memo", false);
    });
    let msg: HtmlTextAreaElement = get("msg");
    let c = Closure::<dyn FnMut(KeyboardEvent)>::new(|e: KeyboardEvent| {
        let send = if look().enter { !e.shift_key() } else { e.ctrl_key() || e.meta_key() };
        // Mentre si compone un carattere, Invio lo conferma e basta.
        if e.key() == "Enter" && send && !e.is_composing() {
            e.prevent_default();
            submit(None);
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
    on("showtask", "click", || {
        look_at(View::Tasks);
        new_task();
    });
    on("addtask", "click", new_task);
    on("notask", "click", || {
        show("task", false);
        show("addtask", true);
    });
    on("task", "submit", || {
        let due = Some(value("tdue")).filter(|d| !d.is_empty());
        let who = with(|c| c.team_here()).into_iter().nth(selected("twho").wrapping_sub(1)).map(|p| p.0);
        here(Body::Task { text: value("twhat").trim().into(), who, due });
        show("task", false);
    });
    on("newfolder", "submit", || {
        let name = value("fname").trim().to_string();
        let Some(w) = with(|c| c.with.clone()).filter(|_| !name.is_empty()) else { return };
        prefer(|x| {
            if !x.folders.iter().any(|f| f.name == name && f.chats.contains(&w)) {
                x.file(&name, &w);
            }
        });
        show("newfolder", false);
        draw();
    });
    on("nofolder", "click", || show("newfolder", false));
    on("nocontext", "click", || {
        if let Some(Answer::Edit(_)) = with(|c| c.answer.take()) {
            get::<HtmlTextAreaElement>("msg").set_value("");
        }
        draw();
    });
    on("newgroup", "click", || edit_group(Group::default()));
    on("gdoor", "change", || show("ghint", !get::<HtmlInputElement>("gdoor").checked()));
    on("nogroup", "click", || {
        with(|c| c.group = None);
        draw();
    });
    on("group", "submit", || {
        if let Some(mut g) = with(|c| c.group.take()) {
            g.name = value("gtopic");
            // Se non la si tocca resta com'è.
            let direct = checked("gdirect");
            if direct != (g.direct == Some(true)) {
                g.direct = Some(direct);
            }
            if g.id.is_empty() && get::<HtmlInputElement>("gdoor").checked() {
                g.door = Some(Door::default());
            }
            ask(Ask::Group { group: g });
        }
        draw();
    });
    on("file", "change", || {
        let input: HtmlInputElement = get("file");
        let file = input.files().and_then(|f| f.get(0));
        let to = with(|c| c.with.clone());
        if let Some((f, to)) = file.zip(to) {
            post(to, f.clone().unchecked_into(), f.name(), None);
        }
        input.set_value("");
    });
    // Letti solo se la pagina è davvero sotto gli occhi.
    let c = Closure::<dyn FnMut()>::new(draw);
    let _ = document().add_event_listener_with_callback("visibilitychange", c.as_ref().unchecked_ref());
    c.forget();
}

/// Da quanto si registra; troppo a lungo si ferma da solo e aspetta.
fn lasting() {
    let Some((to, since)) = with(|c| c.memo.clone()) else { return };
    let gone = now() - since;
    let to = with(|c| c.name(&to));
    text("lasting", &format!("Registro per {to}: {}", length((gone / 1000.0) as u32)));
    if gone > LONG {
        return send_memo();
    }
    later(500, lasting);
}

fn length(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn send_memo() {
    let packets = voice::recorded();
    let Some((to, _)) = with(|c| c.memo.take()) else { return };
    show("memo", false);
    if packets.is_empty() {
        return text("cstate", "Non si è sentita nessuna voce.");
    }
    let secs = video::ogg::seconds(packets.len());
    let data = js_sys::Uint8Array::from(&video::ogg::write(&packets)[..]);
    let Ok(blob) = Blob::new_with_u8_array_sequence_and_options(&js_sys::Array::of1(&data), &ogg()) else { return };
    let d = js_sys::Date::new_0();
    let name = format!(
        "vocale-{}-{:02}-{:02}-{:02}{:02}{:02}.ogg",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    );
    post(to, blob, name, Some(secs));
}

fn ogg() -> BlobPropertyBag {
    let bag = BlobPropertyBag::new();
    bag.set_type("audio/ogg");
    bag
}

/// Carica un file e lo manda.
fn post(to: String, f: Blob, name: String, voice: Option<u32>) {
    spawn_local(async move {
        text("cstate", "Invio del file…");
        if voice.is_none() && crate::team::near(&to) {
            let (id, size) = (id(), f.size() as u64);
            let p = Parcel { id: id.clone(), name: name.clone(), size };
            // Se non passa di qui si prova dal server.
            if crate::pair::file(p, f.clone()).await.is_ok() {
                return report(send_as(id, &to, Body::File { name, size, file: String::new(), key: None, voice }));
            }
        }
        let sealed = with(|c| c.sealed(&to));
        let key = sealed.then(seal::new_file_key);
        let r = upload(&f, key.as_deref()).await.and_then(|file| {
            // Intanto la conversazione può essere diventata cifrata: in chiaro non deve partire.
            if with(|c| c.sealed(&to)) != sealed {
                return Err("la conversazione è cambiata, riprova".into());
            }
            if let Some(u) = voice.and_then(|_| Url::create_object_url_with_blob(&f).ok()) {
                with(|c| c.voices.insert(file.clone(), u));
            }
            send(&to, Body::File { name, size: f.size() as u64, file, key, voice })
        });
        report(r.map_err(|e| format!("File non inviato: {e}")));
    });
}

fn hush() {
    if let Some((_, a)) = with(|c| c.playing.take()) {
        a.set_onended(None);
        let _ = a.pause();
    }
}

/// Ascolta un vocale, o lo ferma.
fn play(said: String, file: String, key: Option<String>) {
    let same = with(|c| c.playing.as_ref().is_some_and(|p| p.0 == said));
    hush();
    if same {
        return draw();
    }
    // Subito, mentre c'è il gesto: alcuni browser dopo non lo permettono più.
    let Ok(a) = HtmlAudioElement::new() else { return };
    with(|c| c.playing = Some((said.clone(), a.clone())));
    draw();
    // Quelli arrivati direttamente non hanno un nome sul server.
    let known = if file.is_empty() { said.clone() } else { file.clone() };
    spawn_local(async move {
        let (name, known) = (known.clone(), with(|c| c.voices.get(&known).cloned()));
        let r = async {
            let url = match known {
                Some(u) => u,
                None => {
                    let b = take(&said, &file, key).await?;
                    let b = Blob::new_with_blob_sequence_and_options(&js_sys::Array::of1(&b), &ogg());
                    let u = b.and_then(|b| Url::create_object_url_with_blob(&b)).map_err(|e| explain(&e))?;
                    with(|c| c.voices.insert(name, u.clone()));
                    got(&said);
                    u
                }
            };
            if !with(|c| c.playing.as_ref().is_some_and(|p| p.0 == said)) {
                return Ok(());
            }
            a.set_src(&url);
            let end = Closure::once_into_js(|| {
                hush();
                draw();
            });
            a.set_onended(Some(end.unchecked_ref()));
            let p = a.play().map_err(|e| explain(&e))?;
            JsFuture::from(p).await.map(|_| ()).map_err(|e| explain(&e))
        };
        // Fermato mentre partiva: non è un errore.
        if let Err(e) = r.await {
            if with(|c| c.playing.as_ref().is_some_and(|p| p.0 == said)) {
                hush();
                report(Err(format!("Il vocale non si sente: {e}")));
            }
        }
        draw();
    });
}

/// Con `at` parte più tardi.
fn submit(at: Option<u64>) {
    let m: HtmlTextAreaElement = get("msg");
    let t = m.value().trim().to_string();
    let Some(w) = with(|c| c.with.clone()) else { return };
    if t.is_empty() {
        if at.is_some() {
            text("cstate", "Prima scrivi il messaggio.");
        }
        return;
    }
    let mentions = with(|c| mentions(&t, &[&c.contacts[..], &c.office.visitors(&w)].concat()));
    let body = match with(|c| c.answer.clone()) {
        Some(Answer::Edit(to)) => Body::Edit { to, text: t },
        Some(Answer::Reply(to, _)) => with(|c| c.view.text(t, Some(to), mentions)),
        None => with(|c| c.view.text(t, None, mentions)),
    };
    let r = match at {
        Some(_) if matches!(body, Body::Edit { .. }) => Err("una correzione parte subito".into()),
        Some(at) => say_later(&w, body, at),
        None => send(&w, body),
    };
    // Se non parte, quello che si è scritto resta lì.
    if r.is_ok() {
        m.set_value("");
        with(|c| (c.answer, c.typed) = (None, 0.0));
        show("when", false);
        typing();
        draw();
    }
    report(r);
}

/// Avvisa che si sta scrivendo e propone chi nominare.
fn typing() {
    let m: HtmlTextAreaElement = get("msg");
    let t = m.value();
    let turn = with(|c| {
        c.stale += 1;
        c.stale
    });
    later(800, move || {
        if with(|c| c.stale) == turn {
            save_drafts();
        }
    });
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
            let far = c.with.as_ref().map(|w| c.office.visitors(w)).unwrap_or_default();
            let here = c.contacts.iter().filter(|p| p.tag != c.me.tag).cloned();
            let all = here.chain(far).map(|p| p.name).chain(["tutti".into()]);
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

pub async fn bytes(b: &Blob) -> Result<Vec<u8>, String> {
    let r = Response::new_with_opt_blob(Some(b)).and_then(|r| r.array_buffer()).map_err(|e| explain(&e))?;
    let b = JsFuture::from(r).await.map_err(|e| explain(&e))?;
    Ok(js_sys::Uint8Array::new(&b).to_vec())
}

async fn upload(f: &Blob, key: Option<&str>) -> Result<String, String> {
    let most = with(|c| c.max_file);
    if f.size() > most as f64 {
        return Err(format!("questo server accetta file fino a {} MB", most >> 20));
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

/// Un file arrivato direttamente: resta nella pagina finché non la si chiude.
pub fn arrived(p: Parcel, f: Blob) {
    with(|c| c.near.insert(p.id, f));
    draw();
}

/// Preso: il server può non tenerlo più.
fn got(said: &str) {
    if let Some(n) = with(|c| c.files.remove(said)) {
        ask(Ask::Got { n });
    }
}

/// Un allegato dal server, aperto se è cifrato.
async fn take(said: &str, file: &str, key: Option<String>) -> Result<Blob, String> {
    if file.is_empty() {
        return with(|c| c.near.get(said).cloned()).ok_or("è arrivato su un altro dispositivo".into());
    }
    let r = call("GET", &format!("/team/file/{file}"), None).await?;
    if r.status() == 404 {
        got(said);
        return Err("il file sul server non c'è più".into());
    }
    if !r.ok() {
        return Err(format!("errore {}", r.status()));
    }
    let js = |e: JsValue| explain(&e);
    let blob: Blob = JsFuture::from(r.blob().map_err(js)?).await.map_err(js)?.unchecked_into();
    let Some(k) = key else { return Ok(blob) };
    let open = js_sys::Uint8Array::from(&seal::open_file(&k, &bytes(&blob).await?)?[..]);
    Blob::new_with_u8_array_sequence(&js_sys::Array::of1(&open)).map_err(js)
}

async fn download(said: String, file: String, name: String, key: Option<String>) -> Result<(), String> {
    save_as(&take(&said, &file, key).await?, &name);
    got(&said);
    Ok(())
}

/// Lo salva nella cartella dei download.
pub fn save_as(b: &Blob, name: &str) {
    let Ok(url) = Url::create_object_url_with_blob(b) else { return };
    let a = el("a", "", "");
    let _ = a.set_attribute("href", &url);
    let _ = a.set_attribute("download", name);
    a.unchecked_ref::<HtmlElement>().click();
    later(10_000, move || drop(Url::revoke_object_url(&url)));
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
    with(|c| c.write(&w, Line::Said { said, far: true }));
    if !letter {
        return;
    }
    if mine {
        with(|c| c.write(&w, Line::Sent { id: id.clone(), at }));
        let text = with(|c| Some(c.threads.get(&w)?.find(&id)?.preview()));
        let busy = with(|c| c.card(&me).status == Status::Quiet);
        if let Some(t) = text.filter(|_| n.is_some() && !busy && id.starts_with(REMINDER)) {
            crate::setup::notify(Note::new("Promemoria", t, About::Letter));
        }
        return;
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
        let about = if m.sealed { About::Sealed } else { About::Letter };
        show.then(|| Note::new(format!("{}{place}", m.from.name), m.preview(), about))
    });
    if let Some(n) = note.filter(|_| document().hidden()) {
        crate::setup::notify(n);
    }
}

pub fn event(m: Tell) {
    match m {
        Tell::Ready { pass, push, max_file, .. } => {
            with(|c| (c.pass, c.max_file) = (pass, max_file));
            crate::push::ready(push);
            // Quello che non era partito parte adesso.
            let old: Vec<(String, String, Body)> = with(|c| {
                let said = |id: &str| {
                    c.kept.lines.iter().find_map(|(w, l)| match l {
                        Line::Said { said, .. } if said.id == id => {
                            Some((w.clone(), id.to_string(), said.body.clone()))
                        }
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
            crate::abroad::mine(&with(|c| c.office.address.clone()));
            learn();
        }
        Tell::Found { tag } => crate::abroad::met(&tag),
        Tell::Typing { with: w, by } => {
            with(|c| c.typing.insert(w, (by.name, now())));
            later(5100, draw);
        }
        Tell::Notice { message } => {
            if crate::abroad::answer(&message) {
                return;
            }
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
        Tell::Later { list } => with(|c| c.later = list),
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

/// Il nome di una conversazione.
pub fn name(with_: &str) -> String {
    with(|c| c.name(with_))
}

pub fn office() -> (Office, Contact, Standing) {
    with(|c| (c.office.clone(), c.me.clone(), c.ring.standing(&c.office)))
}

/// Mi occupo io degli ospiti di questa room.
pub fn hosts(room: &str) -> bool {
    with(|c| c.office.groups.iter().any(|g| g.id == room && g.door.is_some() && g.hosts(&c.me.tag)))
}

/// «Cifra tutte» è accesa, qui o sul server.
pub fn seals_all() -> bool {
    with(|c| c.ring.all(&c.office))
}

pub fn contacts() -> Vec<Contact> {
    with(|c| c.contacts.iter().filter(|p| p.tag != c.me.tag).cloned().collect())
}

/// Anche io, per scegliere chi può fare qualcosa.
pub fn everybody() -> Vec<Contact> {
    with(|c| c.contacts.clone())
}

pub fn prefer(f: impl FnOnce(&mut Wishes)) {
    let wishes = with(|c| c.ring.choose(&mut c.office, f));
    save_ring();
    ask(Ask::Prefer { wishes });
}

/// Usa il codice fatto altrove, o ne crea uno.
pub fn enter_code(code: &str, stay: bool) -> Result<(), String> {
    let k = seal::Keys::from_code(code).ok_or("il codice non è scritto bene: controllalo")?;
    let mine = with(|c| c.card(&c.me.tag.clone()).key);
    if !mine.is_empty() && mine != k.public() {
        return Err("questo codice non è l'ultimo che hai creato, o c'è un errore".into());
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

fn new_task() {
    let names = [("Di chi la prende".to_string())].into_iter().chain(with(|c| c.team_here()).into_iter().map(|p| p.1));
    fill(&get("twho"), names.map(|n| el("option", "", &n)));
    set_value("twhat", "");
    set_value("tdue", "");
    show("task", true);
    show("addtask", false);
    let _ = get::<HtmlElement>("twhat").focus();
}

/// Il giorno di oggi, come nelle scadenze.
fn today() -> String {
    let d = js_sys::Date::new_0();
    format!("{}-{:02}-{:02}", d.get_full_year(), d.get_month() + 1, d.get_date())
}

fn edit_group(g: Group) {
    text("gtitle", if g.id.is_empty() { "Nuova room" } else { "Modifica room" });
    set_value("gtopic", &g.name);
    get::<HtmlInputElement>("gdoor").set_checked(g.door.is_some());
    show("lgdoor", g.id.is_empty() && with(|c| c.office.rules.guests));
    show("ghint", g.door.is_none());
    get::<HtmlInputElement>("gdirect").set_checked(g.direct == Some(true));
    with(|c| c.group = Some(g));
    draw();
}

fn members() {
    let Some(g) = with(|c| c.group.clone()) else { return };
    let far = |(tag, name): (&String, &String)| Contact { tag: tag.clone(), name: name.clone() };
    let mut all = contacts();
    all.extend(with(|c| c.office.invitable(&g).map(far).collect::<Vec<_>>()));
    show("lgdirect", with(|c| c.office.partner(&g).is_none()));
    // Una room già aperta resta aperta.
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
    if held() {
        return;
    }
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
            "Scegli una persona, una room, o scrivi a tutto il team."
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
    let (now_filter, folder, marked, folders, some) = with(|c| {
        let mine = &c.office.mine;
        // Una cartella svuotata sparisce, e con lei la scelta.
        c.folder.take_if(|n| !mine.folders.iter().any(|f| f.name == *n));
        c.marked &= !mine.saved.is_empty();
        (c.filter, c.folder.clone(), c.marked, mine.folders.clone(), !mine.saved.is_empty())
    });
    let plain = folder.is_none() && !marked;
    let pills = Filter::ALL.iter().map(|f| {
        toggle(f.label(), plain && *f == now_filter, |_| set(|c| (c.filter, c.folder, c.marked) = (*f, None, false)))
    });
    let shelves = folders.iter().map(|f| {
        let n = f.name.clone();
        toggle(&f.name, folder.as_ref() == Some(&f.name), move |on| {
            set(|c| (c.folder, c.marked) = (on.then(|| n.clone()), false));
        })
    });
    let saved = some.then(|| toggle("Salvati", marked, |on| set(|c| (c.folder, c.marked) = (None, on))));
    fill(&get("filters"), pills.chain(shelves).chain(saved));
    if marked {
        return bookmarks();
    }
    let within = folder.and_then(|n| folders.into_iter().find(|f| f.name == n)).map(|f| f.chats);
    let all = with(|c| {
        let mut tags: HashSet<String> = c.contacts.iter().map(|p| p.tag.clone()).collect();
        tags.extend(c.office.groups.iter().map(|g| g.id.clone()));
        tags.extend(c.office.friends().map(|o| o.card.tag.clone()));
        tags.extend(c.threads.keys().cloned());
        tags.insert(EVERYONE.into());
        tags.insert(c.me.tag.clone());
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
            .filter(|t| within.as_ref().is_none_or(|all| all.contains(&t.8)))
            .filter(|t| within.is_some() || t.7 || now_filter.keeps(t.8.is_empty() || is_group(&t.8), t.3, t.4))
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

/// I messaggi salvati, dall'ultimo.
fn bookmarks() {
    let all = with(|c| {
        let one = |k: &Mark| {
            let m = c.threads.get(&k.with).and_then(|t| t.find(&k.id));
            let who = m.map_or("", |m| if m.mine { "Tu" } else { &m.from.name });
            let text = m.map_or("Messaggio che qui non c'è".into(), |m| m.preview());
            (k.clone(), format!("{who} · {}", c.name(&k.with)), text)
        };
        c.office.mine.saved.iter().rev().map(one).collect::<Vec<_>>()
    });
    let rows = all.into_iter().map(|(k, who, text)| {
        let li = el("li", "", "");
        let b = el("button", "", "");
        let one = el("span", "who", "");
        let _ = one.append_child(&el("small", "", &who));
        let _ = one.append_child(&el("span", "name", &text));
        let _ = b.append_child(&one);
        click(&b, move || show_message(&k.with, &k.id));
        let _ = li.append_child(&b);
        li
    });
    fill(&get("talks"), rows);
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

/// Le room di cui non si aprono da sole le trasmissioni, in questo browser.
pub fn closed() -> Vec<String> {
    kept("chiuse").unwrap_or_default()
}

fn header(w: &str) {
    let (office, me, name) = with(|c| (c.office.clone(), c.me.tag.clone(), c.name(w)));
    let (head, digits, sealed, changed) = with(|c| (c.head, c.digits, c.sealed(w), c.ring.changed(w)));
    let kept = office.kept.iter().any(|k| k == w);
    let group = office.groups.iter().find(|g| g.id == w).cloned();
    let person = w != EVERYONE && !is_group(w);
    let (card, on) = with(|c| (c.card(w), c.online(w)));
    let myself = w == me;
    let back = tool(Icon::Back, "Indietro", || {
        turn(None, View::All);
        draw();
    });
    back.set_class_name("tool back");
    let mut all = vec![back, face(w, &name, person.then(|| color(on, card.status))), el("strong", "", &name)];
    if myself {
        all.push(el("span", "hint", "Appunti e promemoria, li vedi solo tu"));
    } else if person {
        let state = if on { card.status.label() } else { "Non collegato" };
        let t = if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) };
        all.push(el("span", "hint", &t));
        all.extend(office.outsider(w).map(|o| el("span", "hint", &o.address)));
    } else if let Some(g) = &group {
        let t =
            if g.members.is_empty() { "aperta a tutto il team".into() } else { format!("{} persone", g.members.len()) };
        all.push(el("span", "hint", &t));
        all.extend(office.partner(g).map(|p| el("span", "hint", &format!("con {p}"))));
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
    let gathered = with(|c| matches!(c.view, View::Tasks | View::Files));
    let pile = tool(Icon::Tasks, "Attività e file", move || {
        look_at(if gathered { View::All } else { View::Tasks });
    });
    let _ = pile.set_attribute("aria-pressed", if gathered { "true" } else { "false" });
    all.push(pile);
    // In una room temporanea si entra e basta: non squilla a nessuno.
    let room = group.as_ref().and_then(|g| Some((g.id.clone(), g.door.as_ref()?.closed)));
    let shut = room.as_ref().is_some_and(|r| r.1);
    let name = if room.is_some() { "Entra in chiamata" } else { "Chiama" };
    let ring = tool(Icon::Call, name, move || match &room {
        Some((id, _)) => crate::team::begin(id),
        None => {
            let (title, only) = callees();
            ask(Ask::Call { title, only, meeting: None });
        }
    });
    ring.set_id("ring");
    if let Some(url) = group
        .as_ref()
        .filter(|g| g.hosts(&me) && !shut)
        .and_then(|g| Some(g.door.as_ref()?.url(&crate::team::origin())))
    {
        all.push(button("small", "Copia link", move || drop(window().navigator().clipboard().write_text(&url))));
    }
    // Con un'altra azienda ci si chiama dopo essersi accettati.
    let outside = office.outsider(w);
    if !myself && !shut && outside.is_none_or(|o| o.bond == video::ally::Bond::Open) {
        all.push(ring);
    }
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
        if w == EVERYONE || group.as_ref().is_some_and(|g| office.partner(g).is_none()) {
            let w = w.to_string();
            add(toggle("Apri da sole le trasmissioni", !closed().contains(&w), move |on| {
                let mut all = closed();
                all.retain(|k| *k != w);
                if !on {
                    all.push(w.clone());
                }
                keep("chiuse", &all);
            }));
        }
        let (rules, mine) = (&office.rules, &office.mine);
        if with(|c| c.level >= 6) {
            for f in &mine.folders {
                let (name, w) = (f.name.clone(), w.to_string());
                add(toggle(&format!("Cartella {}", f.name), f.chats.contains(&w), move |_| {
                    prefer(|x| x.file(&name, &w));
                    draw();
                }));
            }
            if mine.folders.len() < MAX_FOLDERS {
                add(button("small", "Nuova cartella", || {
                    set_value("fname", "");
                    set(|c| c.head = false);
                    show("newfolder", true);
                    let _ = get::<HtmlElement>("fname").focus();
                }));
            }
        }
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
        if person && !myself && sealed {
            add(button("small", "Confronta le cifre", || set(|c| (c.digits, c.head) = (true, false))));
        }
        if let Some(o) = outside.filter(|o| o.bond == video::ally::Bond::Open) {
            let tag = o.card.tag.clone();
            add(button("small", "Blocca", move || {
                ask(Ask::Bond { tag: tag.clone(), yes: false });
                set(|c| c.head = false);
            }));
        }
        if let Some(g) = group {
            if !g.members.is_empty() {
                let mut names = with(|c| {
                    let own = |m: &String| if *m == me { c.me.name.clone() } else { c.name(m) };
                    g.members.iter().map(own).collect::<Vec<_>>()
                });
                names.sort_by_key(|n| n.to_lowercase());
                add(el("span", "hint", &format!("Ci sono {}.", names.join(", "))));
            }
            if g.by == me {
                add(button("small", "Modifica room", move || edit_group(g.clone())));
            }
            add(button("small", "Esci dalla room", || set(|c| (c.sure, c.head) = (Some(Sure::Quit), false))));
        }
        add(button("small", "Cancella da qui", || set(|c| (c.sure, c.head) = (Some(Sure::Forget), false))));
        if kept {
            add(button("small", "Cancella dal server", || set(|c| (c.sure, c.head) = (Some(Sure::Purge), false))));
        }
        all.push(row);
    }
    all.extend(outside.and_then(crate::abroad::bar));
    let fresh = with(|c| c.ring.fresh(w).iter().map(|t| c.name(t)).collect::<Vec<_>>());
    if !fresh.is_empty() {
        let row = el("div", "chips all", "");
        let _ = row.append_child(&el("span", "", &format!("Da adesso legge anche {}.", fresh.join(", "))));
        let w = w.to_string();
        let _ = row.append_child(&button("small", "Va bene", move || {
            with(|c| c.ring.noted(&w));
            save_ring();
            draw();
        }));
        all.push(row);
    }
    if changed || digits {
        let row = el("div", "stack all", "");
        if changed {
            let t = format!("La chiave di {name} è cambiata: di solito è un codice di recupero nuovo. Chiama per confrontare le cifre prima di fidarti.");
            let _ = row.append_child(&el("strong", "", &t));
        }
        let seen = with(|c| c.ring.digits(w));
        match &seen {
            Some(d) => {
                let t = format!("Leggetevi a voce queste cifre. Se {name} vede le stesse, nessuno è in mezzo.");
                let _ = row.append_child(&el("span", "hint", &t));
                let _ = row.append_child(&el("code", "", d));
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
                let yes = seen.as_ref().is_some_and(|d| with(|c| c.ring.trust(&w, d)));
                save_ring();
                reload();
                report(if yes { Ok(()) } else { Err("Le cifre sono appena cambiate: riguardale.".into()) });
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
            Sure::Quit => ("Uscire dalla room? Non riceverai più i messaggi.", "Sì, esci"),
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
    match with(|c| c.view.clone()) {
        View::All => {}
        v => {
            let row = el("div", "row all", "");
            let _ = row.append_child(&tool(Icon::Back, "Torna ai messaggi", || look_at(View::All)));
            if v.under().is_some() {
                let _ = row.append_child(&el("span", "", "Risposte sotto un messaggio"));
            } else {
                for (n, x) in [("Attività", View::Tasks), ("File", View::Files)] {
                    let _ = row.append_child(&toggle(n, v == x, move |_| look_at(x.clone())));
                }
            }
            all.push(row);
        }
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

/// Quelli già programmati in questa conversazione.
fn planned(w: &str) {
    let mut all = with(|c| c.later.iter().filter(|m| m.to == w).cloned().collect::<Vec<_>>());
    all.sort_by_key(|m| m.at);
    let rows = all.iter().take(5).map(|m| {
        let row = el("div", "row", "");
        let text = with(|c| c.ring.unwrap(m).ok().and_then(|b| b.words())).unwrap_or("messaggio cifrato".into());
        let _ = row.append_child(&el("span", "hint", &format!("Parte {}: {text}", moment(m.at))));
        let id = m.id.clone();
        let _ = row.append_child(&button("small", "Annulla", move || ask(Ask::NotLater { id: id.clone() })));
        row
    });
    let mut rows: Vec<Element> = rows.collect();
    if all.len() > 5 {
        rows.push(el("span", "hint", &format!("e altri {}", all.len() - 5)));
    }
    fill(&get("planned"), rows);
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
    planned(w);
    show("context", about.is_some());
    match about {
        Some(Answer::Reply(_, t)) => text("about", &format!("Rispondi a: {t}")),
        Some(Answer::Edit(_)) => text("about", "Stai correggendo un messaggio"),
        None => {}
    }
    let goal = with(|c| {
        let t = c.threads.get(w)?;
        Some(t.place(c.jump.as_ref().filter(|j| t.find(j).is_some())?, &c.view))
    });
    if let Some(v) = goal.filter(|v| with(|c| c.view != *v)) {
        turn(Some(w.into()), v);
        return thread(w);
    }
    let view = with(|c| c.view.clone());
    let (whole, new) = with(|c| (view == View::All, c.level >= 6));
    let shut = with(|c| c.office.outsider(w).is_some_and(crate::abroad::shut));
    show("say", !shut && !matches!(view, View::Tasks | View::Files));
    show("clip", view.under().is_none());
    show("showpoll", view.under().is_none());
    show("showmemo", view.under().is_none());
    show("showtask", view.under().is_none() && new);
    show("addtask", view == View::Tasks && new && get::<HtmlElement>("task").hidden());
    let find = with(|c| c.find.clone()).map(|f| f.to_lowercase()).filter(|f| !f.is_empty());
    let (all, hidden, pins, names, me) = with(|c| {
        let t = c.threads.get(w);
        let below = t.map(|t| t.below()).unwrap_or_default();
        let pins = t.map(|t| t.messages.as_slice()).unwrap_or_default().iter().rev();
        let all: Vec<&Message> = match t {
            None => Vec::new(),
            // Si cerca dappertutto, anche sotto i messaggi.
            Some(t) if whole && find.is_some() => t.messages.iter().collect(),
            Some(t) => t.view(&view),
        };
        if let Some(i) = c.jump.as_ref().and_then(|j| all.iter().position(|m| m.id == *j)) {
            c.shown = c.shown.max(all.len() - i + 10);
        }
        let pins: Vec<Message> = pins.filter(|m| m.pinned).take(20).cloned().collect();
        let mut names: HashMap<String, String> = c.contacts.iter().map(|p| (p.tag.clone(), p.name.clone())).collect();
        names.extend(c.office.outside.iter().map(|o| (o.card.tag.clone(), o.name.clone())));
        names.insert(c.me.tag.clone(), "Tu".into());
        let from = if find.is_some() { 0 } else { all.len().saturating_sub(c.shown) };
        let shown = all[from..].iter().filter(|m| find.as_ref().is_none_or(|f| m.has(f)));
        let extra = |m: &&Message| {
            let root = t.and_then(|t| t.root(m)).filter(|_| whole && find.is_none()).map(String::from);
            let count = below.get(m.id.as_str()).copied().filter(|_| view.under() != Some(&m.id));
            ((*m).clone(), count, root)
        };
        let shown: Vec<Row> = shown.map(extra).collect();
        (shown, from > 0, pins, names, c.me.tag.clone())
    });
    let log: HtmlElement = get("log");
    let low = log.scroll_height() - log.scroll_top() as i32 - log.client_height() < 60;
    let before = log.scroll_top();
    let place = format!("{w}{view:?}");
    let other = log.get_attribute("data-with").as_ref() != Some(&place);
    let _ = log.set_attribute("data-with", &place);
    let mut out = Vec::new();
    if find.is_none() && whole && !pins.is_empty() {
        let li = el("li", "day", if pins.len() == 1 { "Fissato: " } else { "Fissati: " });
        for p in pins {
            let id = p.id.clone();
            let _ = li.append_child(&button("quote", &p.preview(), move || set(|c| c.jump = Some(id.clone()))));
        }
        out.push(li);
    }
    let far = find.is_none() && view.under().is_none() && with(|c| c.more.get(w) == Some(&true));
    if hidden || far {
        let w = w.to_string();
        let first = with(|c| c.threads.get(&w).and_then(|t| t.messages.first().map(|m| m.at))).unwrap_or(u64::MAX);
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
            match view {
                _ if find.is_some() => "Nessun messaggio trovato.",
                View::Tasks => "Nessuna attività.",
                View::Files => "Nessun file.",
                _ => "Ancora nessun messaggio.",
            },
        ));
    }
    let mut last: Option<&Message> = None;
    let mut after = String::new();
    let jump = with(|c| c.jump.take());
    let mut aim = None;
    for (m, below, root) in &all {
        let date = day(m.at);
        if view != View::Tasks && after != date {
            out.push(el("li", "day", &date));
            after.clone_from(&date);
        }
        let same = view != View::Tasks
            && last
                .is_some_and(|l| l.from.tag == m.from.tag && m.at.saturating_sub(l.at) < 300_000 && day(l.at) == date);
        if let Some(root) = root {
            out.push(trace(m, w, root));
            last = None;
            continue;
        }
        let li = bubble(m, w, &me, &names, same, sealed, *below);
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

/// Qualcuno ha risposto sotto un messaggio più in su.
fn trace(m: &Message, w: &str, root: &str) -> Element {
    let of = with(|c| c.threads.get(w)?.find(root).map(|m| m.preview())).unwrap_or_default();
    let who = if m.mine { "Tu" } else { &m.from.name };
    let li = el("li", "trace", "");
    let root = root.to_string();
    let text = format!("{who} sotto «{of}»: {}", m.preview());
    let _ = li.append_child(&button("quote", &text, move || look_at(View::Under(root.clone()))));
    li
}

fn bubble(
    m: &Message,
    w: &str,
    me: &str,
    names: &HashMap<String, String>,
    same: bool,
    sealed: bool,
    below: Option<(usize, u64)>,
) -> Element {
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
    if with(|c| c.office.mine.saves(&m.id)) {
        info.push("salvato".into());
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
        let dots = tool(Icon::More, "Altro", move || set(|c| c.menu = (!on).then(|| (id.clone(), Menu::Main))));
        dots.set_class_name("tool dots");
        let _ = tools.append_child(&dots);
        let _ = b.append_child(&tools);
        // Due clic per rispondere.
        let (to, what) = (m.id.clone(), m.preview());
        let c = Closure::<dyn FnMut()>::new(move || reply(&to, &what)).into_js_value();
        b.unchecked_ref::<HtmlElement>().set_ondblclick(Some(c.unchecked_ref()));
    }
    let _ = b.append_child(&head);
    if let Some(r) = m.reply.as_ref().filter(|r| with(|c| c.view.under() != Some(r))) {
        let of = with(|c| c.threads.get(w)?.find(r).map(|m| format!("{}: {}", m.from.name, m.preview())));
        let r = r.clone();
        let t = of.unwrap_or_else(|| "messaggio che qui non c'è".into());
        let _ = b.append_child(&button("quote", &t, move || set(|c| (c.jump, c.find) = (Some(r.clone()), None))));
    }
    for e in content(m, me, names) {
        let _ = b.append_child(&e);
    }
    if let Some((n, at)) = below {
        let n = if n == 1 { "1 risposta".into() } else { format!("{n} risposte") };
        let id = m.id.clone();
        let open = button("small", &format!("{n}, ultima {}", hour(at)), move || look_at(View::Under(id.clone())));
        let row = el("div", "chips", "");
        let _ = row.append_child(&open);
        let _ = b.append_child(&row);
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
    if let Some((_, menu)) = menu {
        let _ = b.append_child(&actions(m, menu));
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
            Line::Said { said, .. } if said.id == id => Some(said.body.clone()),
            _ => None,
        })
    });
    if let Some(body) = body {
        ask(Ask::Say { id: id.into(), to: w.into(), body });
    }
    draw();
}

fn content(m: &Message, me: &str, names: &HashMap<String, String>) -> Vec<Element> {
    match &m.content {
        Content::Text(t) => vec![words(t)],
        Content::Gone => vec![el("p", "hint", "Messaggio eliminato")],
        Content::New => vec![el("p", "hint", "Ricarica la pagina per vedere questo messaggio")],
        Content::Locked(why) => vec![el("p", "hint", &format!("Messaggio cifrato: {why}"))],
        Content::File { file, key, voice: Some(secs), .. } => {
            let on = with(|c| c.playing.as_ref().is_some_and(|p| p.0 == m.id));
            let (id, file, key) = (m.id.clone(), file.clone(), key.clone());
            let label = format!("{} vocale, {}", if on { "Ferma" } else { "Ascolta" }, length(*secs));
            let b = button("", &label, move || play(id.clone(), file.clone(), key.clone()));
            let _ = b.set_attribute("aria-pressed", if on { "true" } else { "false" });
            vec![b]
        }
        Content::File { name, size: n, .. } if m.mine => vec![el("p", "", &format!("File: {name} ({})", size(*n)))],
        Content::File { name, file, .. } if file.is_empty() && !with(|c| c.near.contains_key(&m.id)) => {
            vec![el(
                "p",
                "hint",
                &format!("{name}: arrivato direttamente su un altro dispositivo, o prima di ricaricare la pagina"),
            )]
        }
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
        Content::Task { text, who, due } => {
            let label = el("label", "check", "");
            let tick: HtmlInputElement = el("input", "", "").unchecked_into();
            tick.set_type("checkbox");
            tick.set_checked(m.done.is_some());
            let id = m.id.clone();
            let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                let on = e.target().is_some_and(|t| t.unchecked_into::<HtmlInputElement>().checked());
                here(Body::Vote { to: id.clone(), picks: if on { vec![0] } else { vec![] } });
            });
            tick.set_onchange(Some(c.into_js_value().unchecked_ref()));
            let _ = label.append_child(&tick);
            let _ = label.append_child(&el("span", "", text));
            let name =
                |t: &String| if t == me { "te".into() } else { names.get(t).cloned().unwrap_or("qualcuno".into()) };
            let mut notes: Vec<String> = who.iter().map(|w| format!("Per {}", name(w))).collect();
            notes.extend(due.as_ref().map(|d| format!("entro {}", d.split('-').rev().collect::<Vec<_>>().join("/"))));
            notes.extend(m.done.as_ref().map(|w| format!("fatta, segnata da {}", name(w))));
            let late = m.done.is_none() && due.as_ref().is_some_and(|d| *d < today());
            if late {
                notes.push("scaduta".into());
            }
            let notes = el("small", if late { "late" } else { "" }, &notes.join(" · "));
            vec![label, notes]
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

fn actions(m: &Message, menu: Menu) -> Element {
    let row = el("div", "chips", "");
    let add = |e: Element| drop(row.append_child(&e));
    let react = |e: &'static str| {
        let to = m.id.clone();
        button("small", e, move || {
            with(|c| c.menu = None);
            here(Body::React { to: to.clone(), emoji: e.into() });
        })
    };
    if menu == Menu::Remind {
        for (name, at) in soon() {
            let what = format!("{}: {}", if m.mine { "Tu" } else { &m.from.name }, m.preview());
            add(button("small", &name, move || {
                let me = with(|c| {
                    c.menu = None;
                    c.me.tag.clone()
                });
                let r = say_later(&me, Body::text(what.clone()), at);
                let ok = r.is_ok();
                report(r);
                if ok {
                    text("cstate", &format!("Te lo ricordo {}.", moment(at)));
                }
                draw();
            }));
        }
        return row;
    }
    if menu == Menu::Emoji {
        EMOJI.iter().for_each(|e| add(react(e)));
        return row;
    }
    if look().shows(Part::Quick) {
        QUICK.iter().for_each(|e| add(react(e)));
    }
    let id = m.id.clone();
    add(button("small", "Altre emoji", move || set(|c| c.menu = Some((id.clone(), Menu::Emoji)))));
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
    if m.under.is_none() && with(|c| c.view.under().is_none()) {
        let id = m.id.clone();
        add(button("small", "Rispondi qui sotto", move || {
            look_at(View::Under(id.clone()));
            let _ = get::<HtmlElement>("msg").focus();
        }));
    }
    if with(|c| c.level >= 6) {
        let (id, on) = (m.id.clone(), with(|c| c.office.mine.saves(&m.id)));
        add(button("small", if on { "Togli dai salvati" } else { "Salva" }, move || {
            let w = with(|c| {
                c.menu = None;
                c.with.clone().unwrap_or_default()
            });
            prefer(|x| x.mark(&w, &id));
            draw();
        }));
    }
    let id = m.id.clone();
    add(button("small", "Ricordamelo", move || set(|c| c.menu = Some((id.clone(), Menu::Remind)))));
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
