//! Le webcam di una chiamata: la mia parte solo se la si accende, quelle degli altri si vedono da sole.

use crate::blur::Blur;
use crate::dom::window;
use crate::dom::*;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use video::chat::Call;
use video::team::{camera_fits, camera_size, MAX_CAMERA};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

pub struct Mine {
    stream: MediaStream,
    video: HtmlVideoElement,
    canvas: HtmlCanvasElement,
    blur: Option<Blur>,
    /// Quando si è disegnata l'ultima volta.
    at: Cell<f64>,
}

impl Drop for Mine {
    fn drop(&mut self) {
        // Spegne anche la spia.
        for t in self.stream.get_tracks() {
            t.unchecked_into::<MediaStreamTrack>().stop();
        }
        self.video.set_src_object(None);
    }
}

impl Mine {
    /// Disegna l'immagine di adesso, con lo sfondo sfocato se si vuole.
    fn render(&self, w: u32, h: u32) -> Result<(), JsValue> {
        self.at.set(now());
        if (self.canvas.width(), self.canvas.height()) != (w, h) {
            self.canvas.set_width(w);
            self.canvas.set_height(h);
        }
        let pen: CanvasRenderingContext2d = self.canvas.get_context("2d")?.ok_or("niente disegno")?.unchecked_into();
        match &self.blur {
            Some(b) => b.draw(&self.video, &pen),
            None => pen.draw_image_with_html_video_element_and_dw_and_dh(&self.video, 0.0, 0.0, w as f64, h as f64),
        }
    }

    /// Come mi vedo io: uguale a come mi vedono gli altri.
    fn face(&self) -> Element {
        match self.blur {
            Some(_) => self.canvas.clone().into(),
            None => self.video.clone().into(),
        }
    }

    /// Nell'angolo in basso a destra, come fa l'app.
    pub fn corner(&self, c: &CanvasRenderingContext2d, w: f64, h: f64) -> Result<(), JsValue> {
        let (vw, vh) = (self.video.video_width() as f64, self.video.video_height() as f64);
        let high = (h / 5.0).max(90.0).min(h / 2.0);
        let wide = (high * vw / vh.max(1.0)).min(w / 2.0);
        if wide < 16.0 || high < 16.0 {
            return Ok(());
        }
        let (x, y) = (w - wide - h / 40.0, h - high - h / 40.0);
        c.save();
        c.begin_path();
        c.round_rect_with_f64(x, y, wide, high, high / 10.0)?;
        c.clip();
        // Trovare la persona costa: non più di venti volte al secondo.
        if self.blur.is_some() && now() - self.at.get() > 50.0 {
            self.render(wide as u32, high as u32)?;
        }
        let done = match &self.blur {
            Some(_) => c.draw_image_with_html_canvas_element_and_dw_and_dh(&self.canvas, x, y, wide, high),
            None => c.draw_image_with_html_video_element_and_dw_and_dh(&self.video, x, y, wide, high),
        };
        c.restore();
        done
    }
}

#[derive(Default)]
struct Cameras {
    mine: Option<Mine>,
    /// Cambia a ogni accensione o spegnimento: un permesso arrivato tardi non accende nulla.
    turn: u32,
    people: usize,
    /// Chi si sta già disegnando: se il browser è lento si salta, invece di accumulare.
    busy: HashSet<u32>,
}

thread_local! {
    static CAM: RefCell<Cameras> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Cameras) -> T) -> T {
    CAM.with_borrow_mut(f)
}

pub fn on() -> bool {
    with(|c| c.mine.is_some())
}

pub fn stop() {
    with(|c| (c.mine, c.turn) = (None, c.turn + 1));
}

