//! Mentre si trasmette: comandi, disegni, link.

use super::kit::{button, colors, danger, does, pill, row, strong, u, weak, Shape as Look};
use super::picture::{at, relative, Area};
use super::shortcuts::{Global, Shortcuts};
use super::*;
use crate::caster::{Config, Phase, FULL};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Sizable};
use video::proto::{Shape, ShapeKind, State};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    None,
    Crop,
    Draw(ShapeKind),
}

/// I colori per disegnare.
const INKS: [(&str, [u8; 4]); 6] = [
    ("Rosso", [255, 60, 60, 255]),
    ("Giallo", [255, 200, 40, 255]),
    ("Verde", [60, 200, 90, 255]),
    ("Blu", [70, 140, 255, 255]),
    ("Bianco", [255, 255, 255, 255]),
    ("Nero", [20, 20, 20, 255]),
];

pub struct View {
    /// Prima della trasmissione, così le scorciatoie si sganciano per prime.
    _global: Option<Global>,
    pub caster: Caster,
    config: Config,
    address: String,
    link: String,
    /// Lo stesso, per chi è nella stessa rete Tailscale.
    tailscale: Option<String>,
    /// Trasmissione del team, se lo è: la vede chi può, più chi ha il link se lo si apre a tutti.
    pub team: Option<u32>,
    pub picture: Picture,
    tool: Tool,
    color: usize,
    /// Da dove a dove si sta trascinando, nell'immagine.
    drag: Option<([f32; 2], [f32; 2])>,
    /// Testo che si sta scrivendo, e dove.
    typing: Option<([f32; 2], String)>,
    copied: Option<Instant>,
}

/// Il codice da inquadrare, disegnato a quadratini.
pub fn qr(text: &str) -> Option<impl IntoElement> {
    let code = qrcode::QrCode::new(text).ok()?;
    let (n, dots) = (code.width(), code.to_colors());
    let paint = move |b: Area, _: (), w: &mut Window, _: &mut Gpui| {
        w.paint_quad(gpui_kit::fill(b, white()).corner_radii(px(8.0)));
        let side = b.size.width / (n + 8) as f32;
        for (y, line) in dots.chunks(n).enumerate() {
            let mut x = 0;
            while x < n {
                let run = line[x..].iter().take_while(|c| **c == qrcode::Color::Dark).count();
                if run > 0 {
                    let from = b.origin + point(side * (x + 4) as f32, side * (y + 4) as f32);
                    w.paint_quad(gpui_kit::fill(Bounds::new(from, size(side * run as f32, side)), black()));
                }
                x += run.max(1);
            }
        }
    };
    let code = div().id("qr").role(Role::Image).aria_label("Codice da inquadrare").size(u(170.0));
    Some(code.child(canvas(|_, _, _| (), paint).size_full()))
}

impl View {
    pub fn new(
        caster: Caster,
        config: Config,
        address: String,
        link: String,
        tailscale: Option<String>,
        keys: &Shortcuts,
    ) -> Self {
        Self {
            _global: Global::register(keys, caster.remote()),
            caster,
            config,
            address,
            link,
            tailscale,
            team: None,
            picture: Picture::default(),
            tool: Tool::None,
            color: 0,
            drag: None,
            typing: None,
            copied: None,
        }
    }

    /// Se è finita, e perché.
    pub fn over(&self) -> Option<Option<String>> {
        match self.caster.status().phase {
            Phase::Failed(e) => Some(Some(format!("Trasmissione interrotta: {e}."))),
            _ => self.caster.stopping().then_some(None),
        }
    }

    pub fn key(&mut self, k: &Keystroke, action: Option<Action>) -> bool {
        match action {
            Some(Action::Start) => self.caster.set_state(State::Live),
            Some(Action::Pause) => self.caster.set_state(State::Paused),
            Some(Action::Blank) => self.caster.set_state(State::Blank),
            Some(Action::Stop) => self.caster.remote().stop(),
            None if k.key == "escape" && self.typing.is_some() => self.typing = None,
            None if k.key == "z" && shortcuts::command(&k.modifiers) && self.typing.is_none() => self.undo(),
            None => return false,
        }
        true
    }

