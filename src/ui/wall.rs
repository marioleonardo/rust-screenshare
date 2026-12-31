//! Gli schermi del team che si stanno guardando, anche più di uno insieme.

use super::kit::{big, button, colors, danger, does, go, menu, row, u, weak};
use super::picture::{at, relative, stroke, words, Area, Words};
use super::*;
use crate::receiver::Phase;
use crate::team::{self, State};
use gpui_kit::component::{Disableable, Sizable};
use std::rc::Rc;
use video::proto::{Shape, ShapeKind};
use video::team::{Ask, Button as Mouse, Input};

const FADE: Duration = Duration::from_secs(3);
const TALK: Duration = Duration::from_millis(500);

#[derive(Clone)]
pub struct Pointer {
    at: [f32; 2],
    name: String,
    color: Hsla,
}

/// Un colore per persona, sempre lo stesso.
fn color(person: u32) -> [u8; 4] {
    const ALL: [[u8; 4]; 6] = [
        [255, 120, 80, 255],
        [90, 190, 255, 255],
        [120, 220, 120, 255],
        [240, 190, 60, 255],
        [210, 140, 255, 255],
        [255, 130, 190, 255],
    ];
    ALL[person as usize % ALL.len()]
}

fn ink(person: u32) -> Hsla {
    rgba(u32::from_be_bytes(color(person))).into()
}

pub fn pointers(s: &State, share: u32) -> Vec<Pointer> {
    let fresh = s.pointers.iter().filter(|(k, v)| k.0 == share && v.1.elapsed() < FADE);
    fresh.map(|(k, v)| Pointer { at: v.0, name: s.name(k.1).into(), color: ink(k.1) }).collect()
}

pub fn paint_pointers(w: &mut Window, cx: &mut Gpui, r: Area, all: &[Pointer]) {
    for x in all {
        let tip = at(r, x.at);
        let points = [tip, tip + point(px(0.0), px(18.0)), tip + point(px(13.0), px(13.0))];
        let mut b = PathBuilder::fill();
        b.add_polygon(&points, true);
        if let Ok(p) = b.build() {
            w.paint_path(p, x.color);
        }
        stroke(w, &[points[0], points[1], points[2], points[0]], 1.5, black());
        let t = Words { text: &x.name, size: 13.0, color: black(), back: Some(x.color), middle: false };
        words(w, cx, tip + point(px(18.0), px(16.0)), t);
    }
}

pub fn talking(s: &State, share: u32, person: u32) -> bool {
    s.talking.get(&(share, person)).is_some_and(|t| t.elapsed() < TALK)
}

struct Tile {
    share: u32,
    /// Il server da cui arriva.
    lobby: Rc<Lobby>,
    title: String,
    receiver: Receiver,
    picture: Picture,
}

#[derive(Default)]
pub struct Wall {
    tiles: Vec<Tile>,
    /// Quello in grande, se ce n'è più di uno.
    big: Option<u32>,
    pub full: bool,
    /// In una finestrella a parte, finché non la si ingrandisce.
    pub small: bool,
    tool: Option<ShapeKind>,
    /// Freccia o cerchio che si sta disegnando.
    drag: Option<([f32; 2], [f32; 2])>,
    pointed: Option<([f32; 2], Instant)>,
    scroll: Point<Pixels>,
    asked: Option<(u32, Instant)>,
    /// Lo schermo che si sta comandando.
    control: Option<u32>,
}

impl Wall {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Si vede nella finestra principale.
    pub fn here(&self) -> bool {
        !self.is_empty() && !self.small
    }

