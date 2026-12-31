//! Il team nel browser: accesso con Zitadel, schermi dei colleghi, voce, puntatore, controllo.

use crate::dom::window;
use crate::dom::*;
use crate::{
    board, camera, caster, chat,
    home::{read, set_link},
    pair, people, rooms, viewer, voice,
};
use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use video::chat::{room_code, Call, Knock, Meeting};
use video::look::Icon;
use video::team::*;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

#[derive(Default)]
struct Team {
    login: Option<Login>,
    socket: Option<Socket>,
    me: u32,
    /// La versione dell'app che si scarica da qui.
    app: String,
    people: Vec<Person>,
    shares: Vec<Share>,
    seen: HashSet<String>,
    /// Trasmissione aperta adesso, mia o di altri.
    now: Option<u32>,
    mine: bool,
    /// Il link aperto a tutti è acceso.
    open: bool,
    mic: bool,
    listen: bool,
    /// Sento la chiamata. Spento da solo se ci sono già dentro da un altro dispositivo.
    hear: bool,
    seq: u16,
    asked: Option<u32>,
    pointers: HashMap<u32, ([f32; 2], f64)>,
    last: f64,
    scroll: (f64, f64),
    calls: Vec<Call>,
    meetings: Vec<Meeting>,
    /// La prossima riunione da proporre, e quelle rimandate.
    next: Option<(String, u64)>,
    later: HashSet<(String, u64)>,
    /// La chiamata in cui sono.
    call: Option<u32>,
    /// Entrato da un link: riunione, PIN, nome. Per una room la riunione è vuota e il PIN è il suo codice.
    guest: Option<(String, String, String)>,
    /// Questa scheda è una chiamata di un'altra azienda, e quante volte non ci si è riusciti a collegare.
    away: bool,
    tries: u8,
}

impl Team {
    /// Ho la mano alzata.
    fn hand(&self) -> bool {
        let call = self.calls.iter().find(|c| Some(c.id) == self.call);
        call.is_some_and(|c| c.people.iter().any(|p| p.is_me(self.me) && p.hand))
    }
}

thread_local! {
    static TEAM: RefCell<Team> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Team) -> T) -> T {
    TEAM.with_borrow_mut(f)
}

/// Il nome con cui questo browser appare tra i miei dispositivi.
fn browser() -> String {
    let agent = window().navigator().user_agent().unwrap_or_default();
    let known = [("Edg", "edge"), ("OPR", "opera"), ("Firefox", "firefox"), ("Chrome", "chrome"), ("Safari", "safari")];
    known.into_iter().find(|k| agent.contains(k.0)).map_or("browser", |k| k.1).into()
}

/// Il codice di questa scheda: resta ricaricando, così non sembra un dispositivo nuovo.
fn device() -> String {
    held("device").unwrap_or_else(|| {
        let new = window().crypto().map(|c| c.random_uuid()).unwrap_or_default();
        let _ = vault().set_item("device", &new);
        new
    })
}

/// Resta collegato anche dopo aver chiuso la pagina. In quella installata sì, se non si dice di no.
fn stays() -> bool {
    kept::<u8>("resta").map_or_else(crate::push::installed, |r| r == 1)
}

/// Dove sta l'accesso: in questa scheda, e sparisce con lei, oppure in questo browser.
fn vault() -> Storage {
    let local = stays().then(|| window().local_storage().ok().flatten()).flatten();
    local.unwrap_or_else(store)
}

fn held(k: &str) -> Option<String> {
    vault().get_item(k).ok().flatten().filter(|v| !v.is_empty())
}

fn store() -> Storage {
    window().session_storage().ok().flatten().expect("sessionStorage")
}

fn saved(k: &str) -> Option<String> {
    store().get_item(k).ok().flatten().filter(|v| !v.is_empty())
}

fn field(v: &JsValue, k: &str) -> Option<String> {
    js_sys::Reflect::get(v, &k.into()).ok()?.as_string()
}

async fn fetch(url: &str, form: Option<String>) -> Result<JsValue, String> {
    let js = |e: JsValue| explain(&e);
    let init = RequestInit::new();
    if let Some(b) = form {
        init.set_method("POST");
        init.set_body(&b.into());
        let h = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&h, &"Content-Type".into(), &"application/x-www-form-urlencoded".into());
        init.set_headers(&h);
    }
    let r: Response = JsFuture::from(window().fetch_with_str_and_init(url, &init)).await.map_err(js)?.unchecked_into();
    if !r.ok() {
        return Err(format!("errore {}", r.status()));
    }
    JsFuture::from(r.json().map_err(js)?).await.map_err(js)
}

fn form(all: &[(&str, &str)]) -> String {
    let p = UrlSearchParams::new().expect("parametri");
    all.iter().for_each(|(k, v)| p.append(k, v));
    String::from(p.to_string())
}

fn state(s: &str) {
    text("tstate", s);
}

pub fn me() -> u32 {
    with(|t| t.me)
}

