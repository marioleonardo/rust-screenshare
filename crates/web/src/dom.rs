//! Scorciatoie per il DOM e per il WebSocket.

use std::cell::RefCell;
use video::proto::{Msg, Role};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{BinaryType, Document, HtmlElement, HtmlInputElement, HtmlSelectElement, WebSocket, Window};

pub fn window() -> Window {
    web_sys::window().unwrap()
}

pub fn document() -> Document {
    window().document().unwrap()
}

pub fn get<T: JsCast>(id: &str) -> T {
    document().get_element_by_id(id).unwrap_or_else(|| panic!("manca #{id}")).unchecked_into()
}

pub fn show(id: &str, visible: bool) {
    get::<HtmlElement>(id).set_hidden(!visible);
}

pub fn text(id: &str, s: &str) {
    let e: HtmlElement = get(id);
    if e.text_content().as_deref() != Some(s) {
        e.set_text_content(Some(s));
    }
}

pub fn value(id: &str) -> String {
    get::<HtmlInputElement>(id).value().trim().to_string()
}

pub fn set_value(id: &str, v: &str) {
    get::<HtmlInputElement>(id).set_value(v);
}

pub fn selected(id: &str) -> usize {
    get::<HtmlSelectElement>(id).selected_index().max(0) as usize
}

pub fn select(id: &str, i: usize) {
    get::<HtmlSelectElement>(id).set_selected_index(i as i32);
}

pub fn options(id: &str, labels: impl Iterator<Item = &'static str>) {
    for l in labels {
        let o = document().create_element("option").unwrap();
        o.set_text_content(Some(l));
        get::<HtmlElement>(id).append_child(&o).unwrap();
    }
}

pub fn el(tag: &str, class: &str, text: &str) -> web_sys::Element {
    let e = document().create_element(tag).unwrap();
    if !class.is_empty() {
        e.set_class_name(class);
    }
    if !text.is_empty() {
        e.set_text_content(Some(text));
    }
    if tag == "button" {
        // Dentro un modulo, altrimenti, lo manderebbe.
        let _ = e.set_attribute("type", "button");
    }
    e
}

/// Per elementi che si rifanno spesso: la funzione sparisce con loro.
pub fn click(e: &web_sys::Element, f: impl FnMut() + 'static) {
    let c = Closure::<dyn FnMut()>::new(f).into_js_value();
    e.unchecked_ref::<HtmlElement>().set_onclick(Some(c.unchecked_ref()));
}

pub fn button(class: &str, text: &str, f: impl FnMut() + 'static) -> web_sys::Element {
    let b = el("button", class, text);
    click(&b, f);
    b
}

pub fn fill(to: &HtmlElement, all: impl IntoIterator<Item = web_sys::Element>) {
    to.set_text_content(None);
    for e in all {
        let _ = to.append_child(&e);
    }
}

pub fn checked(id: &str) -> bool {
    get::<HtmlInputElement>(id).checked()
}

/// Quello che resta nel browser anche dopo averlo chiuso.
pub fn kept<T: serde::de::DeserializeOwned>(k: &str) -> Option<T> {
    let s = window().local_storage().ok()??.get_item(k).ok()??;
    video::team::parse(&s).ok()
}

pub fn keep<T: serde::Serialize>(k: &str, v: &T) {
    if let Ok(Some(s)) = window().local_storage() {
        let _ = s.set_item(k, &video::team::json(v));
    }
}

/// Collega un evento per tutta la vita della pagina.
pub fn on(id: &str, event: &str, mut f: impl FnMut() + 'static) {
    let c = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        if e.type_() == "submit" {
            e.prevent_default();
        }
        f()
    });
    get::<HtmlElement>(id).add_event_listener_with_callback(event, c.as_ref().unchecked_ref()).unwrap();
    c.forget();
}

pub fn later(ms: i32, f: impl FnOnce() + 'static) {
    let c = Closure::once_into_js(f);
    let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(c.unchecked_ref(), ms);
}

pub fn now() -> f64 {
    window().performance().unwrap().now()
}

/// Torna alla pagina iniziale con un avviso.
pub fn home(message: &str) {
    show("stage", false);
    show("home", true);
    crate::draw::land();
    crate::draw::tools(false, false);
    show("notice", !message.is_empty());
    text("notice", message);
    crate::team::left();
}