    fn undo(&mut self) {
        self.caster.remote().draw(|s| drop(s.pop()));
    }

    /// I disegni seguono l'inquadratura: con un altro ritaglio finirebbero nel posto sbagliato.
    fn set_crop(&mut self, crop: [f32; 4]) {
        self.caster.set_crop(crop);
        self.caster.set_shapes(Vec::new());
    }

    fn shape(&self, kind: ShapeKind, from: [f32; 2], to: [f32; 2], text: String) -> Shape {
        Shape { kind, from, to, color: INKS[self.color].1, text }
    }

    fn finish_text(&mut self) {
        if let Some((at, text)) = self.typing.take().filter(|t| !t.1.trim().is_empty()) {
            let shape = self.shape(ShapeKind::Text, at, at, text.trim().into());
            self.caster.remote().draw(|s| s.push(shape));
        }
    }

    fn release(&mut self) {
        let Some((a, b)) = self.drag.take() else { return };
        let area = self.picture.area.get().size;
        match self.tool {
            Tool::Crop => {
                let size = [(a[0] - b[0]).abs(), (a[1] - b[1]).abs()];
                if size[0] * area.width.as_f32() < 20.0 || size[1] * area.height.as_f32() < 20.0 {
                    return;
                }
                // L'anteprima può essere già ritagliata: il nuovo ritaglio vale dentro il vecchio.
                let old = self.caster.crop();
                self.set_crop([
                    old[0] + a[0].min(b[0]) * old[2],
                    old[1] + a[1].min(b[1]) * old[3],
                    size[0] * old[2],
                    size[1] * old[3],
                ]);
                self.tool = Tool::None;
            }
            Tool::Draw(ShapeKind::Text) => {
                self.finish_text();
                self.typing = Some((b, String::new()));
            }
            Tool::Draw(kind) if a != b => {
                let shape = self.shape(kind, a, b, String::new());
                self.caster.remote().draw(|s| s.push(shape));
            }
            _ => {}
        }
    }
}

impl App {
    fn cast(&mut self) -> Option<&mut View> {
        match &mut self.page {
            Page::Cast(v) => Some(v),
            _ => None,
        }
    }

    fn on_cast(&mut self, f: impl FnOnce(&mut View)) {
        if let Some(v) = self.cast() {
            f(v)
        }
    }