    fn tile(&self, share: u32) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.share == share)
    }

    pub fn open(&mut self, notify: Notify, l: &Rc<Lobby>, s: &video::team::Share, listen: bool) {
        if self.tile(s.id).is_some() {
            return;
        }
        let Ok(server) = crate::login::base(&l.server) else { return };
        l.join(s.id, listen);
        let receiver = Receiver::start(server, s.room.clone(), s.pin.clone(), notify);
        receiver.listen(listen);
        let title = format!("{}: {}", s.by.name, s.title);
        self.tiles.push(Tile { share: s.id, lobby: l.clone(), title, receiver, picture: Picture::default() });
    }

    fn close(&mut self, share: u32) {
        self.tiles.extract_if(.., |t| t.share == share).for_each(|t| t.lobby.leave(share));
        self.big = self.big.filter(|b| *b != share);
    }

    /// Chiude gli schermi di un server che si lascia.
    pub fn leave(&mut self, server: &str) {
        self.tiles.retain(|t| t.lobby.server != server);
        self.big = self.big.filter(|b| self.tiles.iter().any(|t| t.share == *b));
    }

    /// Toglie gli schermi finiti, uscendone davvero: anche il microfono si chiude.
    /// Vero se ne è sparito almeno uno.
    pub fn tidy(&mut self, l: &Lobby, s: &State) -> bool {
        let before = self.tiles.len();
        self.tiles.retain(|t| {
            if t.lobby.server != l.server {
                return true;
            }
            let ended = matches!(t.receiver.status().phase, Phase::Ended | Phase::Failed(_));
            let keep = !ended && (!s.listed || s.share(t.share).is_some());
            if !keep {
                l.leave(t.share);
            }
            keep
        });
        self.big = self.big.filter(|b| self.tiles.iter().any(|t| t.share == *b));
        self.tiles.len() < before
    }

    /// Lo schermo su cui si agisce: quello in grande, o l'unico.
    fn focus(&self) -> Option<u32> {
        self.big.or_else(|| (self.tiles.len() == 1).then(|| self.tiles[0].share))
    }

    pub fn source(&self, share: u32) -> Option<&Receiver> {
        self.tile(share).map(|t| &t.receiver)
    }
}

impl App {
    pub(super) fn close_wall(&mut self) {
        for t in self.wall.tiles.iter().map(|t| t.share).collect::<Vec<_>>() {
            self.wall.close(t);
        }
    }

    /// A schermo intero, se la finestra principale è libera.
    pub(super) fn whole(&mut self, w: &mut Window) {
        if matches!(self.page, Page::Home) && self.side.is_none() && !self.wall.full {
            self.wall.small = false;
            self.wall_flip(w);
        }
    }

    /// Dalla finestrella a una grande.
    pub(super) fn enlarge(&mut self, w: &mut Window, cx: &mut Cx) {
        self.wall.small = false;
        let (big, main) = (size(px(1000.0), px(720.0)), self.main);
        let grow = move |w: &mut Window| {
            if compact(w) {
                w.resize(big);
            }
            w.activate_window();
        };
        if w.window_handle() == main || matches!(self.page, Page::Cast(_)) {
            grow(w);
        } else {
            cx.defer(move |cx| drop(main.update(cx, |_, w, _| grow(w))));
        }
    }

    pub(super) fn wall_flip(&mut self, w: &mut Window) {
        self.wall.full = !self.wall.full;
        if w.is_fullscreen() != self.wall.full {
            w.toggle_fullscreen();
        }
    }

    /// I tasti mentre si guardano gli schermi degli altri.
    pub(super) fn wall_key(&mut self, k: &Keystroke, w: &mut Window) -> bool {
        // Con il controllo, Esc va all'altro computer.
        if k.key == "f11" || k.key == "escape" && self.wall.full && self.wall.control.is_none() {
            self.wall_flip(w);
            return true;
        }
        let Some(share) = self.wall.control else { return false };
        // Mentre si scrive nella chat di lato i tasti restano qui.
        if !self.focus.is_focused(w) && w.window_handle() == self.main {
            return false;
        }
        let Some(input) = typed(k) else { return false };
        self.at(share, |l| l.ask(Ask::Input { share, input }));
        true
    }

    /// Microfono: si apre solo premendo qui, o accettando una richiesta.
    pub(super) fn mic_button(&mut self, share: u32, _: &mut Window, cx: &mut Cx) -> Vec<AnyElement> {
        let Some((s, v)) = self.at(share, |l| (l.state(), l.voice_status())) else { return Vec::new() };
        // In chiamata si parla a tutta la chiamata, non solo a chi guarda.
        let share = s.call.unwrap_or(share);
        let on = s.mic == Some(share);
        let text = if on { "Microfono aperto" } else { "Microfono chiuso" };
        let flip = move |a: &mut App, _: &mut Window, _: &mut Cx| {
            if let Some(l) = a.squad.at(share) {
                a.squad.mic(&l, (!on).then_some(share));
            }
        };
        let mut all = vec![match s.call {
            Some(_) => big(if on { "mic" } else { "mic-off" }, text, false, on, cx, flip).into_any_element(),
            None if on => danger(text).on_click(does(cx, flip)).into_any_element(),
            None => button(text).on_click(does(cx, flip)).into_any_element(),
        }];
        if on {
            self.later(if v.mic { 100 } else { 200 });
        }
        if on && v.mic {
            let c = colors(cx);
            let bar = div().w(u(60.0)).h(u(8.0)).rounded_full().bg(c.line).overflow_hidden();
            let full = div().h_full().rounded_full().bg(c.ok).w(gpui_kit::relative(v.level.sqrt().clamp(0.0, 1.0)));
            all.push(bar.child(full).into_any_element());
        }
        all.extend(v.error.map(|e| say(e).into_any_element()));
        all
    }

