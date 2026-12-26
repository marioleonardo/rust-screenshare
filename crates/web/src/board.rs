//! La lavagna di una chiamata, la stessa dell'app.

use crate::dom::window;
use crate::dom::*;
use crate::team::ask;
use std::cell::RefCell;
use video::board::*;
use video::team::Ask;
use wasm_bindgen::JsCast;
use web_sys::*;

/// Punti del foglio per ogni punto dello schermo.
const SCALE: f64 = 10.0;

#[derive(Default)]
struct Sheet {
    share: u32,
    board: Board,
    open: bool,
    color: u8,
    text: bool,
    drawing: Option<Stroke>,
    /// Appena fatto: resta finché non torna dal server.
    last: Option<Stroke>,
    /// Dove si sta scrivendo.
    typing: Option<[u16; 2]>,
}

thread_local! {
    static SHEET: RefCell<Sheet> = RefCell::default();
}

fn with<T>(f: impl FnOnce(&mut Sheet) -> T) -> T {
    SHEET.with_borrow_mut(f)
}

fn send(op: Op) {
    ask(Ask::Board { share: with(|s| s.share), op });
}

pub fn setup() {
    let colors = COLORS.iter().enumerate().map(|(i, (name, [r, g, b]))| {
        let b2 = button("color", "", move || {
            with(|s| s.color = i as u8);
            tools();
        });
        let _ = b2.unchecked_ref::<HtmlElement>().style().set_property("background", &format!("rgb({r},{g},{b})"));
        let _ = b2.set_attribute("aria-label", name);
        let _ = b2.set_attribute("title", name);
        b2
    });
    fill(&get("colors"), colors);
    on("cboard", "click", || toggle(!with(|s| s.open)));
    on("bclose", "click", || toggle(false));
    on("btext", "click", || {
        with(|s| (s.text, s.typing) = (!s.text, None));
        show("bwrite", false);
        tools();
    });
    on("bundo", "click", || send(Op::Undo { n: 0 }));
    on("bclear", "click", || {
        if window().confirm_with_message("Cancellare la lavagna per tutti?").unwrap_or(false) {
            send(Op::Clear);
        }
    });
    on("bsave", "click", || {
        let svg = with(|s| s.board.svg());
        let bag = BlobPropertyBag::new();
        bag.set_type("image/svg+xml");
        if let Ok(b) = Blob::new_with_str_sequence_and_options(&js_sys::Array::of1(&svg.into()), &bag) {
            crate::chat::save_as(&b, "lavagna.svg");
        }
    });
    on("bwrite", "change", written);
    on("bwrite", "blur", || {
        with(|s| s.typing = None);
        show("bwrite", false);
    });
    let paper: HtmlCanvasElement = get("paper");
    crate::team::listen(&paper, "pointerdown", |e: PointerEvent| {
        if e.button() != 0 {
            return;
        }
        e.prevent_default();
        let at = place(&e);
        if with(|s| s.text) {
            return write(&e, at);
        }
        let _ = get::<HtmlElement>("paper").set_pointer_capture(e.pointer_id());
        with(|s| {
            let mut k = Stroke { color: s.color, ..Stroke::default() };
            k.extend(at);
            s.drawing = Some(k);
        });
        draw();
    });
    crate::team::listen(&paper, "pointermove", |e: PointerEvent| {
        let at = place(&e);
        if with(|s| s.drawing.as_mut().map(|k| k.extend(at))).is_some() {
            draw();
        }
    });
    for end in ["pointerup", "pointercancel"] {
        crate::team::listen(&paper, end, |_: PointerEvent| {
            if let Some(stroke) = with(|s| s.drawing.take()) {
                with(|s| s.last = Some(stroke.clone()));
                send(Op::Add { stroke });
                draw();
            }
        });
    }
    tools();
}

fn place(e: &PointerEvent) -> [u16; 2] {
    let r = get::<HtmlElement>("paper").get_bounding_client_rect();
    let v =
        |p: f64, from: f64, size: f64, most: u16| ((p - from) / size.max(1.0) * most as f64).clamp(0.0, most.into());
    [v(e.client_x(), r.left(), r.width(), WIDE) as u16, v(e.client_y(), r.top(), r.height(), TALL) as u16]
}