/// Accende la webcam. Va chiamata solo su un gesto della persona.
pub fn start(send: impl Fn(Vec<u8>) + 'static, done: impl FnOnce(Result<(), String>) + 'static) {
    stop();
    let turn = with(|c| c.turn);
    spawn_local(async move {
        let r = open().await;
        if with(|c| c.turn) != turn {
            return;
        }
        match r {
            Ok(m) => {
                with(|c| c.mine = Some(m));
                done(Ok(()));
                shoot(turn, 0.65, std::rc::Rc::new(send));
            }
            Err(e) => done(Err(e)),
        }
    });
}

pub async fn open() -> Result<Mine, String> {
    if !window().is_secure_context() {
        return Err("serve una pagina HTTPS".into());
    }
    let js = |e: JsValue| explain(&e);
    let want = js_sys::Object::new();
    for (k, v) in [("width", 640), ("height", 360)] {
        let ideal = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&ideal, &"ideal".into(), &v.into());
        let _ = js_sys::Reflect::set(&want, &k.into(), &ideal);
    }
    let gear = crate::setup::gear();
    crate::setup::choose(&want, &gear.cam);
    let ask = MediaStreamConstraints::new();
    ask.set_video(&want);
    let media = window().navigator().media_devices().map_err(js)?;
    let stream = media.get_user_media_with_constraints(&ask).map_err(js)?;
    let stream: MediaStream = JsFuture::from(stream).await.map_err(js)?.unchecked_into();
    let video: HtmlVideoElement = el("video", "", "").unchecked_into();
    video.set_muted(true);
    let _ = video.set_attribute("playsinline", "");
    video.set_src_object(Some(&stream));
    let canvas: HtmlCanvasElement = el("canvas", "mine", "").unchecked_into();
    let mut m = Mine { stream, video, canvas, blur: None, at: Cell::new(0.0) };
    if gear.blur {
        // Se non parte, meglio niente webcam che mostrare la stanza.
        let e = |e: JsValue| format!("lo sfondo sfocato non parte ({})", explain(&e));
        m.blur = Some(Blur::new().await.map_err(e)?);
    }
    JsFuture::from(m.video.play().map_err(js)?).await.map_err(js)?;
    Ok(m)
}

/// Una foto dopo l'altra, più piccole quando si è in tanti.
fn shoot(turn: u32, quality: f64, send: std::rc::Rc<dyn Fn(Vec<u8>)>) {
    let Some((video, canvas, people)) =
        with(|c| c.mine.as_ref().filter(|_| c.turn == turn).map(|m| (m.video.clone(), m.canvas.clone(), c.people)))
    else {
        return;
    };
    let began = now();
    let (high, fps) = camera_size(people);
    let (w, h) = (video.video_width(), video.video_height());
    let again = move |quality: f64, send: std::rc::Rc<dyn Fn(Vec<u8>)>| {
        let wait = 1000.0 / fps as f64 - (now() - began);
        later(wait.max(1.0) as i32, move || shoot(turn, quality, send));
    };
    if w == 0 || h == 0 {
        return again(quality, send);
    }
    let high = high.min(h);
    if with(|c| c.mine.as_ref().is_none_or(|m| m.render((w * high / h).max(2), high).is_err())) {
        return again(quality, send);
    }
    let got = Closure::once_into_js(move |b: Option<Blob>| {
        spawn_local(async move {
            let mut next = quality;
            if let Some(b) = b {
                if let Ok(jpeg) = crate::chat::bytes(&b).await {
                    match jpeg.len() <= MAX_CAMERA {
                        true => send(jpeg),
                        false => next = (quality - 0.1).max(0.2),
                    }
                }
            }
            again(next, send);
        });
    });
    let _ = canvas.to_blob_with_type_and_encoder_options(got.unchecked_ref(), "image/jpeg", &quality.into());
}

/// Un'immagine di un collega.
pub fn receive(by: u32, jpeg: &[u8]) {
    if !camera_fits(jpeg) || !with(|c| c.busy.insert(by)) {
        return;
    }
    let data = js_sys::Uint8Array::from(jpeg);
    let bag = BlobPropertyBag::new();
    bag.set_type("image/jpeg");
    let blob = Blob::new_with_u8_array_sequence_and_options(&js_sys::Array::of1(&data), &bag);
    spawn_local(async move {
        let _ = paint(by, blob).await;
        with(|c| c.busy.remove(&by));
    });
}