    /// Barra di chi trasmette al team: chi guarda, chi parla, chi comanda.
    pub(super) fn sharing_bar(&mut self, id: u32, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let s = self.at(id, |l| l.state())?;
        let mut bar = row().px_4().py_1().children(self.mic_button(id, w, cx));
        let Some(share) = s.share(id) else {
            return Some(bar.child(weak("Collegamento con il team…", cx)));
        };
        let me = s.me.as_ref().map(|m| m.id);
        for person in share.control.iter().copied() {
            let name = format!("Togli il controllo a {}", s.name(person));
            bar = bar.child(danger(name).on_click(does(cx, move |a, _, _| {
                a.at(id, |l| l.let_control(id, person, false));
            })));
        }
        let guests: Vec<_> = share.guests.iter().filter(|g| me.is_none_or(|m| !g.is_me(m))).collect();
        if guests.is_empty() {
            bar = bar.child(weak("Non guarda ancora nessuno", cx));
        }
        for g in guests {
            let (person, seat, mut name) = (g.person, g.seat(), s.name(g.person).to_string());
            if !g.seat.device.is_empty() {
                name = format!("{name} · {}", g.seat.device);
            }
            let mut items = Vec::new();
            if !g.mic {
                items.push(go("Invita a parlare", move |a, _, _| {
                    a.at(id, |l| l.ask(Ask::AskVoice { share: id, person }));
                }));
            }
            if !share.control.contains(&person) {
                items.push(go("Lascia usare mouse e tastiera", move |a, _, _| {
                    a.at(id, |l| l.let_control(id, person, true));
                }));
            }
            let mut b = button(name).small();
            if talking(&s, id, seat) {
                b = b.icon(kit::icon("volume-2", 14.0, ink(person)));
            }
            bar = bar.child(menu(b, items, cx));
        }
        if s.talking.iter().any(|(k, t)| k.0 == id && t.elapsed() < TALK) {
            self.later(500);
        }
        Some(bar.children(super::record::who(&s, id, cx)))
    }

    pub(super) fn show_wall(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let focus = self.wall.focus();
        let Some(s) = focus.map_or_else(|| self.live(|l| l.state()), |f| self.at(f, |l| l.state())) else {
            return div();
        };
        let mine = |x: &video::team::Share| s.me.as_ref().is_some_and(|m| x.control.contains(&m.id));
        self.wall.control = focus.filter(|f| s.share(*f).is_some_and(mine));
        let space = div().flex_1().min_h_0().w_full().relative().bg(black()).overflow_hidden();
        let big = focus.and_then(|f| self.wall.tiles.iter().position(|t| t.share == f));
        let cells = layout(self.wall.tiles.len(), big);
        let tiles = cells.into_iter().enumerate().map(|(i, [x, y, wide, high])| {
            let cell = div()
                .absolute()
                .left(gpui_kit::relative(x))
                .top(gpui_kit::relative(y))
                .w(gpui_kit::relative(wide))
                .h(gpui_kit::relative(high))
                .p(px(3.0));
            cell.child(self.tile(i, &s, focus, w, cx))
        });
        let tiles: Vec<Div> = tiles.collect();
        let page = div().size_full().flex().flex_col().child(space.children(tiles));
        if self.wall.full {
            return page;
        }
        if compact(w) {
            return page.child(self.small_bar(cx));
        }
        let bar = self.wall_bar(&s, focus, w, cx);
        page.child(bar).children(self.captions(w, cx))
    }

    /// Nella finestrella ci sta solo l'essenziale.
    fn small_bar(&mut self, cx: &mut Cx) -> Div {
        let ids: Vec<u32> = self.wall.tiles.iter().map(|t| t.share).collect();
        let on = ids.iter().any(|id| self.at(*id, |l| l.listening(*id)) == Some(true));
        let sound = kit::pill("Audio", on, cx, move |a, _, _| {
            for id in &ids {
                a.at(*id, |l| l.listen(*id, !on));
                if let Some(r) = a.wall.source(*id) {
                    r.listen(!on);
                }
            }
        });
        let grow = button("Ingrandisci").on_click(does(cx, |a, w, cx| a.enlarge(w, cx)));
        let close = danger("Chiudi").on_click(does(cx, |a, w, cx| {
            a.close_wall();
            // Aperta dall'agente solo per questo: così piccola non serve ad altro.
            if a.squad.alone && w.window_handle() == a.main && compact(w) {
                cx.quit();
            }
        }));
        row().px_2().py_1().child(sound).child(grow).child(close)
    }