pub fn setup() {
    on("signin", "click", || {
        spawn_local(async {
            if let Err(e) = sign_in().await {
                state(&format!("Accesso non riuscito: {e}"));
            }
        })
    });
    get::<HtmlInputElement>("stay").set_checked(stays());
    on("stay", "change", || keep("resta", &(get::<HtmlInputElement>("stay").checked() as u8)));
    on("signout", "click", || {
        set_mic(false);
        set_cam(false);
        chat::forget();
        crate::push::leave();
        for k in ["refresh", "device"] {
            let _ = vault().remove_item(k);
        }
        let _ = store().clear();
        with(|t| *t = Team { login: t.login.take(), ..Team::default() });
        calls();
        show("inside", false);
        show_login(true);
        ["tshare", "orlink", "newmeeting", "plan"].into_iter().for_each(|i| show(i, false));
        fill(&get("meetings"), []);
        text("mstate", "Per vedere le riunioni entra prima nel team.");
        state("Sei uscito dal team.");
    });
    on("tshare", "click", || ask(Ask::Share { title: "Schermo dal browser".into(), only: Vec::new(), group: None }));
    on("cshow", "click", || get::<HtmlElement>("tshare").click());
    on("open", "click", || {
        if let Some(share) = with(|t| t.now) {
            ask(Ask::OpenLink { share, on: !with(|t| t.open) });
        }
    });
    on("mic", "click", || set_mic(!with(|t| t.mic)));
    on("cmic", "click", || set_mic(!with(|t| t.mic)));
    on("chear", "click", || {
        let on = with(|t| {
            t.hear = !t.hear;
            t.hear
        });
        if !on {
            voice::deaf();
        }
        calls();
    });
    on("ccam", "click", || set_cam(!camera::on()));
    board::setup();
    rooms::setup();
    crate::together::setup();
    crate::abroad::setup();
    on("cdirect", "click", || {
        let c = with(|t| t.calls.iter().find(|c| Some(c.id) == t.call).cloned());
        if let Some(c) = c {
            ask(Ask::Direct { share: c.id, on: !c.direct });
        }
    });
    on("hangup", "click", hang_up);
    on("soongo", "click", || {
        if let Some((id, _)) = with(|t| t.next.clone()) {
            begin(&id);
        }
    });
    on("soonno", "click", || {
        with(|t| t.later.extend(t.next.take()));
        show("soon", false);
    });
    pulse();
    on("hand", "click", || {
        let Some(share) = with(|t| t.call) else { return };
        ask(Ask::Hand { share, on: !with(|t| t.hand()) });
    });
    on("enter", "submit", || {
        let name = value("gname");
        with(|t| {
            if let Some(g) = &mut t.guest {
                g.2 = name;
            }
        });
        visit();
    });
    chat::setup();
    crate::plan::setup();
    if let Some((meeting, pin)) = invited() {
        // Chi ha il link entra senza account: il resto della pagina non serve.
        let room = meeting.is_empty();
        let known = held("refresh").is_some();
        let code = pin.clone();
        let staff = move || {
            let _ = store().set_item("room", &code);
            let _ = window().location().set_href(if known { "/" } else { "/?entra" });
        };
        if room && known {
            return staff();
        }
        with(|t| (t.guest, t.listen) = (Some((meeting, pin, String::new())), true));
        if room {
            text("gtitle2", "Sei invitato in una room");
            text("genter", "Chiedi di entrare");
            show("gstaff", true);
            on("gstaff", "click", staff);
        }
        show("guest", true);
        crate::look::bare();
        input();
        return;
    }
    on("yes", "click", || {
        show("ask", false);
        set_mic(true);
    });
    on("no", "click", || show("ask", false));
    on("listen", "click", || {
        let on = with(|t| {
            t.listen = !t.listen;
            t.listen
        });
        pressed("listen", on);
    });
    on("control", "click", || {
        let Some(share) = with(|t| t.now) else { return };
        if driving() {
            ask(Ask::LetControl { share, people: Vec::new() });
        } else {
            ask(Ask::AskControl { share });
            text("control", "Controllo richiesto…");
            later(10_000, update);
        }
    });
    input();
    if let Some(ticket) = passing() {
        // Chi sono lo dice il mio server, che fa da tramite.
        through(format!("/away/{ticket}"));
        with(|t| (t.guest, t.away, t.listen) = (Some(Default::default()), true, true));
        text("gtitle2", "Chiamata con un'altra azienda");
        get::<HtmlElement>("gname").parent_element().into_iter().for_each(|e| drop(e.set_attribute("hidden", "")));
        show("genter", false);
        show("guest", true);
        crate::look::bare();
        return visit();
    }
    spawn_local(async {
        // Senza team la pagina resta quella semplice.
        let c = match fetch("/team/config", None).await {
            Ok(c) if c.is_object() => c,
            _ => return,
        };
        let get = |k: &str| field(&c, k).unwrap_or_default();
        let login = Login {
            issuer: get("issuer"),
            client_id: get("client_id"),
            web_client_id: get("web_client_id"),
            scopes: get("scopes"),
        };
        with(|t| t.login = Some(login));
        show("team", true);
        show("noteam", false);
        if document().get_element_by_id("stage").is_some_and(|s| s.has_attribute("hidden")) {
            crate::look::go(video::look::Tab::Team);
        }
        let q = UrlSearchParams::new_with_str(&window().location().search().unwrap_or_default());
        let q = |k: &str| q.as_ref().ok().and_then(|q| q.get(k));
        if q("state").is_some() {
            let back = finish(q("code"), q("state")).await;
            let h = window().history().expect("cronologia");
            let _ = h.replace_state_with_url(&JsValue::NULL, "", Some("/"));
            if let Err(e) = back {
                return state(&format!("Accesso non riuscito: {e}"));
            }
        }
        if held("refresh").is_some() {
            connect().await;
        } else if q("entra").is_some() {
            if let Err(e) = sign_in().await {
                state(&format!("Accesso non riuscito: {e}"));
            }
        }
    });
}

/// Riunione e PIN dal link: #riunione=…&pin=…, oppure #room=codice.
fn invited() -> Option<(String, String)> {
    let hash = window().location().hash().unwrap_or_default();
    let q = |k: &str| hash.trim_start_matches('#').split('&').find_map(|p| Some(p.strip_prefix(k)?.to_string()));
    if let Some(code) = q("room=") {
        return Some((String::new(), room_code(&code)?));
    }
    Some((q("riunione=")?, q("pin=")?))
}

/// Il biglietto di una chiamata di un'altra azienda: #away=…
fn passing() -> Option<String> {
    let hash = window().location().hash().unwrap_or_default();
    let t = hash.trim_start_matches('#').strip_prefix("away=")?;
    (t.len() == 32 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_string())
}

fn visit() {
    let Some((meeting, pin, name)) = with(|t| t.guest.clone()) else { return };
    text("gstate", "Collegamento…");
    let hello = Ask::Guest { version: TEAM_VERSION, level: LEVEL, name, meeting, pin, device: device() };
    let s = Socket::raw("/team", json(&hello), event);
    with(|t| t.socket = Some(s));
}