    pub(super) fn show_cast(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(team) = self.cast().map(|v| v.team) else { return div() };
        let links = team.and_then(|id| self.at(id, |l| l.state().links)).unwrap_or_default();
        let v = self.cast().unwrap();
        if let Some(id) = team {
            let server = v.config.server.clone().unwrap_or_default();
            let link = links.get(&id).map(|pin| relay::client::page_url(&server, &v.config.room, pin));
            v.link = link.unwrap_or_default();
        }
        let s = v.caster.status();
        let (state, sound, camera) = (v.caster.state(), v.caster.sound(), v.caster.camera());
        v.picture.update(&s.preview, s.version, w, cx);

        let c = colors(cx);
        let mut bar = row().flex_none().px_4().py_2().border_b_1().border_color(c.line);
        for (st, name, a) in [
            (State::Live, "In onda", Action::Start),
            (State::Paused, "Pausa", Action::Pause),
            (State::Blank, "Oscura", Action::Blank),
        ] {
            let b = pill(name, state == st, cx, move |a, _, _| a.on_cast(|v| v.caster.set_state(st)));
            bar = bar.child(b.tooltip(self.settings.shortcuts.text(a)));
        }
        let stop = danger("Ferma").small().tooltip(self.settings.shortcuts.text(Action::Stop));
        bar = bar.child(stop.on_click(does(cx, |a, w, cx| a.home(None, w, cx))));
        bar =
            bar.child(pill("Audio del computer", sound, cx, move |a, _, _| a.on_cast(|v| v.caster.set_sound(!sound))));
        if !self.cameras.is_empty() {
            let set = |a: &mut App, id| a.on_cast(|v| v.caster.set_camera(id));
            bar = bar.child(home::camera_menu(&self.cameras, &camera, cx, set));
        }
        bar = bar.child(self.record_bar(record::From::Cast, w, cx));
        bar = bar.child(say(match (&s.phase, state) {
            (Phase::Connecting, _) => "Collegamento…".to_string(),
            (Phase::Retrying(_), _) => "Connessione persa, riprovo…".to_string(),
            (_, State::Paused) => "In pausa: chi guarda vede l'ultima immagine".to_string(),
            (_, State::Blank) => "Oscurato: chi guarda vede nero".to_string(),
            _ => match s.viewers {
                0 => "In onda, non guarda ancora nessuno".to_string(),
                1 => match s.direct {
                    Some(k) => format!("In onda, 1 persona guarda (collegamento diretto: {k})"),
                    None => "In onda, 1 persona guarda".to_string(),
                },
                n => format!("In onda, {n} persone guardano"),
            },
        }));
        let mut page = div().size_full().flex().flex_col().child(bar).children(self.captions(w, cx));
        page = page.children(s.notice.clone().map(|n| kit::alert(n, cx).rounded_none().flex_none()));
        if let Some(id) = team {
            page = page.children(self.sharing_bar(id, w, cx));
        }
        let wide = w.viewport_size().width > px(720.0);
        let tools = self.cast_tools(cx);
        let image = self.cast_canvas(w, cx);
        let middle = div().flex_1().min_w_0().min_h_0().flex().flex_col().child(tools).child(image);
        let side = div().id("dettagli").flex_none().overflow_y_scroll().p_3().border_color(c.line).bg(c.card);
        let side = side.child(self.cast_side(&s, cx));
        let body = div().flex_1().min_h_0().flex();
        page.child(match wide {
            true => body.child(middle).child(side.w(u(260.0)).h_full().border_l_1()),
            false => body.flex_col().child(middle).child(side.h(u(190.0)).w_full().border_t_1()),
        })
    }