    fn wall_bar(&mut self, s: &State, focus: Option<u32>, w: &mut Window, cx: &mut Cx) -> Div {
        let mut bar = row().px_3().py_2();
        let Some(id) = focus else {
            let all = danger("Chiudi tutti").on_click(does(cx, |a, _, _| {
                a.close_wall();
                a.squad.alone = false;
            }));
            return bar.child(say("Scegli uno schermo per ingrandirlo")).child(all);
        };
        bar = bar.children(self.mic_button(id, w, cx));
        let listening = self.at(id, |l| l.listening(id)).unwrap_or(false);
        bar = bar.child(kit::pill("Audio", listening, cx, move |a, _, _| {
            a.at(id, |l| l.listen(id, !listening));
            if let Some(r) = a.wall.source(id) {
                r.listen(!listening);
            }
        }));
        if self.wall.control.is_some() {
            bar = bar.child(danger("Restituisci il controllo").on_click(does(cx, move |a, _, _| {
                a.at(id, |l| l.ask(Ask::LetControl { share: id, people: Vec::new() }));
            })));
        } else {
            let waiting = self.wall.asked.is_some_and(|(a, t)| a == id && t.elapsed() < Duration::from_secs(10));
            if waiting {
                self.later(1000);
            }
            let text = if waiting { "Controllo richiesto…" } else { "Chiedi il controllo" };
            bar = bar.child(button(text).disabled(waiting).on_click(does(cx, move |a, _, _| {
                a.wall.asked = Some((id, Instant::now()));
                a.at(id, |l| l.ask(Ask::AskControl { share: id }));
            })));
            for (k, name) in [(ShapeKind::Arrow, "Freccia"), (ShapeKind::Circle, "Cerchio")] {
                let on = self.wall.tool == Some(k);
                bar = bar.child(kit::pill(name, on, cx, move |a, _, _| a.wall.tool = (!on).then_some(k)));
            }
        }
        bar = bar.child(self.record_bar(super::record::From::Tile(id), w, cx));
        bar = bar.child(button("Schermo intero").tooltip("F11").on_click(does(cx, |a, w, _| a.wall_flip(w))));
        if self.wall.tiles.len() > 1 && self.wall.big.is_some() {
            bar = bar.child(button("Vedi tutti").on_click(does(cx, |a, _, _| a.wall.big = None)));
        }
        bar = bar.child(danger("Chiudi").on_click(does(cx, move |a, w, _| {
            a.wall.close(id);
            if a.wall.is_empty() {
                // Chiusa a mano: la finestra resta, non è più dell'agente.
                a.squad.alone = false;
                if a.wall.full {
                    a.wall_flip(w);
                }
            }
        })));
        if let Some(t) = self.wall.tile(id) {
            let r = t.receiver.status().rates;
            bar = bar.child(weak(format!("{} · {:.0} fps · {:.2} Mbps", t.title, r.fps, r.mbps), cx));
        }
        bar = bar.children(super::record::who(s, id, cx));
        for g in s.share(id).into_iter().flat_map(|s| &s.guests).filter(|g| talking(s, id, g.seat())) {
            self.later(500);
            bar = bar.child(say(format!("Parla {}", s.name(g.person))).text_color(ink(g.person)));
        }
        bar
    }