/// Giorno e ora nel fuso di chi guarda.
pub fn when(secs: u64) -> String {
    let d = js_sys::Date::new(&JsValue::from_f64(secs as f64 * 1000.0));
    let two = |n: u32| format!("{n:02}");
    let time = format!("{}:{}", two(d.get_hours()), two(d.get_minutes()));
    let today = js_sys::Date::new_0();
    match (d.get_date(), d.get_month()) == (today.get_date(), today.get_month()) {
        true => time,
        false => format!("{}/{} {time}", two(d.get_date()), two(d.get_month() + 1)),
    }
}

/// In un'altra stanza della stessa riunione.
pub fn move_to(call: u32) {
    enter(call);
    calls();
}

fn enter(call: u32) {
    let away = with(|t| t.calls.iter().find(|c| c.id == call).and_then(|c| c.away.clone()));
    if let Some(ticket) = away {
        // Una scheda sua: questa resta collegata al mio server.
        hang_up();
        let _ = window().open_with_url_and_target_and_features(&format!("/#away={ticket}"), "_blank", "noopener");
        return;
    }
    // Microfono e webcam li riapre chi vuole, sapendo chi c'è.
    set_mic(false);
    set_cam(false);
    let old = with(|t| {
        // In una stanza si va con l'audio com'era; se ci sono già da un altro dispositivo, qui parte spento.
        let inside = t.calls.iter().find(|c| c.id == call);
        let twin = inside.is_some_and(|c| c.people.iter().any(|p| p.person == t.me && !p.is_me(t.me)));
        t.hear = if t.call.is_some() { t.hear } else { !twin };
        t.call.replace(call)
    });
    if let Some(old) = old.filter(|o| *o != call) {
        pair::apart(old);
    }
    ask(Ask::Join { share: call });
    // L'elenco con questa chiamata arriva subito dopo. Il microfono della trasmissione lascia il posto a quello della chiamata.
    show("mic", false);
}

fn hang_up() {
    set_mic(false);
    set_cam(false);
    if let Some(share) = with(|t| t.call.take()) {
        pair::apart(share);
        ask(Ask::Leave { share });
    }
    voice::silence();
    if with(|t| t.guest.take()).is_some() {
        with(|t| t.socket = None);
        viewer::stop();
        home(if with(|t| t.away) { "Sei uscito dalla chiamata." } else { "Sei uscito dalla riunione." });
        show("inside", false);
        show("team", false);
    }
    calls();
}

/// Chi registra va detto sempre, a tutti.
fn recording() {
    let names = with(|t| {
        let name = |p: u32| t.people.iter().find(|x| x.id == p).map_or("Qualcuno".to_string(), |x| x.name.clone());
        let share = t.shares.iter().filter(|s| Some(s.id) == t.now).flat_map(|s| &s.guests);
        let call = t.calls.iter().filter(|c| Some(c.id) == t.call).flat_map(|c| &c.people);
        let mut all: Vec<String> = share.filter(|g| g.recording).map(|g| name(g.person)).collect();
        all.extend(call.filter(|p| p.recording).map(|p| p.name.clone()));
        all.sort();
        all.dedup();
        all
    });
    show("recording", !names.is_empty());
    text("recording", &format!("Sta registrando: {}", names.join(", ")));
}

/// I tasti veloci di una chiamata. Vero se è stato usato.
pub fn key(code: &str, alt: bool) -> bool {
    let Some(share) = calling() else { return false };
    match (code, alt) {
        ("KeyD", false) => set_mic(!with(|t| t.mic)),
        ("KeyE", false) => set_cam(!camera::on()),
        ("KeyH", true) => ask(Ask::Hand { share, on: !with(|t| t.hand()) }),
        _ => return false,
    }
    true
}

/// Un elenco di pulsanti.
fn buttons(id: &str, all: Vec<(String, Box<dyn FnOnce()>)>) {
    let list: HtmlElement = get(id);
    list.set_text_content(None);
    for (label, f) in all {
        let (Ok(li), Ok(b)) = (document().create_element("li"), document().create_element("button")) else { return };
        b.set_text_content(Some(&label));
        b.unchecked_ref::<HtmlElement>().set_onclick(Some(Closure::once_into_js(f).unchecked_ref()));
        let _ = li.append_child(&b);
        let _ = list.append_child(&li);
    }
}

