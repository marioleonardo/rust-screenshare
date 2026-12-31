//! Lo sfondo sfocato della webcam. L'immagine non esce dal computer: i conti li fa la pagina.

use crate::dom::window;
use crate::dom::*;
use std::cell::RefCell;
use std::rc::Rc;
use video::segment::{Segmenter, HEIGHT, WIDTH};
use wasm_bindgen::{Clamped, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::*;

thread_local! {
    static NET: RefCell<Option<Rc<Segmenter>>> = const { RefCell::new(None) };
}

pub struct Blur {
    net: Rc<Segmenter>,
    eye: CanvasRenderingContext2d,
    mask: CanvasRenderingContext2d,
    body: CanvasRenderingContext2d,
    /// Ognuna metà di quella prima: scendendo e risalendo l'immagine si sfoca, in ogni browser.
    small: Vec<CanvasRenderingContext2d>,
    /// L'ultima, per non far tremare i bordi.
    last: RefCell<Vec<f32>>,
}

fn pen(w: u32, h: u32, read: bool) -> Result<CanvasRenderingContext2d, JsValue> {
    let c: HtmlCanvasElement = el("canvas", "", "").unchecked_into();
    c.set_width(w);
    c.set_height(h);
    let o = js_sys::Object::new();
    js_sys::Reflect::set(&o, &"willReadFrequently".into(), &read.into())?;
    Ok(c.get_context_with_context_options("2d", &o)?.ok_or("disegno non disponibile")?.unchecked_into())
}

async fn net() -> Result<Rc<Segmenter>, JsValue> {
    if let Some(n) = NET.with_borrow(|n| n.clone()) {
        return Ok(n);
    }
    let r: Response = JsFuture::from(window().fetch_with_str("persona.bin")).await?.unchecked_into();
    let b = js_sys::Uint8Array::new(&JsFuture::from(r.array_buffer()?).await?).to_vec();
    let n = Rc::new(Segmenter::new(&b).ok_or("file incompleto")?);
    NET.set(Some(n.clone()));
    Ok(n)
}

impl Blur {
    pub async fn new() -> Result<Blur, JsValue> {
        let (w, h) = (WIDTH as u32, HEIGHT as u32);
        Ok(Blur {
            net: net().await?,
            eye: pen(w, h, true)?,
            mask: pen(w, h, false)?,
            body: pen(2, 2, false)?,
            small: (0..5).map(|n| pen(320 >> n, 180 >> n, false)).collect::<Result<_, _>>()?,
            last: RefCell::new(vec![0.0; WIDTH * HEIGHT]),
        })
    }

    pub fn draw(&self, video: &HtmlVideoElement, to: &CanvasRenderingContext2d) -> Result<(), JsValue> {
        let c = to.canvas().ok_or("disegno non disponibile")?;
        let (w, h) = (c.width(), c.height());
        self.eye.draw_image_with_html_video_element_and_dw_and_dh(video, 0.0, 0.0, WIDTH as f64, HEIGHT as f64)?;
        let seen = self.eye.get_image_data(0, 0, WIDTH as i32, HEIGHT as i32)?.data().0;
        let now = self.net.run(&seen);
        let mut dots = vec![0; WIDTH * HEIGHT * 4];
        for ((old, new), dot) in self.last.borrow_mut().iter_mut().zip(now).zip(dots.as_chunks_mut::<4>().0) {
            *old += (new - *old) * 0.7;
            dot[3] = ((*old - 0.3) / 0.4 * 255.0) as u8;
        }
        let dots = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&dots), WIDTH as u32, HEIGHT as u32)?;
        self.mask.put_image_data(&dots, 0, 0)?;

        let paint = |from: &CanvasRenderingContext2d, to: &CanvasRenderingContext2d| {
            let (from, size) = (from.canvas().unwrap(), to.canvas().unwrap());
            let (w, h) = (size.width() as f64, size.height() as f64);
            to.draw_image_with_html_canvas_element_and_dw_and_dh(&from, 0.0, 0.0, w, h)
        };
        let all = &self.small;
        all[0].draw_image_with_html_video_element_and_dw_and_dh(video, 0.0, 0.0, 320.0, 180.0)?;
        for n in 1..all.len() {
            paint(&all[n - 1], &all[n])?;
        }
        for n in (1..all.len()).rev() {
            paint(&all[n], &all[n - 1])?;
        }
        paint(&all[0], to)?;

        // Cambiare misura svuota: se è uguale si cancella e basta.
        let b = self.body.canvas().unwrap();
        b.set_width(w);
        b.set_height(h);
        self.body.draw_image_with_html_video_element_and_dw_and_dh(video, 0.0, 0.0, w as f64, h as f64)?;
        self.body.set_global_composite_operation("destination-in")?;
        paint(&self.mask, &self.body)?;
        paint(&self.body, to)
    }
}