    fn tile(&mut self, i: usize, s: &State, focus: Option<u32>, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let t = &mut self.wall.tiles[i];
        let (id, r) = (t.share, t.receiver.status());
        t.picture.update(&r.frame, r.version, w, cx);
        let (focused, empty, title) = (focus == Some(id), t.picture.is_empty(), t.title.clone());
        let (drawn, pointers) = (r.shapes.clone(), pointers(s, id));
        let me = s.me.as_ref().map_or(0, |m| m.id);
        let new = self.wall.drag.zip(self.wall.tool).filter(|_| focused);
        let new = new.map(|((from, to), kind)| Shape { kind, from, to, color: color(me), text: String::new() });
        let moving = !pointers.is_empty();
        let image = self.wall.tiles[i].picture.whole(move |r, w, cx| {
            picture::shapes(w, cx, r, &drawn);
            picture::shapes(w, cx, r, new.as_slice());
            paint_pointers(w, cx, r, &pointers);
        });
        if moving {
            self.later(500);
        }
        let area = div().id(("schermo", id as usize)).role(Role::Image).aria_label(title.clone()).test_support();
        let mut area =
            area.relative().size_full().child(image).children(super::watch::message(&r, empty).map(picture::note));
        if !focused {
            let name = say(title).text_size(u(13.0)).text_color(white()).px_2().py_1().rounded_md();
            let name = div().absolute().left(px(8.0)).top(px(8.0)).child(name.bg(black().opacity(0.75)));
            return area.child(name).on_click(does(cx, move |a, _, _| a.wall.big = Some(id))).into_any_element();
        }
        let control = self.wall.control == Some(id);
        if !control && self.wall.tool.is_some() {
            area = area.cursor(CursorStyle::Crosshair);
        }
        area = area.on_mouse_move(cx.listener(move |a, e: &MouseMoveEvent, _, cx| {
            let Some(at) = a.wall_at(id, e.position, false) else { return };
            if let Some(d) = a.wall.drag.as_mut().filter(|_| !control) {
                d.1 = at;
                cx.notify();
                return;
            }
            // Al massimo 30 posizioni al secondo, e solo se cambia.
            let fresh = |(o, t): ([f32; 2], Instant)| o != at && t.elapsed() > Duration::from_millis(33);
            if !a.wall.pointed.is_none_or(fresh) || a.wall.tool.is_some() && !control {
                return;
            }
            a.wall.pointed = Some((at, Instant::now()));
            a.at(id, |l| match control {
                true => l.ask(Ask::Input { share: id, input: Input::Move { at } }),
                false => l.ask(Ask::Point { share: id, at }),
            });
        }));
        for (from, button) in
            [(MouseButton::Left, Mouse::Left), (MouseButton::Middle, Mouse::Middle), (MouseButton::Right, Mouse::Right)]
        {
            area = area.on_mouse_down(
                from,
                cx.listener(move |a, e: &MouseDownEvent, w, cx| {
                    a.focus.focus(w, cx);
                    let Some(at) = a.wall_at(id, e.position, true) else { return };
                    if control {
                        a.at(id, |l| l.ask(Ask::Input { share: id, input: Input::Button { at, button, down: true } }));
                    } else if from == MouseButton::Left && a.wall.tool.is_some() {
                        a.wall.drag = Some((at, at));
                    }
                    cx.notify();
                }),
            );
            let up = move |a: &mut App, e: &MouseUpEvent, _: &mut Window, cx: &mut Cx| {
                let Some(at) = a.wall_at(id, e.position, false) else { return };
                if control {
                    a.at(id, |l| l.ask(Ask::Input { share: id, input: Input::Button { at, button, down: false } }));
                } else if let Some(((from, _), kind)) = a.wall.drag.take().zip(a.wall.tool) {
                    let shape = Shape { kind, from, to: at, color: color(me), text: String::new() };
                    a.at(id, |l| l.ask(Ask::Draw { share: id, shape }));
                }
                cx.notify();
            };
            // Il pulsante si lascia anche fuori: di là non deve restare premuto.
            area = area.on_mouse_up(from, cx.listener(up)).on_mouse_up_out(from, cx.listener(up));
        }
        if control {
            area = area.on_scroll(cx.listener(move |a, e: &ScrollEvent, _, _| {
                a.wall.scroll += e.delta.pixel_delta(px(40.0));
                let lines = a.wall.scroll.map(|v| (v.as_f32() / 40.0).trunc());
                if lines.x != 0.0 || lines.y != 0.0 {
                    a.wall.scroll -= lines.map(|v| px(v * 40.0));
                    let input = Input::Scroll { x: -lines.x as i32, y: -lines.y as i32 };
                    a.at(id, |l| l.ask(Ask::Input { share: id, input }));
                }
            }));
        }
        area.into_any_element()
    }

    /// Un punto dentro lo schermo, da 0 a 1. `inside`: fuori dall'immagine non vale.
    fn wall_at(&self, share: u32, p: Point<Pixels>, inside: bool) -> Option<[f32; 2]> {
        let area = self.wall.tile(share)?.picture.area.get();
        (!inside || area.contains(&p)).then(|| relative(area, p))
    }
}

/// Troppo stretta per i comandi interi.
fn compact(w: &Window) -> bool {
    w.viewport_size().width < px(620.0)
}