pub fn calls() {
    recording();
    // La chiamata è finita: il microfono non può restare aperto.
    if with(|t| t.call.is_some_and(|c| !t.calls.iter().any(|x| x.id == c))) {
        set_mic(false);
        set_cam(false);
        with(|t| t.call.take()).into_iter().for_each(pair::apart);
        voice::silence();
    }
    let me = with(|t| t.me);
    let now = with(|t| t.calls.iter().find(|c| Some(c.id) == t.call).cloned());
    show("callbar", now.is_some());
    show("meet", now.is_some());
    if now.is_none() {
        board::toggle(false);
    }
    let hear = with(|t| t.hear);
    let (icon, name) = if hear { (Icon::Sound, "Audio acceso") } else { (Icon::Deaf, "Audio spento") };
    crate::look::named("chear", icon, name);
    pressed("chear", hear);
    let twin = now.iter().flat_map(|c| &c.people).find(|p| p.person == me && !p.is_me(me)).filter(|_| !hear);
    show("twin", twin.is_some());
    if let Some(p) = twin {
        let other = if p.seat.device.is_empty() { "un altro dispositivo" } else { &p.seat.device };
        text("twin", &format!("Sei dentro anche da {other}: qui l'audio è spento per non fischiare."));
    }
    // Chi è in chiamata deve sapere quando mostra all'altro il suo indirizzo.
    let direct = now.as_ref().filter(|c| c.direct && c.people.len() == 2);
    show("cnear", direct.is_some());
    if let Some(c) = direct {
        text(
            "cnear",
            &match pair::near(c.id) {
                Some(ms) => format!("Collegati direttamente: {ms:.0} ms. Vi mostrate l'indirizzo di rete."),
                None => "Per ora si passa dal server.".into(),
            },
        );
    }
    let (rule, on) = now.as_ref().map_or((false, false), |c| (c.rule, c.direct));
    show("cdirect", rule);
    crate::look::named("cdirect", Icon::Direct, "Diretta in due");
    pressed("cdirect", on);
    camera::draw(now.as_ref(), me);
    crate::together::draw(now.as_ref());
    cam_label();
    let (all, call, guest) = with(|t| (t.calls.clone(), t.call, t.guest.is_some()));
    rooms::update(&all, call, me, guest);
    if let Some(c) = &now {
        text("ctopic", &c.title);
        let mut others: Vec<_> = c.people.iter().filter(|p| !p.is_me(me)).collect();
        others.sort_by_key(|p| (!p.hand, !p.mic));
        let tags = with(|t| t.people.clone());
        let faces = others.iter().map(|p| {
            let tag = tags.iter().find(|x| x.id == p.person).map_or(p.name.as_str(), |x| &x.tag);
            let e = el("span", "seat", "");
            let _ = e.set_attribute("data-id", &p.seat().to_string());
            let _ = e.append_child(&crate::look::face(tag, &p.name, None));
            let hand = if p.hand { "✋ " } else { "" };
            let mute = if p.mic { "" } else { " (muto)" };
            let cheer = crate::together::cheer(p.seat()).map(|e| format!("{e} ")).unwrap_or_default();
            let _ = e.append_child(&el("span", "", &format!("{cheer}{hand}{}{mute}", p.label())));
            e
        });
        let mut faces: Vec<_> = faces.collect();
        if faces.is_empty() {
            faces.push(el("span", "hint", "Per ora ci sei solo tu."));
        }
        let mine = c.people.iter().find(|p| p.is_me(me)).and_then(|p| crate::together::cheer(p.seat()));
        faces.extend(mine.map(|e| el("span", "seat", &format!("Tu {e}"))));
        // Come nell'app: un ospite lo fa uscire chi si occupa della room.
        if c.meeting.as_deref().is_some_and(chat::hosts) {
            for p in others.iter().filter(|p| !tags.iter().any(|x| x.id == p.person)) {
                let person = p.person;
                faces.push(button("small", &format!("Fai uscire {}", p.name), move || ask(Ask::Oust { person })));
            }
        }
        fill(&get("cpeople"), faces);
        let up = with(|t| t.hand());
        pressed("hand", up);
        crate::look::named("hand", Icon::Hand, if up { "Abbassa la mano" } else { "Alza la mano" });
    }
    show("crec", crate::tape::offered() && !guest);
    show("cshow", now.is_some() && (!guest || with(|t| t.away)) && !with(|t| t.mine) && caster::blocked().is_none());
    crate::tape::check();
    let all = with(|t| t.calls.clone());
    let mut list: Vec<(String, Box<dyn FnOnce()>)> = Vec::new();
    for c in all.iter().filter(|c| now.as_ref().is_none_or(|n| n.id != c.id)) {
        let id = c.id;
        let label = match c.ring && c.by.id != me {
            _ if c.people.iter().any(|p| p.person == me) => format!("Entra anche da qui: {}", c.title),
            true => format!("{} ti sta chiamando: rispondi", c.by.name),
            false => format!("Entra: {} ({})", c.title, c.people.len()),
        };
        let go = move || {
            enter(id);
            calls();
        };
        list.push((label, Box::new(go)));
    }
    buttons("calls", list);
}

/// Un bordo attorno a chi parla, e la prossima riunione. Gira finché la pagina è aperta.
fn pulse() {
    if with(|t| t.call.is_some()) {
        let seats = document().query_selector_all("#cpeople .seat, #faces .tile");
        for e in seats.iter().flat_map(|s| (0..s.length()).filter_map(|i| s.item(i))) {
            let e: web_sys::Element = e.unchecked_into();
            let id = e.get_attribute("data-id").and_then(|i| i.parse().ok()).unwrap_or(0);
            let _ = e.class_list().toggle_with_force("talks", voice::talking(id));
        }
    }
    let secs = (js_sys::Date::now() / 1000.0) as u64;
    let next = with(|t| {
        let inside = t.calls.iter().find(|c| Some(c.id) == t.call).and_then(|c| c.meeting.clone());
        let fresh = |m: &&Meeting| Some(&m.id) != inside.as_ref() && !t.later.contains(&(m.id.clone(), m.start));
        t.meetings.iter().filter(fresh).find_map(|m| Some((m.soon(secs)?, m.id.clone(), m.start)))
    });
    show("soon", next.is_some());
    if let Some((what, ..)) = &next {
        text("soonwhat", what);
    }
    with(|t| t.next = next.map(|(_, id, start)| (id, start)));
    later(300, pulse);
}

/// Entra nella riunione se è già cominciata, altrimenti la comincia.
pub fn begin(meeting: &str) {
    match with(|t| t.calls.iter().find(|c| c.meeting.as_deref() == Some(meeting)).map(|c| c.id)) {
        Some(id) => {
            enter(id);
            calls();
        }
        None => ask(Ask::Call { title: String::new(), only: vec![], meeting: Some(meeting.into()) }),
    }
}

/// Gli ospiti che aspettano di entrare nelle room di cui mi occupo.
fn knocks(list: Vec<Knock>) {
    show("knocks", !list.is_empty());
    let rows = list.into_iter().map(|k| {
        let row = el("p", "row", "");
        let room = chat::name(&k.group);
        let _ = row.append_child(&el("strong", "", &format!("{} (ospite) vuole entrare in {room}", k.name)));
        for (class, label, yes) in [("primary", "Fai entrare", true), ("", "Rifiuta", false)] {
            let knock = k.id;
            let _ = row.append_child(&button(class, label, move || ask(Ask::Admit { knock, yes })));
        }
        row
    });
    fill(&get("knocks"), rows);
}

fn plans() {
    let (all, me) = with(|t| (t.meetings.clone(), t.people.iter().find(|p| p.id == t.me).map(|p| p.tag.clone())));
    crate::plan::draw(&all, &me.unwrap_or_else(|| chat::office().1.tag));
}

async fn endpoints() -> Result<(Login, JsValue), String> {
    let l = with(|t| t.login.clone()).ok_or("server senza team")?;
    let d = fetch(&format!("{}/.well-known/openid-configuration", l.issuer.trim_end_matches('/')), None).await?;
    Ok((l, d))
}

