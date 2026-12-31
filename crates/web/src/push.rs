//! Avvisi a pagina chiusa e pagina installabile.

use crate::dom::*;
use crate::look::look;
use crate::team::ask;
use base64::prelude::*;
use serde::Deserialize;
use std::cell::RefCell;
use video::team::{Ask, Push};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{MessageEvent, Notification, NotificationPermission, PushSubscription, PushSubscriptionOptionsInit};
use web_sys::{ServiceWorkerContainer, ServiceWorkerRegistration};

#[derive(Default)]
struct State {
    /// La chiave del server; vuota se non li manda.
    key: String,
    /// Questo browser è iscritto: ci pensa il server, la pagina non suona da sola.
    on: bool,
    trouble: Option<String>,
    /// Il browser è pronto a installare la pagina.
    install: Option<JsValue>,
    /// La conversazione su cui si è cliccato, da aprire appena collegati.
    open: Option<String>,
    front: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with_borrow_mut(f)
}

#[derive(Deserialize)]
struct Subscription {
    endpoint: String,
    keys: Keys,
}

#[derive(Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

/// Senza HTTPS il browser non lo offre.
fn worker() -> Option<ServiceWorkerContainer> {
    let n = js_sys::Reflect::get(&window().navigator(), &"serviceWorker".into()).ok()?;
    (!n.is_undefined()).then(|| n.unchecked_into())
}

fn has(what: &str) -> bool {
    js_sys::Reflect::has(&window(), &what.into()).unwrap_or(false)
}

/// Aperta come un programma, non come una scheda.
pub fn installed() -> bool {
    window().match_media("(display-mode: standalone)").ok().flatten().is_some_and(|m| m.matches())
}

pub fn wanted() -> bool {
    has("Notification")
        && Notification::permission() == NotificationPermission::Granted
        && kept::<u8>("avvisi") == Some(1)
}

pub fn offered() -> bool {
    has("Notification")
}

pub fn on() -> bool {
    with(|s| s.on)
}

/// Cosa dire sotto alla scelta.
pub fn story() -> String {
    if has("Notification") && Notification::permission() == NotificationPermission::Denied {
        return "Questo browser le blocca: si permettono dalle impostazioni del sito, accanto all'indirizzo.".into();
    }
    if !wanted() {
        return "Per i messaggi, le chiamate e i promemoria.".into();
    }
    with(|s| match (&s.trouble, s.on) {
        (Some(t), _) => format!("Arrivano solo a pagina aperta: {t}."),
        (_, true) => "Arrivano anche a pagina chiusa. Se sei davanti a un altro dispositivo, qui non suona.".into(),
        _ => "Arrivano a pagina aperta.".into(),
    })
}

pub fn can_install() -> bool {
    with(|s| s.install.is_some())
}

pub fn install() {
    let Some(e) = with(|s| s.install.take()) else { return };
    if let Ok(f) = js_sys::Reflect::get(&e, &"prompt".into()) {
        let _ = f.unchecked_into::<js_sys::Function>().call0(&e);
    }
}

fn listen(to: &web_sys::EventTarget, what: &str, f: impl FnMut(JsValue) + 'static) {
    let c = Closure::<dyn FnMut(JsValue)>::new(f);
    let _ = to.add_event_listener_with_callback(what, c.as_ref().unchecked_ref());
    c.forget();
}

/// Apre la conversazione di una notifica, subito o appena collegati.
fn go(chat: String) {
    with(|s| s.open = Some(chat));
    if crate::team::linked() && !crate::chat::office().1.tag.is_empty() {
        open();
    }
}

fn open() {
    if let Some(c) = with(|s| s.open.take()) {
        crate::chat::open(&c);
    }
}

