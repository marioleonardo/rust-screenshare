//! Immagini e disegni sopra le immagini.

use super::kit::u;
use super::*;
use std::cell::Cell;
use std::rc::Rc;
use video::proto::{Shape, ShapeKind};

pub type Area = Bounds<Pixels>;

/// Un'immagine che cambia: uno schermo, una webcam. Si ricarica solo se è nuova.
#[derive(Default)]
pub struct Picture {
    image: Option<Arc<RenderImage>>,
    size: (f32, f32),
    pub version: u64,
    /// Come allo specchio.
    pub mirror: bool,
    /// Dove si vede, dall'ultimo disegno.
    pub area: Rc<Cell<Area>>,
}

impl Picture {
    pub fn update(&mut self, frame: &Frame, version: u64, w: &mut Window, cx: &mut Gpui) {
        if version == self.version || frame.rgba.is_empty() {
            return;
        }
        self.version = version;
        self.size = (frame.width as f32, frame.height as f32);
        // La scheda video vuole il blu per primo.
        let mut data = vec![0u8; frame.rgba.len()];
        for (to, from) in data.as_chunks_mut::<4>().0.iter_mut().zip(frame.rgba.as_chunks::<4>().0) {
            *to = [from[2], from[1], from[0], from[3]];
        }
        let Some(mut image) = image::RgbaImage::from_raw(frame.width, frame.height, data) else { return };
        if self.mirror {
            image::imageops::flip_horizontal_in_place(&mut image);
        }
        let new = Arc::new(RenderImage::new(vec![image::Frame::new(image)]));
        self.clear(w, cx);
        self.image = Some(new);
    }

    /// Libera la memoria della scheda video.
    pub fn clear(&mut self, w: &mut Window, cx: &mut Gpui) {
        if let Some(old) = self.image.take() {
            cx.drop_image(old, Some(w));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.image.is_none()
    }

    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    /// Intera e centrata nello spazio che c'è, con sopra quello che si vuole.
    pub fn whole(&self, over: impl FnOnce(Area, &mut Window, &mut Gpui) + 'static) -> impl IntoElement {
        let (image, (iw, ih), area) = (self.image.clone(), self.size, self.area.clone());
        let place = move |b: Area, _: &mut Window, _: &mut Gpui| {
            if iw < 1.0 || ih < 1.0 {
                return b;
            }
            let zoom = (b.size.width.as_f32() / iw).min(b.size.height.as_f32() / ih);
            let r = Bounds::centered_at(b.center(), size(px(iw * zoom), px(ih * zoom)));
            area.set(r);
            r
        };
        let draw = move |_: Area, r: Area, w: &mut Window, cx: &mut Gpui| {
            let Some(image) = image else { return };
            let _ = w.paint_image(r, r, Corners::default(), image, 0, false);
            w.with_content_mask(Some(ContentMask { bounds: r }), |w| over(r, w, cx));
        };
        canvas(place, draw).size_full()
    }

    /// Riempie tutto lo spazio, tagliando i bordi.
    pub fn filled(&self) -> impl IntoElement {
        let (image, (iw, ih)) = (self.image.clone(), self.size);
        let draw = move |b: Area, _: (), w: &mut Window, _: &mut Gpui| {
            let Some(image) = image else { return };
            let zoom = (b.size.width.as_f32() / iw).max(b.size.height.as_f32() / ih);
            let r = Bounds::centered_at(b.center(), size(px(iw * zoom), px(ih * zoom)));
            let _ = w.paint_image(b, r, Corners::all(px(10.0)), image, 0, false);
        };
        canvas(|_, _, _| (), draw).size_full()
    }
}

pub fn at(r: Area, p: [f32; 2]) -> Point<Pixels> {
    r.origin + point(r.size.width * p[0], r.size.height * p[1])
}

/// Un punto della finestra, da 0 a 1 dentro l'immagine.
pub fn relative(r: Area, p: Point<Pixels>) -> [f32; 2] {
    let v = p - r.origin;
    [(v.x / r.size.width).clamp(0.0, 1.0), (v.y / r.size.height).clamp(0.0, 1.0)]
}

pub fn stroke(w: &mut Window, points: &[Point<Pixels>], wide: f32, c: Hsla) {
    let mut b = PathBuilder::stroke(px(wide));
    let Some(first) = points.first() else { return };
    b.move_to(*first);
    points[1..].iter().for_each(|p| b.line_to(*p));
    if let Ok(p) = b.build() {
        w.paint_path(p, c);
    }
}

pub fn disc(w: &mut Window, center: Point<Pixels>, radius: f32, c: Hsla) {
    let r = Bounds::centered_at(center, size(px(radius * 2.0), px(radius * 2.0)));
    w.paint_quad(gpui_kit::fill(r, c).corner_radii(px(radius)));
}

fn ring(w: &mut Window, center: Point<Pixels>, radius: f32, wide: f32, c: Hsla) {
    let radius = radius + wide / 2.0;
    let r = Bounds::centered_at(center, size(px(radius * 2.0), px(radius * 2.0)));
    let q = gpui_kit::fill(r, transparent_black()).corner_radii(px(radius));
    w.paint_quad(q.border_widths(px(wide)).border_color(c));
}

/// Una riga di testo, con dietro un fondo se serve. `middle`: `at` è il centro.
pub struct Words<'a> {
    pub text: &'a str,
    pub size: f32,
    pub color: Hsla,
    pub back: Option<Hsla>,
    pub middle: bool,
}