pub fn origin() -> String {
    format!("{}/", window().location().origin().unwrap_or_default())
}

async fn sign_in() -> Result<(), String> {
    let (l, d) = endpoints().await?;
    let crypto = window().crypto().map_err(|e| explain(&e))?;
    let (check, verifier) = (crypto.random_uuid(), crypto.random_uuid() + &crypto.random_uuid());
    let hash = crypto.subtle().digest_with_str_and_u8_array("SHA-256", verifier.as_bytes());
    let hash = JsFuture::from(hash.map_err(|e| explain(&e))?).await.map_err(|e| explain(&e))?;
    let proof = BASE64_URL_SAFE_NO_PAD.encode(js_sys::Uint8Array::new(&hash).to_vec());
    let _ = store().set_item("state", &check);
    let _ = store().set_item("verifier", &verifier);
    let q = form(&[
        ("response_type", "code"),
        ("client_id", &l.web_client_id),
        ("redirect_uri", &origin()),
        ("scope", &l.scopes),
        ("state", &check),
        ("code_challenge", &proof),
        ("code_challenge_method", "S256"),
        // Scollegato da un altro dispositivo: non basta che il browser ricordi l'accesso.
        ("prompt", if saved("fresh").is_some() { "login" } else { "" }),
    ]);
    let q = q.trim_end_matches("&prompt=");
    let to = field(&d, "authorization_endpoint").ok_or("configurazione incompleta")?;
    window().location().set_href(&format!("{to}?{q}")).map_err(|e| explain(&e))
}

async fn finish(code: Option<String>, state: Option<String>) -> Result<(), String> {
    let (expected, verifier) = (saved("state"), saved("verifier"));
    let _ = store().remove_item("state");
    let _ = store().remove_item("verifier");
    if state.is_none() || state != expected {
        return Err("riprova".into());
    }
    let code = code.ok_or("annullato")?;
    tokens(&[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &origin()),
        ("code_verifier", &verifier.unwrap_or_default()),
    ])
    .await
    .map(|_| ())
}

async fn tokens(what: &[(&str, &str)]) -> Result<(String, String), String> {
    let (l, d) = endpoints().await?;
    let to = field(&d, "token_endpoint").ok_or("configurazione incompleta")?;
    let mut all = what.to_vec();
    all.push(("client_id", &l.web_client_id));
    let r = fetch(&to, Some(form(&all))).await?;
    if let Some(t) = field(&r, "refresh_token") {
        let _ = vault().set_item("refresh", &t);
    }
    Ok((field(&r, "id_token").ok_or("risposta incompleta")?, field(&r, "access_token").ok_or("risposta incompleta")?))
}

async fn connect() {
    let Some(refresh) = held("refresh") else { return };
    state("Collegamento…");
    let t = tokens(&[("grant_type", "refresh_token"), ("refresh_token", &refresh)]).await;
    let (id_token, access_token) = match t {
        Ok(t) => t,
        // Un'altra scheda lo ha rinnovato nello stesso momento.
        Err(_) if held("refresh").is_some_and(|r| r != refresh) => return later(500, || spawn_local(connect())),
        Err(e) if e.contains("400") || e.contains("401") => {
            let _ = vault().remove_item("refresh");
            set_mic(false);
            show("inside", false);
            show_login(true);
            return state("L'accesso è scaduto: rifallo per tornare nel team.");
        }
        Err(_) => {
            state("Non collegato, riprovo…");
            return later(5000, || spawn_local(connect()));
        }
    };
    let hello = Ask::Hello {
        version: TEAM_VERSION,
        level: LEVEL,
        id_token,
        access_token,
        device: device(),
        kind: Kind::Window,
        name: browser(),
        web: true,
    };
    let s = Socket::raw("/team", json(&hello), event);
    with(|t| (t.socket, t.listen) = (Some(s), true));
}

fn show_login(on: bool) {
    show("signin", on);
    show("staying", on);
}

/// La versione dell'app che offre il server; vuota se non c'è.
pub fn app() -> String {
    with(|t| t.app.clone())
}

/// C'è il collegamento col server.
pub fn linked() -> bool {
    with(|t| t.socket.as_ref().is_some_and(|s| s.ws.ready_state() == WebSocket::OPEN))
}

pub fn ask(a: Ask) {
    with(|t| {
        if let Some(s) = &t.socket {
            let _ = s.ws.send_with_str(&json(&a));
        }
    });
}

/// Voce e webcam degli altri, dal server o dirette.
pub fn media(b: &[u8]) {
    if let Ok((v, opus)) = unpack_voice(b) {
        let on = |t: &mut Team| t.listen && t.now == Some(v.share) || t.hear && t.call == Some(v.share);
        if pair::first(&v, false) && with(on) {
            voice::play(v.by, v.seq.into(), opus);
        }
    } else if let Ok((v, jpeg)) = unpack_camera(b) {
        if pair::first(&v, true) && with(|t| t.call == Some(v.share)) {
            camera::receive(v.by, jpeg);
        }
    }
}

/// In chiamata sono collegato direttamente a questa persona.
pub fn near(tag: &str) -> bool {
    let Some((share, seat)) = pair::other() else { return false };
    with(|t| {
        let call = t.calls.iter().find(|c| c.id == share);
        let who = call.and_then(|c| c.people.iter().find(|p| p.seat() == seat)).map(|p| p.person);
        t.people.iter().any(|p| Some(p.id) == who && p.tag == tag)
    })
}