pub fn stage(caster: bool) {
    show("pause", caster);
    show("blank", caster);
    show("face", caster);
    show("home", false);
    show("notice", false);
    show("stage", true);
}

pub fn pressed(id: &str, on: bool) {
    let _ = get::<HtmlElement>(id).set_attribute("aria-pressed", if on { "true" } else { "false" });
}

pub fn explain(e: &JsValue) -> String {
    js_sys::Reflect::get(e, &"message".into()).ok().and_then(|m| m.as_string()).unwrap_or_else(|| format!("{e:?}"))
}

/// WebSocket con gli eventi già collegati; chiude tutto quando viene lasciato.
pub struct Socket {
    pub ws: WebSocket,
    _keep: [Closure<dyn FnMut(JsValue)>; 3],
}

pub enum Event {
    Binary(Vec<u8>),
    Msg(Msg),
    Closed,
}

pub enum Raw {
    Binary(Vec<u8>),
    Text(String),
    Closed,
}

thread_local! {
    /// In una chiamata di un'altra azienda si passa da qui.
    static THROUGH: RefCell<String> = RefCell::default();
}

pub fn through(path: String) {
    THROUGH.set(path);
}

impl Socket {
    pub fn open(hello: Msg, mut f: impl FnMut(Event) + Clone + 'static) -> Socket {
        let query = if matches!(hello, Msg::Hello { role: Role::Publisher, .. }) { "?role=publisher" } else { "" };
        Self::raw(&format!("/ws{query}"), hello.json(), move |r| match r {
            Raw::Binary(b) => f(Event::Binary(b)),
            Raw::Closed => f(Event::Closed),
            Raw::Text(t) => {
                if let Ok(m) = Msg::parse(&t) {
                    f(Event::Msg(m));
                }
            }
        })
    }

    /// Collegamento a un percorso di questo server; `hello` parte appena si apre.
    pub fn raw(path: &str, hello: String, mut f: impl FnMut(Raw) + Clone + 'static) -> Socket {
        let l = window().location();
        let scheme = if l.protocol().unwrap() == "https:" { "wss" } else { "ws" };
        let ws =
            WebSocket::new(&format!("{scheme}://{}{}{path}", l.host().unwrap(), THROUGH.with_borrow(String::clone)))
                .unwrap();
        ws.set_binary_type(BinaryType::Arraybuffer);
        let w = ws.clone();
        let open = Closure::<dyn FnMut(JsValue)>::new(move |_| {
            let _ = w.send_with_str(&hello);
        });
        let mut g = f.clone();
        let message = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
            let data = e.unchecked_into::<web_sys::MessageEvent>().data();
            if let Some(s) = data.as_string() {
                g(Raw::Text(s));
            } else {
                g(Raw::Binary(js_sys::Uint8Array::new(&data).to_vec()));
            }
        });
        let close = Closure::<dyn FnMut(JsValue)>::new(move |_| f(Raw::Closed));
        ws.set_onopen(Some(open.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(close.as_ref().unchecked_ref()));
        Socket { ws, _keep: [open, message, close] }
    }

    pub fn send(&self, m: &Msg) {
        let _ = self.ws.send_with_str(&m.json());
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.ws.set_onopen(None);
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        let _ = self.ws.close();
    }
}

/// Contatori per la barra in basso, aggiornati una volta al secondo.
#[derive(Default)]
pub struct Meter {
    since: f64,
    frames: u32,
    bytes: usize,
}

impl Meter {
    pub fn add(&mut self, bytes: usize) {
        self.frames += 1;
        self.bytes += bytes;
    }

    pub fn sound(&mut self, bytes: usize) {
        self.bytes += bytes;
    }

    pub fn tick(&mut self) -> Option<String> {
        let t = now();
        let secs = (t - self.since) / 1000.0;
        if secs < 1.0 {
            return None;
        }
        let s = format!("{:.0} fps · {:.2} Mbps", self.frames as f64 / secs, self.bytes as f64 * 8.0 / secs / 1e6);
        *self = Meter { since: t, ..Meter::default() };
        Some(s)
    }
}

/// Funzione passata al browser; va tenuta in vita finché serve.
pub type Callback<T> = Closure<dyn FnMut(T)>;