async fn paint(by: u32, blob: Result<Blob, JsValue>) -> Result<(), JsValue> {
    let picture = JsFuture::from(window().create_image_bitmap_with_blob(&blob?)?).await?;
    let picture: ImageBitmap = picture.unchecked_into();
    if let Some(c) = document().query_selector(&format!("#faces [data-id='{by}'] canvas"))? {
        let c: HtmlCanvasElement = c.unchecked_into();
        if (c.width(), c.height()) != (picture.width(), picture.height()) {
            c.set_width(picture.width());
            c.set_height(picture.height());
        }
        let pen: CanvasRenderingContext2d = c.get_context("2d")?.unwrap().unchecked_into();
        pen.draw_image_with_image_bitmap(&picture, 0.0, 0.0)?;
        c.set_class_name("");
    }
    picture.close();
    Ok(())
}

/// Un riquadro per ogni webcam accesa, prima gli altri. Quelli già aperti restano dove sono.
pub fn draw(call: Option<&Call>, me: u32) {
    let faces: HtmlElement = get("faces");
    let mut all: Vec<_> = call.iter().flat_map(|c| &c.people).filter(|p| p.cam).collect();
    all.sort_by_key(|p| p.is_me(me));
    with(|c| c.people = call.map_or(0, |c| c.people.len()));
    show("faces", !all.is_empty());
    let _ = faces.set_attribute("data-n", &all.len().min(9).to_string());
    let keys: Vec<String> = all.iter().map(|p| p.seat().to_string()).collect();
    let old = faces.children();
    for i in (0..old.length()).rev() {
        let e = old.item(i).unwrap();
        if !keys.contains(&e.get_attribute("data-id").unwrap_or_default()) {
            e.remove();
        }
    }
    for (p, k) in all.iter().zip(keys) {
        let known = faces.query_selector(&format!("[data-id='{k}']")).ok().flatten();
        let tile = known.unwrap_or_else(|| {
            let t = el("div", "tile", "");
            let _ = t.set_attribute("data-id", &k);
            let _ = t.append_child(&el("span", "", ""));
            t
        });
        let mine = p.is_me(me);
        let name = if mine { "Tu".into() } else { p.label() };
        let label = if mine { "La tua webcam è accesa".into() } else { format!("Webcam di {name}") };
        let _ = tile.set_attribute("role", "img");
        let _ = tile.set_attribute("aria-label", &label);
        tile.query_selector("span").ok().flatten().unwrap().set_text_content(Some(&name));
        let old = tile.query_selector(".cheer").ok().flatten();
        let cheer = crate::together::cheer(p.seat());
        if old.as_ref().and_then(|o| o.text_content()) != cheer {
            old.into_iter().for_each(|o| o.remove());
            cheer.iter().for_each(|e| drop(tile.append_child(&el("b", "cheer", e))));
        }
        let video = with(|c| c.mine.as_ref().filter(|_| mine).map(|m| m.face()));
        let has = tile.query_selector("video, canvas").ok().flatten();
        let stale = video.as_ref().is_some_and(|v| has.as_ref().is_none_or(|h| !v.is_same_node(Some(h))));
        if has.is_none() || stale {
            if let Some(h) = has {
                h.remove();
            }
            let e: Element = match &video {
                Some(v) => v.clone(),
                None => el("canvas", "wait", ""),
            };
            let _ = tile.prepend_with_node_1(&e);
        }
        if tile.parent_node().is_none() {
            let _ = faces.append_child(&tile);
        }
    }
    // Un video staccato e riattaccato si ferma.
    if let Some(v) = with(|c| c.mine.as_ref().map(|m| m.video.clone())).filter(|v| v.paused()) {
        let _ = v.play();
    }
}