fn event(r: Raw) {
    let m = match r {
        Raw::Closed => {
            // Il messaggio può arrivare mentre qualcun altro usa lo stato.
            return later(0, || {
                with(|t| (t.socket, t.people, t.shares) = (None, Vec::new(), Vec::new()));
                if with(|t| t.guest.is_some()) {
                    let over = with(|t| {
                        t.tries += 1;
                        t.away && t.tries > 2
                    });
                    if over {
                        hang_up();
                        return home("La chiamata è finita.");
                    }
                    later(if with(|t| t.away) { 1000 } else { 4000 }, visit);
                    return;
                }
                if held("refresh").is_some() {
                    state("Connessione persa, riprovo…");
                    later(2000 + (js_sys::Math::random() * 3000.0) as i32, || spawn_local(connect()));
                }
            });
        }
        Raw::Binary(b) => {
            return media(&b);
        }
        Raw::Text(t) => match parse::<Tell>(&t) {
            Ok(m) => m,
            Err(_) => return,
        },
    };
    match m {
        Tell::Welcome { me, team, level, app } => {
            text("tname", if team.is_empty() { "Team" } else { &team });
            state(&match level > LEVEL {
                true => "È uscita una versione nuova: ricarica la pagina.".into(),
                false => format!("Collegato come {}", me.name),
            });
            let _ = store().remove_item("fresh");
            show_login(false);
            show("inside", true);
            with(|t| (t.me, t.app, t.tries) = (me.id, app, 0));
            if with(|t| t.guest.is_some()) {
                show("team", true);
                show("guest", false);
                show("staff", false);
                if with(|t| t.away) {
                    text("notice", "Tieni aperta anche la scheda di prima: se la chiudi, dopo un paio di minuti esci dalla chiamata.");
                    show("notice", true);
                }
            } else {
                chat::signed_in(&me, level);
                show("staff", true);
                show("tshare", true);
                show("orlink", true);
                if let Some(code) = saved("room") {
                    ask(Ask::Room { code });
                }
                let _ = store().remove_item("room");
            }
            // Dopo una caduta si rientra dove si era.
            let (now, call) = with(|t| (t.now, t.call));
            now.into_iter().chain(call).for_each(|share| ask(Ask::Join { share }));
            if let (true, Some(share)) = (with(|t| t.mic), call.or(now)) {
                ask(Ask::Mic { share, on: true });
            }
            if let (true, Some(share)) = (camera::on(), call) {
                ask(Ask::Camera { share, on: true });
            }
            crate::tape::again();
        }
        Tell::Error { message, again, cut } => {
            if cut {
                let _ = vault().remove_item("device");
                let _ = store().set_item("fresh", "1");
                show("inside", false);
                show_login(true);
            }
            if !again {
                // Un ospite può avere un accesso suo, che non c'entra.
                if with(|t| t.guest.is_none()) {
                    let _ = vault().remove_item("refresh");
                }
                set_mic(false);
            }
            state(&message);
            // Era dentro e non può tornare: la chiamata per lui è finita.
            if !again && with(|t| t.guest.is_some() && t.call.is_some()) {
                return later(0, move || {
                    hang_up();
                    home(&message);
                });
            }
            if with(|t| t.guest.is_some()) {
                text("gstate", &if again { format!("{message}. Resta qui: si entra appena si può.") } else { message });
                if !again {
                    with(|t| t.guest = None);
                    show("genter", true);
                }
            }
        }
        Tell::People { people } => {
            let me = with(|t| t.me);
            chat::people(&people);
            let mut all: Vec<_> = people.iter().filter(|p| p.id != me).map(chat::person).collect();
            if all.is_empty() {
                all.push(el("li", "hint", "Per ora ci sei solo tu."));
            }
            fill(&get("people"), all);
            with(|t| t.people = people);
        }
        Tell::Shares { shares } => {
            with(|t| {
                t.seen.retain(|r| shares.iter().any(|s| s.room == *r));
                t.shares = shares;
            });
            update();
        }
        Tell::Called { share } => {
            enter(share);
            // L'elenco può essere già arrivato, o arrivare subito dopo.
            if with(|t| t.calls.iter().any(|c| c.id == share)) {
                calls();
            }
        }
        Tell::Meet { share, token, stun, lead, with: other, web: true } if with(|t| t.call == Some(share)) => {
            pair::meet(share, token, &stun, lead, other, with(|t| t.guest.is_none()));
        }
        Tell::Peer { share, token, news } => pair::hear(share, &token, &news),
        Tell::Apart { share } => {
            pair::apart(share);
            calls();
        }
        Tell::Board { share, op } => board::event(share, op),
        Tell::Cheered { share, by, emoji } if calling() == Some(share) => crate::together::cheered(by, emoji),
        Tell::Caption { share, who, text } if calling() == Some(share) => {
            let name = with(|t| {
                let c = t.calls.iter().find(|c| c.id == share)?;
                c.people.iter().find(|p| p.seat() == who).map(|p| p.name.clone())
            });
            crate::together::said(&name.unwrap_or("Qualcuno".into()), &text);
        }
        Tell::Busy { busy } => crate::plan::busy(&busy),
        Tell::Desk { desk, message, ok } => people::event(desk, &message, ok),
        Tell::Calls { calls: all } => {
            with(|t| t.calls = all);
            calls();
        }
        Tell::Meetings { meetings } => {
            with(|t| t.meetings = meetings);
            plans();
            calls();
        }
        Tell::Knocks { list } => knocks(list),
        Tell::Waiting { room } => {
            text("gstate", &format!("Aspetta qui: qualcuno di {room} deve farti entrare."));
            show("genter", false);
        }
        Tell::Room { group } => {
            crate::look::go(video::look::Tab::Chat);
            chat::open(&group);
        }
        Tell::Planned { message, ok } => crate::plan::planned(&message, ok),
        Tell::Cards { cards } => {
            chat::event(Tell::Cards { cards });
            let me = with(|t| t.me);
            let people = with(|t| t.people.clone());
            if people.len() > 1 {
                fill(&get("people"), people.iter().filter(|p| p.id != me).map(chat::person));
            }
        }
        m @ (Tell::Ready { .. }
        | Tell::Contacts { .. }
        | Tell::Said { .. }
        | Tell::Sent { .. }
        | Tell::Office { .. }
        | Tell::Typing { .. }
        | Tell::Past { .. }
        | Tell::Later { .. }
        | Tell::Notice { .. }
        | Tell::Found { .. }
        | Tell::Unsent { .. }) => chat::event(m),
        Tell::Granted { share, room, pin, key } => {
            with(|t| (t.asked, t.mine) = (Some(share), true));
            calls();
            caster::start(room, pin, key, read(), false);
        }
        Tell::Link { share, pin } if with(|t| t.now == Some(share) && t.mine) => {
            with(|t| t.open = pin.is_some());
            pressed("open", pin.is_some());
            show("copy", pin.is_some());
            let room = with(|t| t.shares.iter().find(|s| s.id == share).map(|s| s.room.clone()));
            match pin.zip(room) {
                Some((pin, room)) => set_link(&room, &pin),
                None => drop(window().location().set_hash("")),
            }
        }
        Tell::Refused { message } => state(&format!("Impossibile trasmettere: {message}")),
        Tell::Drawn { share, shape, .. } if with(|t| t.mine && t.now == Some(share)) => {
            caster::draw(|all| all.push(shape));
        }
        Tell::VoiceAsked { by, .. } => {
            text("question2", &format!("{} ti invita a parlare. Aprire il microfono?", by.name));
            show("ask", true);
        }
        Tell::Pointed { by, at, .. } => {
            with(|t| t.pointers.insert(by, (at, now())));
            pointers();
            later(3100, pointers);
        }
        // Un browser non può comandare il computer: la richiesta cade.
        _ => {}
    }
}