pub fn setup() {
    if let Some(w) = worker() {
        // Basta questo per poterla installare.
        let _ = w.register("sw.js");
        listen(&w, "message", |e| {
            let data = e.unchecked_into::<MessageEvent>().data();
            if let Some(c) = js_sys::Reflect::get(&data, &"chat".into()).ok().and_then(|c| c.as_string()) {
                go(c);
            }
        });
    }
    listen(&window(), "beforeinstallprompt", |e| {
        e.unchecked_ref::<web_sys::Event>().prevent_default();
        with(|s| s.install = Some(e));
    });
    listen(&window(), "focus", |_| front());
    listen(&window(), "blur", |_| front());
    listen(&document(), "visibilitychange", |_| front());
    let hash = window().location().hash().unwrap_or_default();
    if let Some(c) = hash.strip_prefix("#chat=") {
        let c = js_sys::decode_uri_component(c).ok().and_then(|c| c.as_string()).unwrap_or_default();
        with(|s| s.open = Some(c));
        let h = window().history().expect("cronologia");
        let _ = h.replace_state_with_url(&JsValue::NULL, "", Some("/"));
    }
}

/// Dice al server se la pagina è sotto gli occhi.
fn front() {
    let now = !document().hidden() && document().has_focus().unwrap_or(false);
    if with(|s| !s.key.is_empty() && std::mem::replace(&mut s.front, now) != now) {
        ask(Ask::Front { on: now });
    }
}

/// Il collegamento è pronto.
pub fn ready(key: String) {
    with(|s| (s.key, s.front) = (key, false));
    front();
    open();
    renew();
}

/// Iscrive questo browser, o lo toglie. Anche dopo aver cambiato cosa mostrare.
pub fn renew() {
    if with(|s| s.key.is_empty()) {
        return;
    }
    spawn_local(async {
        if !wanted() {
            if with(|s| std::mem::take(&mut s.on)) {
                ask(Ask::Push { push: None });
            }
            return;
        }
        let r = subscribe().await;
        with(|s| (s.on, s.trouble) = (r.is_ok(), r.as_ref().err().cloned()));
        if let Ok(p) = r {
            ask(Ask::Push { push: Some(p) });
        }
        crate::setup::draw();
    });
}

/// Uscendo dal team questo browser non deve più ricevere nulla.
pub fn leave() {
    if with(|s| std::mem::take(&mut s.on)) {
        ask(Ask::Push { push: None });
    }
}

async fn subscribe() -> Result<Push, String> {
    let js = |e: JsValue| explain(&e);
    let w = worker().ok_or("serve un indirizzo https")?;
    if !has("PushManager") {
        return Err("questo browser non lo permette. Su iPhone prima va aggiunta alla schermata Home".into());
    }
    let reg: ServiceWorkerRegistration = JsFuture::from(w.ready().map_err(js)?).await.map_err(js)?.unchecked_into();
    let manager = reg.push_manager().map_err(js)?;
    let key = BASE64_URL_SAFE_NO_PAD.decode(with(|s| s.key.clone())).map_err(|e| e.to_string())?;
    let old = JsFuture::from(manager.get_subscription().map_err(js)?).await.map_err(js)?;
    let mut now = old.dyn_into::<PushSubscription>().ok();
    if let Some(s) = &now {
        // Il server ha cambiato chiave: l'iscrizione di prima non serve più.
        let same = s.options().application_server_key().ok().flatten();
        if same.map(|k| js_sys::Uint8Array::new(&k).to_vec()).as_deref() != Some(&key) {
            let _ = JsFuture::from(s.unsubscribe().map_err(js)?).await;
            now = None;
        }
    }
    let s = match now {
        Some(s) => s,
        None => {
            let o = PushSubscriptionOptionsInit::new();
            o.set_user_visible_only(true);
            o.set_application_server_key(&js_sys::Uint8Array::from(&key[..]));
            let p = manager.subscribe_with_options(&o).map_err(js)?;
            let r = JsFuture::from(p).await;
            r.map_err(|_| "il servizio del browser non risponde")?.unchecked_into()
        }
    };
    let text = js_sys::JSON::stringify(&s).map_err(js)?;
    let s: Subscription = video::team::parse(&String::from(text)).map_err(|e| e.to_string())?;
    let plain = |t: String| t.trim_end_matches('=').to_string();
    let site = window().location().origin().unwrap_or_default();
    Ok(Push { url: s.endpoint, key: plain(s.keys.p256dh), auth: plain(s.keys.auth), site, show: look().show })
}