/// Un campo dove si è premuto; Invio lo mette sulla lavagna.
fn write(e: &PointerEvent, at: [u16; 2]) {
    with(|s| s.typing = Some(at));
    let area = get::<HtmlElement>("sheet").get_bounding_client_rect();
    let i: HtmlInputElement = get("bwrite");
    i.set_value("");
    let left = (e.client_x() - area.left()).min(area.width() - 170.0).max(0.0);
    let _ = i.style().set_property("left", &format!("{left}px"));
    let _ = i.style().set_property("top", &format!("{}px", e.client_y() - area.top()));
    show("bwrite", true);
    let _ = i.focus();
}

fn written() {
    let text = value("bwrite");
    let stroke = with(|s| Some(Stroke { color: s.color, points: vec![s.typing.take()?], text, ..Stroke::default() }));
    show("bwrite", false);
    if let Some(stroke) = stroke.filter(|k| !k.text.is_empty()) {
        with(|s| s.last = Some(stroke.clone()));
        send(Op::Add { stroke });
        draw();
    }
}

pub fn toggle(open: bool) {
    with(|s| s.open = open);
    show("board", open);
    let _ = get::<HtmlElement>("meet").class_list().toggle_with_force("boarding", open);
    crate::look::named("cboard", video::look::Icon::Board, "Lavagna");
    pressed("cboard", open);
    draw();
}

pub fn event(share: u32, op: Op) {
    with(|s| {
        if matches!(op, Op::All { .. }) {
            (s.share, s.board) = (share, Board::default());
        }
        if s.share == share {
            s.board.apply(op);
        }
    });
    draw();
}

fn tools() {
    let (color, text) = with(|s| (s.color as u32, s.text));
    let all = get::<HtmlElement>("colors").children();
    for i in 0..all.length() {
        let _ = all.item(i).unwrap().set_attribute("aria-pressed", if i == color { "true" } else { "false" });
    }
    pressed("btext", text);
}

fn draw() {
    if !with(|s| s.open) {
        return;
    }
    let me = crate::team::me();
    let (mine, some) = with(|s| (s.board.strokes.iter().any(|k| k.by == me), !s.board.strokes.is_empty()));
    for (id, on) in [("bundo", mine), ("bclear", some), ("bsave", some)] {
        get::<HtmlButtonElement>(id).set_disabled(!on);
    }
    let paper: HtmlCanvasElement = get("paper");
    let pen: CanvasRenderingContext2d = paper.get_context("2d").unwrap().unwrap().unchecked_into();
    pen.set_fill_style_str("#fff");
    pen.fill_rect(0.0, 0.0, paper.width().into(), paper.height().into());
    pen.set_line_cap("round");
    pen.set_line_join("round");
    with(|s| {
        let back = |l: &Stroke| s.board.strokes.iter().any(|k| k.points == l.points && k.text == l.text);
        if s.last.as_ref().is_some_and(back) {
            s.last = None;
        }
        s.board.strokes.iter().chain(&s.last).chain(&s.drawing).for_each(|k| ink(&pen, k));
    });
    pen.set_global_alpha(1.0);
}

fn ink(pen: &CanvasRenderingContext2d, k: &Stroke) {
    let [r, g, b] = COLORS[k.color as usize % COLORS.len()].1;
    let color = format!("rgb({r},{g},{b})");
    let at = |p: &[u16; 2]| (p[0] as f64 / SCALE, p[1] as f64 / SCALE);
    let Some((x, y)) = k.points.first().map(at) else { return };
    if !k.text.is_empty() {
        pen.set_global_alpha(1.0);
        pen.set_fill_style_str(&color);
        pen.set_font(&format!("{}px sans-serif", LETTERS as f64 / SCALE));
        pen.set_text_baseline("top");
        let _ = pen.fill_text(&k.text, x, y);
        return;
    }
    pen.set_global_alpha(k.alpha() as f64 / 255.0);
    pen.set_stroke_style_str(&color);
    pen.set_line_width(k.width() as f64 / SCALE);
    pen.begin_path();
    pen.move_to(x, y);
    // Anche un punto solo deve vedersi.
    pen.line_to(x + 0.1, y);
    k.points.iter().skip(1).map(at).for_each(|(x, y)| pen.line_to(x, y));
    pen.stroke();
}