    fn cast_side(&mut self, s: &crate::caster::Status, cx: &mut Cx) -> Div {
        let away = self.sharing().is_some_and(|t| self.at(t, |l| l.away()).unwrap_or(false));
        let v = self.cast().unwrap();
        let (team, open) = (v.team, !v.link.is_empty());
        let mut side = kit::column().gap_2();
        if let Some(share) = team.filter(|_| !away) {
            // Per far vedere uno schermo del team anche a chi non ha un account.
            side = side.child(kit::check("Link aperto a tutti", open, cx, move |a, on, _, _| {
                a.at(share, |l| l.ask(video::team::Ask::OpenLink { share, on }));
            }));
            let t = if open { "Chiunque abbia il link può guardare." } else { "Per chi non ha un account." };
            side = side.child(weak(t, cx));
            if open {
                side = side.child(self.share_link(cx));
            }
        } else {
            let (tailscale, server) = (v.tailscale.clone(), v.config.server.is_some());
            let mut rows = vec![("Indirizzo", v.address.clone()), ("PIN", v.config.pin.clone())];
            if server {
                rows.insert(1, ("Stanza", v.config.room.clone()));
            }
            side =
                side.child(strong("Per guardare")).child(weak("Apri il link nel browser, o inquadra il codice.", cx));
            side = side.child(self.share_link(cx));
            if let Some(t) = tailscale {
                let b = button("Copia link per Tailscale").small().tooltip("Per chi è nella tua stessa rete Tailscale");
                side =
                    side.child(b.on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(t.clone()))));
            }
            side = side.children(rows.into_iter().map(|(k, v)| pair(k, kit::copyable(k, v), cx)));
        }
        side = side.child(kit::line(cx)).child(strong("Andamento"));
        let all = [
            ("Modulo", s.engine.clone()),
            ("Immagine", format!("{}×{}", s.preview.width, s.preview.height)),
            ("Fotogrammi", format!("{:.0} al secondo", s.rates.fps)),
            ("Banda", format!("{:.2} Mbps", s.rates.mbps)),
            (
                "Cattura",
                if s.capture.0.is_empty() { "-".into() } else { format!("{}, {:.1} ms", s.capture.0, s.capture.1) },
            ),
            ("Compressione", format!("{:.1} ms", s.encode_ms)),
            ("Saltati", s.skipped.to_string()),
        ];
        side.children(all.into_iter().map(|(k, v)| pair(k, say(v), cx)))
    }

    fn share_link(&mut self, cx: &mut Cx) -> Div {
        let v = self.cast().unwrap();
        let fresh = v.copied.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        let code = qr(&v.link);
        if fresh {
            self.later(2000);
        }
        let copy = button(if fresh { "Copiato" } else { "Copia link" }).small().on_click(does(cx, |a, _, cx| {
            let Some(v) = a.cast() else { return };
            cx.write_to_clipboard(ClipboardItem::new_string(v.link.clone()));
            v.copied = Some(Instant::now());
        }));
        div().flex().flex_col().items_start().gap_2().children(code).child(copy)
    }

    fn cast_tools(&mut self, cx: &mut Cx) -> Div {
        let v = self.cast().unwrap();
        let (tool, color, cropped) = (v.tool, v.color, v.caster.crop() != FULL);
        let some = !v.caster.shapes().is_empty();
        let mut bar = row().flex_none().px_4().py_2();
        for (t, name) in [
            (Tool::Draw(ShapeKind::Arrow), "Freccia"),
            (Tool::Draw(ShapeKind::Line), "Linea"),
            (Tool::Draw(ShapeKind::Circle), "Cerchio"),
            (Tool::Draw(ShapeKind::Text), "Testo"),
            (Tool::Crop, "Ritaglia"),
        ] {
            bar = bar.child(pill(name, tool == t, cx, move |a, _, _| {
                a.on_cast(|v| {
                    v.tool = if v.tool == t { Tool::None } else { t };
                    (v.drag, v.typing) = (None, None);
                })
            }));
        }
        for (i, (name, ink)) in INKS.into_iter().enumerate() {
            let on = i == color;
            let edge = if on { colors(cx).accent } else { colors(cx).line };
            let d =
                div().id(name).role(Role::Button).aria_label(name).aria_selected(on).test_support().cursor_pointer();
            let d = d.size(u(20.0)).rounded_full().bg(rgba(u32::from_be_bytes(ink))).border_2().border_color(edge);
            bar = bar.child(d.on_click(does(cx, move |a, _, _| a.on_cast(|v| v.color = i))));
        }
        let undo = button("Annulla").small().disabled(!some).on_click(does(cx, |a, _, _| a.on_cast(View::undo)));
        let wipe = button("Cancella tutto").small().disabled(!some);
        let wipe = wipe.on_click(does(cx, |a, _, _| a.on_cast(|v| v.caster.set_shapes(Vec::new()))));
        bar = bar.child(undo).child(wipe);
        if cropped {
            let all = button("Schermo intero").small();
            bar = bar.child(all.on_click(does(cx, |a, _, _| a.on_cast(|v| v.set_crop(FULL)))));
        }
        bar
    }

    fn cast_canvas(&mut self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let pointers =
            self.sharing().and_then(|id| self.at(id, |l| wall::pointers(&l.state(), id))).unwrap_or_default();
        if !pointers.is_empty() {
            self.later(500);
        }
        let v = self.cast().unwrap();
        let space = div().flex_1().min_h_0().p_2();
        if v.picture.is_empty() {
            return space.flex().items_center().justify_center().child(Spinner::new()).into_any_element();
        }
        let (tool, drag) = (v.tool, v.drag);
        let mut drawn = v.caster.shapes();
        if let (Some((a, b)), Tool::Draw(kind)) = (drag, tool) {
            if kind != ShapeKind::Text {
                drawn.push(v.shape(kind, a, b, String::new()));
            }
        }
        let crop = drag.filter(|_| tool == Tool::Crop);
        let image = v.picture.whole(move |r, w, cx| {
            picture::shapes(w, cx, r, &drawn);
            wall::paint_pointers(w, cx, r, &pointers);
            if let Some((a, b)) = crop {
                shade(w, r, a, b);
            }
        });
        let typing = v.typing.clone();
        let area = div().id("anteprima").role(Role::Image).aria_label("Quello che stai trasmettendo").test_support();
        let area = area.relative().size_full().when(tool != Tool::None, |d| d.cursor(CursorStyle::Crosshair));
        let area = area.child(image).on_mouse_down(
            MouseButton::Left,
            cx.listener(|a, e: &MouseDownEvent, _, cx| {
                let Some(v) = a.cast().filter(|v| v.tool != Tool::None) else { return };
                let r = v.picture.area.get();
                if r.contains(&e.position) {
                    let at = relative(r, e.position);
                    v.drag = Some((at, at));
                    cx.notify();
                }
            }),
        );
        let area = area.on_mouse_move(cx.listener(|a, e: &MouseMoveEvent, _, cx| {
            let Some(v) = a.cast() else { return };
            let r = v.picture.area.get();
            if let Some(d) = &mut v.drag {
                d.1 = relative(r, e.position);
                cx.notify();
            }
        }));
        let up = |a: &mut App, _: &MouseUpEvent, _: &mut Window, cx: &mut Cx| {
            a.on_cast(View::release);
            cx.notify();
        };
        let area =
            area.on_mouse_up(MouseButton::Left, cx.listener(up)).on_mouse_up_out(MouseButton::Left, cx.listener(up));
        let field = typing.map(|(p, text)| {
            let enter = kit::run(|a, _, _| a.on_cast(View::finish_text));
            let shape = Look {
                hint: "Scrivi e premi Invio".into(),
                most: 200,
                enter: Some(enter),
                focus: true,
                ..Look::default()
            };
            let key = format!("testo-{}-{}", p[0], p[1]);
            let f = self.field(&key, "Testo da scrivere", &text, shape, w, cx, |a, t| {
                a.on_cast(|v| v.typing = v.typing.take().map(|(at, _)| (at, t)))
            });
            let from = at(self.cast().unwrap().picture.area.get(), p) - point(px(120.0), px(18.0));
            let f = div().w(u(240.0)).occlude().child(f);
            deferred(anchored().position(from).snap_to_window_with_margin(px(8.0)).child(f))
        });
        space.child(area.children(field)).into_any_element()
    }
}

/// Oscura quello che resta fuori dal ritaglio.
fn shade(w: &mut Window, r: Area, a: [f32; 2], b: [f32; 2]) {
    let (a, b) = (at(r, a), at(r, b));
    let area = Bounds::from_corners(point(a.x.min(b.x), a.y.min(b.y)), point(a.x.max(b.x), a.y.max(b.y)));
    let (from, to) = (r.origin, r.bottom_right());
    let (min, max) = (area.origin, area.bottom_right());
    for part in [
        Bounds::from_corners(from, point(to.x, min.y)),
        Bounds::from_corners(point(from.x, max.y), to),
        Bounds::from_corners(point(from.x, min.y), point(min.x, max.y)),
        Bounds::from_corners(point(max.x, min.y), point(to.x, max.y)),
    ] {
        w.paint_quad(gpui_kit::fill(part, black().opacity(0.55)));
    }
}

fn pair(name: &'static str, what: impl IntoElement, cx: &Gpui) -> Div {
    let what = div().flex_1().min_w_0().text_size(u(13.0)).child(what);
    div().flex().gap_2().child(weak(name, cx).flex_none().w(u(92.0))).child(what)
}