/// Dove sono adesso: la chiamata e lo schermo.
pub fn places() -> Vec<u32> {
    with(|t| t.call.into_iter().chain(t.now).collect())
}

/// La chiamata in cui sono.
pub fn calling() -> Option<u32> {
    with(|t| t.call)
}

/// Lo schermo del team che sto guardando.
pub fn watching() -> Option<u32> {
    with(|t| t.now.filter(|_| !t.mine))
}

/// Il colore dei miei disegni, lo stesso che ho nell'app.
pub fn ink() -> [u8; 4] {
    video::team::ink(me())
}

/// Dov'è il mouse sull'immagine, da 0 a 1.
pub fn place(e: &MouseEvent) -> [f32; 2] {
    let r = get::<HtmlCanvasElement>("screen").get_bounding_client_rect();
    let v = |p: f64, from: f64, size: f64| ((p - from) / size.max(1.0)).clamp(0.0, 1.0) as f32;
    [v(e.client_x(), r.left(), r.width()), v(e.client_y(), r.top(), r.height())]
}

fn driving() -> bool {
    with(|t| t.now.and_then(|n| t.shares.iter().find(|s| s.id == n)).is_some_and(|s| s.control.contains(&t.me)))
}

/// Allinea la pagina a chi trasmette adesso, e apre gli schermi nuovi se si vuole così.
pub fn update() {
    recording();
    let (auto, closed) = (crate::setup::auto(), chat::closed());
    let (open, own) = with(|t| {
        let mut open = None;
        for s in &t.shares {
            let mine = s.by.id == t.me;
            let quiet = s.group.as_ref().is_some_and(|g| closed.contains(g));
            if t.seen.insert(s.room.clone()) && !mine && auto && !quiet && t.now.is_none() && !t.mine {
                open.get_or_insert(s.id);
            }
        }
        // Appena la mia trasmissione è in onda ci entro anch'io, per la voce.
        let own = t.asked.filter(|a| t.now.is_none() && t.shares.iter().any(|s| s.id == *a));
        (open, own)
    });
    // Lo schermo su cui si parlava non c'è più: il microfono non può restare aperto.
    if with(|t| t.mic && t.call.is_none() && t.now.is_some_and(|n| !t.shares.iter().any(|s| s.id == n))) {
        set_mic(false);
    }
    if let Some(id) = own {
        with(|t| (t.now, t.asked) = (Some(id), None));
        ask(Ask::Join { share: id });
        tools(true);
        crate::tape::check();
    }
    if let Some(id) = open {
        watch(id);
    }
    let all = with(|t| t.shares.iter().filter(|s| s.by.id != t.me).cloned().collect::<Vec<_>>());
    let watchable = all.into_iter().map(|s| {
        let f: Box<dyn FnOnce()> = Box::new(move || watch(s.id));
        (format!("Guarda {}: {}", s.by.name, s.title), f)
    });
    buttons("live", watchable.collect());
    let on = driving();
    text("control", if on { "Restituisci il controllo" } else { "Chiedi il controllo" });
    let _ = get::<HtmlElement>("stage").class_list().toggle_with_force("driving", on);
}

fn watch(id: u32) {
    let Some(s) = with(|t| t.shares.iter().find(|s| s.id == id).cloned()) else { return update() };
    with(|t| t.now = Some(id));
    ask(Ask::Join { share: id });
    viewer::start(&s.room, &s.pin, false);
    tools(true);
    crate::tape::check();
}

fn tools(on: bool) {
    let mine = with(|t| t.mine);
    show("mic", on && voice::supported() && with(|t| t.call.is_none()));
    show("listen", on && voice::supported());
    show("control", on && !mine);
    show("rec", on && crate::tape::offered());
    show("open", on && mine && !with(|t| t.away));
    crate::draw::tools(on || caster::on(), caster::on());
    if !on {
        with(|t| t.open = false);
        pressed("open", false);
    }
}

/// Si è tornati alla pagina iniziale: fuori dalla trasmissione, microfono chiuso.
pub fn left() {
    let Some(share) = with(|t| {
        (t.mine, t.asked) = (false, None);
        t.now.take()
    }) else {
        return tools(false);
    };
    if with(|t| t.call.is_none()) {
        set_mic(false);
        voice::silence();
    }
    ask(Ask::Leave { share });
    calls();
    with(|t| t.pointers.clear());
    pointers();
    show("ask", false);
    tools(false);
    crate::tape::check();
    update();
}