pub fn words(w: &mut Window, cx: &mut Gpui, at: Point<Pixels>, t: Words<'_>) {
    let text: SharedString = t.text.replace('\n', " ").into();
    let run = TextRun {
        len: text.len(),
        font: w.text_style().font(),
        color: t.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = w.text_system().shape_line(text, px(t.size), &[run], None);
    let all = size(line.width(), px(t.size * 1.3));
    let at = if t.middle { at - point(all.width / 2.0, all.height / 2.0) } else { at };
    if let Some(c) = t.back {
        let r = Bounds::new(at, all).dilate(px(4.0));
        w.paint_quad(gpui_kit::fill(r, c).corner_radii(px(5.0)));
    }
    let _ = line.paint(at, all.height, TextAlign::Left, None, w, cx);
}

/// Stesse proporzioni della versione web, così tutti vedono lo stesso disegno.
/// Il contorno scuro li tiene leggibili su qualunque sfondo.
pub fn shapes(w: &mut Window, cx: &mut Gpui, r: Area, all: &[Shape]) {
    let h = r.size.height.as_f32();
    let thick = (h / 300.0).max(2.0);
    let halo = black().opacity(0.65);
    for s in all {
        let (from, to) = (at(r, s.from), at(r, s.to));
        let color: Hsla = rgba(u32::from_be_bytes(s.color)).into();
        if s.kind == ShapeKind::Text {
            let t = Words { text: &s.text, size: (h / 40.0).max(14.0), color, back: Some(halo), middle: true };
            words(w, cx, from, t);
            continue;
        }
        for (wide, c) in [(thick + 3.0, halo), (thick, color)] {
            let v = to - from;
            let long = v.x.as_f32().hypot(v.y.as_f32());
            if s.kind == ShapeKind::Circle {
                ring(w, from, long, wide, c);
                continue;
            }
            stroke(w, &[from, to], wide, c);
            if s.kind == ShapeKind::Arrow {
                let angle = v.y.as_f32().atan2(v.x.as_f32());
                let tip = (h / 45.0).max(10.0);
                let side = |turn: f32| to + point(px((angle + turn).cos() * tip), px((angle + turn).sin() * tip));
                stroke(w, &[side(2.6), to, side(-2.6)], wide, c);
            }
        }
    }
}

/// Un messaggio al centro, sopra l'immagine.
pub fn note(t: impl Into<SharedString>) -> impl IntoElement {
    let card = kit::say(t).px_4().py_2().rounded_lg().bg(black().opacity(0.75)).text_color(white()).text_size(u(17.0));
    div().absolute().inset_0().flex().items_center().justify_center().child(card)
}