/// Dalla tastiera di qui a quella dell'altro computer.
pub fn typed(k: &Keystroke) -> Option<Input> {
    let m = &k.modifiers;
    let ctrl = m.control || m.platform;
    let named = match k.key.as_str() {
        "enter" => "Enter",
        "escape" => "Escape",
        "backspace" => "Backspace",
        "tab" => "Tab",
        "delete" => "Delete",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        _ => "",
    };
    let function = k.key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok());
    let key = |key: String| Some(Input::Key { key, ctrl, alt: m.alt, shift: m.shift, meta: false });
    if !named.is_empty() {
        return key(named.into());
    }
    if function {
        return key(k.key.to_uppercase());
    }
    // Con AltGr si scrive, anche se risultano premuti Ctrl e Alt.
    let text = k.key_char.clone().filter(|t| !t.is_empty() && (!ctrl || m.alt));
    if let Some(text) = text {
        return Some(Input::Text { text });
    }
    if k.key == "space" && !ctrl {
        return Some(Input::Text { text: " ".into() });
    }
    (ctrl && k.key.chars().count() == 1).then(|| k.key.to_lowercase()).and_then(key)
}

/// Uno in grande con gli altri in fila sotto, oppure tutti uguali. Posizioni e misure da 0 a 1.
fn layout(n: usize, big: Option<usize>) -> Vec<[f32; 4]> {
    if n <= 1 {
        return vec![[0.0, 0.0, 1.0, 1.0]; n];
    }
    let grid = |[x, y, w, h]: [f32; 4], n: usize, cols: usize| {
        let (w, h) = (w / cols as f32, h / n.div_ceil(cols) as f32);
        (0..n).map(move |i| [x + (i % cols) as f32 * w, y + (i / cols) as f32 * h, w, h])
    };
    let Some(b) = big else { return grid([0.0, 0.0, 1.0, 1.0], n, (n as f32).sqrt().ceil() as usize).collect() };
    let mut small = grid([0.0, 0.8, 1.0, 0.2], n - 1, n - 1);
    (0..n).map(|i| if i == b { [0.0, 0.0, 1.0, 0.8] } else { small.next().unwrap() }).collect()
}

/// Domande in attesa di una risposta: senza, non si apre e non si concede nulla.
pub fn question(r: &team::Request) -> (String, &'static str) {
    match r.wants {
        team::Wants::Voice => (format!("{} ti invita a parlare. Aprire il microfono?", r.by.name), "Apri il microfono"),
        team::Wants::Control => (format!("{} chiede di usare il tuo mouse e la tua tastiera.", r.by.name), "Permetti"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schermi_senza_sovrapporsi() {
        for n in 1..10 {
            for big in [None, Some(0), Some(n - 1)] {
                let r = layout(n, big);
                assert_eq!(r.len(), n);
                for (i, [x, y, w, h]) in r.iter().copied().enumerate() {
                    assert!(x >= 0.0 && y >= 0.0 && x + w < 1.001 && y + h < 1.001 && w > 0.05 && h > 0.05, "{n}");
                    let apart = |b: &[f32; 4]| {
                        x + w < b[0] + 0.001
                            || b[0] + b[2] < x + 0.001
                            || y + h < b[1] + 0.001
                            || b[1] + b[3] < y + 0.001
                    };
                    assert!(r[i + 1..].iter().all(apart), "{n} {big:?}");
                }
            }
        }
    }

    #[test]
    fn tastiera_verso_l_altro_computer() {
        let key = |k: &'static str, text: &str| {
            let mut k = Keystroke::parse(k).unwrap();
            k.key_char = Some(text.to_string()).filter(|t| !t.is_empty());
            typed(&k)
        };
        assert_eq!(key("a", "à"), Some(Input::Text { text: "à".into() }));
        assert_eq!(key("ctrl-alt-q", "@"), Some(Input::Text { text: "@".into() }));
        assert_eq!(key("shift", ""), None);
        assert!(matches!(key("ctrl-s", ""), Some(Input::Key { key, ctrl: true, .. }) if key == "s"));
        assert!(matches!(key("ctrl-v", ""), Some(Input::Key { key, ctrl: true, .. }) if key == "v"));
        assert!(matches!(key("f5", ""), Some(Input::Key { key, ctrl: false, .. }) if key == "F5"));
        assert!(matches!(key("enter", "\n"), Some(Input::Key { key, .. }) if key == "Enter"));
    }
}