fn set_mic(on: bool) {
    let Some(share) = with(|t| t.call.or(t.now)).or(with(|t| t.mic.then_some(0))) else { return };
    let label = |on: bool| {
        with(|t| t.mic = on);
        for id in ["mic", "cmic"] {
            let icon = if on { Icon::Mic } else { Icon::Muted };
            crate::look::named(id, icon, if on { "Microfono aperto" } else { "Microfono chiuso" });
            pressed(id, on);
        }
    };
    if !on {
        voice::mute();
        if with(|t| t.mic) {
            ask(Ask::Mic { share, on: false });
        }
        return label(false);
    }
    let send = move |opus: Vec<u8>| {
        with(|t| {
            t.seq = t.seq.wrapping_add(1);
            let b = pack_voice(Voice { seq: t.seq, share, by: 0 }, &opus);
            if let (true, Some(s)) = (t.mic && !pair::send(share, false, &b), &t.socket) {
                let _ = s.ws.send_with_u8_array(&b);
            }
        })
    };
    voice::speak(send, move |r| match r {
        // Intanto si è usciti: niente microfono.
        Ok(()) if with(|t| t.call.or(t.now)) != Some(share) => voice::mute(),
        Ok(()) => {
            ask(Ask::Mic { share, on: true });
            label(true);
        }
        Err(e) => {
            let e = format!("Il microfono non si apre: {e}");
            text("message", &e);
            state(&e);
        }
    });
}

fn cam_label() {
    let on = camera::on();
    crate::look::named("ccam", Icon::Camera, if on { "Spegni webcam" } else { "Webcam" });
    pressed("ccam", on);
}

fn set_cam(on: bool) {
    let was = camera::on();
    camera::stop();
    let share = with(|t| t.call);
    if let (true, Some(share)) = (was, share) {
        ask(Ask::Camera { share, on: false });
    }
    let Some(share) = share.filter(|_| on) else { return cam_label() };
    let send = move |jpeg: Vec<u8>| {
        with(|t| {
            t.seq = t.seq.wrapping_add(1);
            let b = pack_camera(Voice { seq: t.seq, share, by: 0 }, &jpeg);
            if pair::send(share, true, &b) {
                return;
            }
            // Se la linea non ce la fa si salta: meglio meno immagini che in ritardo.
            if let Some(s) = t.socket.as_ref().filter(|s| s.ws.buffered_amount() < 150_000) {
                let _ = s.ws.send_with_u8_array(&b);
            }
        })
    };
    camera::start(send, move |r| {
        match r {
            // Intanto si è usciti: niente webcam.
            Ok(()) if with(|t| t.call) != Some(share) => camera::stop(),
            Ok(()) => ask(Ask::Camera { share, on: true }),
            Err(e) => {
                let e = format!("La webcam non si accende: {e}");
                text("message", &e);
                text("notice", &e);
                show("notice", true);
                later(6000, || show("notice", false));
            }
        }
        calls();
    });
}

/// Etichette col nome, sopra l'immagine.
fn pointers() {
    let area = get::<HtmlCanvasElement>("screen").get_bounding_client_rect();
    let list: HtmlElement = get("pointers");
    list.set_text_content(None);
    with(|t| {
        t.pointers.retain(|_, (_, since)| now() - *since < 3000.0);
        for (by, (at, _)) in &t.pointers {
            let Ok(e) = document().create_element("span") else { return };
            let name = t.people.iter().find(|p| p.id == *by).map_or("Qualcuno", |p| &p.name);
            e.set_text_content(Some(name));
            let (x, y) = (area.left() + at[0] as f64 * area.width(), area.top() + at[1] as f64 * area.height());
            let _ = e.set_attribute("style", &format!("left:{x:.0}px;top:{y:.0}px"));
            let _ = list.append_child(&e);
        }
    });
}

pub fn listen<E: JsCast + 'static>(target: &web_sys::EventTarget, name: &str, f: impl FnMut(E) + 'static) {
    let mut f = f;
    let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| f(e.unchecked_into()));
    let o = AddEventListenerOptions::new();
    o.set_passive(false);
    let _ =
        target.add_event_listener_with_callback_and_add_event_listener_options(name, c.as_ref().unchecked_ref(), &o);
    c.forget();
}

/// Puntatore per gli altri, oppure mouse e tastiera se il controllo è concesso.
fn input() {
    let screen: HtmlCanvasElement = get("screen");
    let send = |input: Input| {
        if let Some(share) = with(|t| t.now) {
            ask(Ask::Input { share, input });
        }
    };
    listen(&screen, "pointermove", move |e: MouseEvent| {
        if crate::draw::on() && !driving() {
            return;
        }
        let Some(share) = with(|t| t.now.filter(|_| now() - t.last > 33.0)) else { return };
        with(|t| t.last = now());
        let at = place(&e);
        ask(if driving() { Ask::Input { share, input: Input::Move { at } } } else { Ask::Point { share, at } });
    });
    for (name, down) in [("pointerdown", true), ("pointerup", false)] {
        listen(&screen, name, move |e: MouseEvent| {
            if !driving() {
                return;
            }
            e.prevent_default();
            let button = match e.button() {
                1 => Button::Middle,
                2 => Button::Right,
                _ => Button::Left,
            };
            send(Input::Button { at: place(&e), button, down });
        });
    }
    listen(&screen, "contextmenu", |e: MouseEvent| {
        if driving() {
            e.prevent_default();
        }
    });
    listen(&screen, "wheel", move |e: WheelEvent| {
        if !driving() {
            return;
        }
        e.prevent_default();
        let (x, y) = with(|t| {
            t.scroll = (t.scroll.0 + e.delta_x(), t.scroll.1 + e.delta_y());
            let lines = ((t.scroll.0 / 40.0).trunc(), (t.scroll.1 / 40.0).trunc());
            t.scroll = (t.scroll.0 - lines.0 * 40.0, t.scroll.1 - lines.1 * 40.0);
            lines
        });
        if (x, y) != (0.0, 0.0) {
            send(Input::Scroll { x: x as i32, y: y as i32 });
        }
    });
    listen(&window(), "keydown", move |e: KeyboardEvent| {
        // Con un pulsante o un campo selezionato la tastiera resta a questa pagina.
        let busy = document().active_element().is_some_and(|a| a.tag_name() != "BODY");
        if !driving() || busy {
            return;
        }
        let key = e.key();
        if matches!(key.as_str(), "Control" | "Shift" | "Alt" | "Meta" | "Dead") {
            return;
        }
        e.prevent_default();
        let ctrl = e.ctrl_key() || e.meta_key();
        send(if key.chars().count() == 1 && !ctrl {
            Input::Text { text: key }
        } else {
            Input::Key { key, ctrl, alt: e.alt_key(), shift: e.shift_key(), meta: false }
        });
    });
}
