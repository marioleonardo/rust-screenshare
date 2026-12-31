//! Frecce e cerchi sopra lo schermo, e la finestrella che resta in primo piano.

use crate::dom::*;
use crate::{caster, team, viewer};
use std::cell::RefCell;
use video::proto::{Shape, ShapeKind};
use video::team::Ask;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{HtmlCanvasElement, HtmlElement, HtmlVideoElement, MouseEvent};

const TOOLS: [(&str, ShapeKind); 2] = [("arrow", ShapeKind::Arrow), ("circle", ShapeKind::Circle)];

#[derive(Default)]
struct Pen {
    tool: Option<ShapeKind>,
    drag: Option<Shape>,
    /// Il video che il browser tiene sopra le altre finestre.
    small: Option<HtmlVideoElement>,
}

thread_local! {
    static PEN: RefCell<Pen> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Pen) -> T) -> T {
    PEN.with_borrow_mut(f)
}

fn pick(tool: Option<ShapeKind>) {
    with(|p| (p.tool, p.drag) = (tool, None));
    TOOLS.iter().for_each(|(id, k)| pressed(id, tool == Some(*k)));
    let _ = get::<HtmlElement>("stage").class_list().toggle_with_force("drawing", tool.is_some());
}

/// Si sta disegnando: il puntatore non va mandato.
pub fn on() -> bool {
    with(|p| p.tool.is_some())
}

/// Quali pulsanti servono. Chi guarda da un link non può disegnare; chi trasmette può anche cancellare.
pub fn tools(draw: bool, mine: bool) {
    show("arrow", draw);
    show("circle", draw);
    show("undo", mine);
    show("wipe", mine);
    if !draw {
        pick(None);
    }
}

pub fn setup() {
    for (id, k) in TOOLS {
        crate::dom::on(id, "click", move || pick((!with(|p| p.tool == Some(k))).then_some(k)));
    }
    crate::dom::on("undo", "click", || caster::draw(|s| _ = s.pop()));
    crate::dom::on("wipe", "click", || caster::draw(Vec::clear));
    show("small", document_can("pictureInPictureEnabled"));
    crate::dom::on("small", "click", float);
    let screen: HtmlCanvasElement = get("screen");
    team::listen(&screen, "pointerdown", |e: MouseEvent| {
        if e.button() != 0 {
            return;
        }
        let (at, color) = (team::place(&e), team::ink());
        with(|p| p.drag = p.tool.map(|kind| Shape { kind, from: at, to: at, color, text: String::new() }));
    });
    team::listen(&screen, "pointermove", |e: MouseEvent| {
        let at = team::place(&e);
        let now = with(|p| {
            p.drag.as_mut()?.to = at;
            p.drag.clone()
        });
        if now.is_some() {
            viewer::redraw(now.as_ref());
        }
    });
    // Si può lasciare anche fuori dall'immagine.
    team::listen(&window(), "pointerup", |e: MouseEvent| {
        let Some(mut s) = with(|p| p.drag.take()) else { return };
        s.to = team::place(&e);
        viewer::redraw(None);
        if s.to == s.from {
            return;
        }
        if caster::on() {
            caster::draw(|all| all.push(s));
        } else if let Some(share) = team::watching() {
            team::ask(Ask::Draw { share, shape: s });
        }
    });
}

fn document_can(k: &str) -> bool {
    js_sys::Reflect::get(&document(), &k.into()).is_ok_and(|v| v.is_truthy())
}

fn call(on: &JsValue, method: &str) -> Result<js_sys::Promise, JsValue> {
    let f: js_sys::Function = js_sys::Reflect::get(on, &method.into())?.dyn_into()?;
    Ok(f.call0(on)?.unchecked_into())
}

fn float() {
    if document_can("pictureInPictureElement") {
        return land();
    }
    spawn_local(async {
        if let Err(e) = rise().await {
            land();
            text("message", &format!("La finestrella non si apre: {}", explain(&e)));
            later(4000, || text("message", ""));
        }
    });
}

async fn rise() -> Result<(), JsValue> {
    let screen: HtmlCanvasElement = get("screen");
    let video: HtmlVideoElement = el("video", "", "").unchecked_into();
    video.set_muted(true);
    video.set_src_object(Some(&screen.capture_stream()?));
    with(|p| p.small = Some(video.clone()));
    // Uno schermo fermo non manda immagini: la prima gliela si dà.
    let again = Closure::<dyn FnMut()>::new(viewer::again);
    let clock = window().set_interval_with_callback_and_timeout_and_arguments_0(again.as_ref().unchecked_ref(), 50)?;
    let played = JsFuture::from(video.play()?).await;
    window().clear_interval_with_handle(clock);
    played?;
    JsFuture::from(call(&video, "requestPictureInPicture")?).await?;
    // Chiusa la finestrella non serve più copiare l'immagine.
    let gone = Closure::once_into_js(|| with(|p| p.small = None));
    video.add_event_listener_with_callback("leavepictureinpicture", gone.unchecked_ref())
}

/// Chiude la finestrella.
pub fn land() {
    if document_can("pictureInPictureElement") {
        if let Ok(p) = call(&document(), "exitPictureInPicture") {
            spawn_local(async move { _ = JsFuture::from(p).await });
        }
    }
    let _ = PEN.try_with(|p| p.try_borrow_mut().map(|mut p| p.small = None));
}
