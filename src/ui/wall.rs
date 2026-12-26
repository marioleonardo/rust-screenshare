//! Gli schermi del team che si stanno guardando, anche più di uno insieme.

use super::*;
use crate::receiver::Phase;
use crate::team::{self, State};
use egui::{Pos2, Rect, Sense};
use std::time::Duration;
use video::proto::{Shape, ShapeKind};
use video::team::{Ask, Button, Input};

const FADE: Duration = Duration::from_secs(3);
const TALK: Duration = Duration::from_millis(500);

pub struct Pointer {
    at: [f32; 2],
    name: String,
    color: Color32,
}

/// Un colore per persona, sempre lo stesso.
fn color(person: u32) -> Color32 {
    const ALL: [(u8, u8, u8); 6] =
        [(255, 120, 80), (90, 190, 255), (120, 220, 120), (240, 190, 60), (210, 140, 255), (255, 130, 190)];
    let (r, g, b) = ALL[person as usize % ALL.len()];
    Color32::from_rgb(r, g, b)
}

pub fn pointers(s: &State, share: u32) -> Vec<Pointer> {
    let fresh = s.pointers.iter().filter(|(k, v)| k.0 == share && v.1.elapsed() < FADE);
    fresh.map(|(k, v)| Pointer { at: v.0, name: s.name(k.1).into(), color: color(k.1) }).collect()
}

pub fn paint_pointers(ui: &egui::Ui, rect: Rect, all: &[Pointer]) {
    if !all.is_empty() {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
    let p = ui.painter().with_clip_rect(rect);
    for x in all {
        let at = rect.min + egui::vec2(x.at[0], x.at[1]) * rect.size();
        let tip = vec![at, at + egui::vec2(0.0, 18.0), at + egui::vec2(13.0, 13.0)];
        p.add(egui::Shape::convex_polygon(tip, x.color, egui::Stroke::new(1.5, Color32::BLACK)));
        let text = p.layout_no_wrap(x.name.clone(), egui::FontId::proportional(13.0), Color32::BLACK);
        let r = Rect::from_min_size(at + egui::vec2(14.0, 14.0), text.size()).expand2(egui::vec2(6.0, 3.0));
        p.rect_filled(r, 5, x.color);
        p.galley(r.min + egui::vec2(6.0, 3.0), text, Color32::BLACK);
    }
}

pub fn talking(s: &State, share: u32, person: u32) -> bool {
    s.talking.get(&(share, person)).is_some_and(|t| t.elapsed() < TALK)
}

/// Microfono: si apre solo premendo qui, o accettando una richiesta.
pub fn mic(ui: &mut egui::Ui, l: &Lobby, s: &State, share: u32) {
    // In chiamata si parla a tutta la chiamata, non solo a chi guarda.
    let share = s.call.unwrap_or(share);
    let on = s.mic == Some(share);
    let v = l.voice_status();
    let text = if on { "Microfono aperto" } else { "Microfono chiuso" };
    let icon = if on { video::look::Icon::Mic } else { video::look::Icon::Muted };
    let r = match s.call {
        Some(_) => parts::big(ui, icon, text, false, on),
        None => ui.add(if on { danger(text) } else { egui::Button::new(text) }),
    };
    let r = r.on_hover_text(if on { "Premi per chiuderlo" } else { "Premi per parlare a chi è qui" });
    if r.clicked() {
        l.mic(if on { None } else { Some(share) });
    }
    if on && v.mic {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(60.0, 8.0), Sense::hover());
        ui.painter().rect_filled(rect, 4, ui.visuals().widgets.inactive.bg_fill);
        let mut full = rect;
        full.set_width(rect.width() * v.level.sqrt());
        ui.painter().rect_filled(full, 4, accent(ui));
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    if on && !v.mic {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    if let Some(e) = v.error {
        ui.label(e);
    }
}

/// Barra di chi trasmette al team: chi guarda, chi parla, chi comanda.
pub fn sharing(ui: &mut egui::Ui, l: &Lobby, s: &State, id: u32) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        mic(ui, l, s, id);
        let Some(share) = s.share(id) else {
            ui.weak("Collegamento con il team…");
            return;
        };
        let me = s.me.as_ref().map(|m| m.id);
        for c in share.control.iter().copied() {
            if ui.add(danger(&format!("Togli il controllo a {}", s.name(c)))).clicked() {
                l.let_control(id, c, false);
            }
        }
        let guests: Vec<_> = share.guests.iter().filter(|g| Some(g.person) != me).collect();
        if guests.is_empty() {
            ui.weak("Non guarda ancora nessuno");
        }
        for g in guests {
            let name = s.name(g.person);
            let loud = talking(s, id, g.person);
            ui.menu_button(
                RichText::new(name).color(if loud { color(g.person) } else { ui.visuals().text_color() }),
                |ui| {
                    if !g.mic && ui.button("Invita a parlare").clicked() {
                        l.ask(Ask::AskVoice { share: id, person: g.person });
                        ui.close();
                    }
                    if !share.control.contains(&g.person) && ui.button("Lascia usare mouse e tastiera").clicked() {
                        l.let_control(id, g.person, true);
                        ui.close();
                    }
                },
            );
        }
        super::record::who(ui, s, id);
        if s.talking.iter().any(|(k, t)| k.0 == id && t.elapsed() < TALK) {
            ui.ctx().request_repaint_after(TALK);
        }
    });
    ui.add_space(4.0);
}

struct Tile {
    share: u32,
    title: String,
    receiver: Receiver,
    picture: Picture,
}

#[derive(Default)]
pub struct Wall {
    tiles: Vec<Tile>,
    /// Quello in grande, se ce n'è più di uno.
    big: Option<u32>,
    full: bool,
    tool: Option<ShapeKind>,
    from: Option<[f32; 2]>,
    pointed: Option<([f32; 2], f64)>,
    scroll: egui::Vec2,
    asked: Option<(u32, f64)>,
}

impl Wall {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub fn has(&self, share: u32) -> bool {
        self.tiles.iter().any(|t| t.share == share)
    }

    pub fn open(&mut self, ctx: &egui::Context, l: &Lobby, s: &video::team::Share, listen: bool) {
        if self.has(s.id) {
            return;
        }
        let Ok(server) = crate::login::base(&l.server) else { return };
        l.join(s.id, listen);
        let receiver = Receiver::start(server, s.room.clone(), s.pin.clone(), waker(ctx));
        receiver.listen(listen);
        self.tiles.push(Tile {
            share: s.id,
            title: format!("{}: {}", s.by.name, s.title),
            receiver,
            picture: Picture::default(),
        });
    }

    pub fn close(&mut self, l: &Lobby, share: u32) {
        self.tiles.retain(|t| t.share != share);
        l.leave(share);
        self.big = self.big.filter(|b| *b != share);
    }

    /// Toglie gli schermi finiti, uscendone davvero: anche il microfono si chiude.
    /// Vero se ne è sparito almeno uno.
    pub fn tidy(&mut self, l: &Lobby, s: &State) -> bool {
        let before = self.tiles.len();
        self.tiles.retain(|t| {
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

    pub fn show(&mut self, ui: &mut egui::Ui, l: &Lobby, record: &mut super::record::Panel) {
        let ctx = ui.ctx().clone();
        let s = l.state();
        let focus = self.big.or_else(|| (self.tiles.len() == 1).then(|| self.tiles[0].share));
        let control =
            focus.and_then(|f| s.share(f)).is_some_and(|x| s.me.as_ref().is_some_and(|m| x.control.contains(&m.id)));
        let (esc, f11) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::F11)));
        // Con il controllo, Esc va all'altro computer.
        if f11 || esc && self.full && !control {
            self.full = !self.full;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.full));
        }
        if !self.full {
            egui::Panel::bottom("squadra-barra").show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| self.bar(ui, l, &s, focus, control, record));
                record.captions(ui);
                ui.add_space(6.0);
            });
        }
        let back = egui::Frame::new().fill(Color32::BLACK);
        egui::CentralPanel::default().frame(back).show(ui, |ui| {
            let area = ui.max_rect();
            let n = self.tiles.len();
            let cells = layout(area, n, focus.and_then(|f| self.tiles.iter().position(|t| t.share == f)));
            for (i, cell) in cells.into_iter().enumerate() {
                let id = self.tiles[i].share;
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(cell).id_salt(id));
                self.tile(&mut child, i, l, &s, focus == Some(id), control);
            }
        });
    }

    fn bar(
        &mut self,
        ui: &mut egui::Ui,
        l: &Lobby,
        s: &State,
        focus: Option<u32>,
        control: bool,
        record: &mut super::record::Panel,
    ) {
        let Some(id) = focus else {
            ui.label("Scegli uno schermo per ingrandirlo");
            if ui.add(danger("Chiudi tutti")).clicked() {
                for t in self.tiles.iter().map(|t| t.share).collect::<Vec<_>>() {
                    self.close(l, t);
                }
            }
            return;
        };
        mic(ui, l, s, id);
        let mut listen = l.listening(id);
        if ui.toggle_value(&mut listen, "Audio").on_hover_text("Senti chi parla e il suo computer").clicked() {
            l.listen(id, listen);
            if let Some(t) = self.tiles.iter().find(|t| t.share == id) {
                t.receiver.listen(listen);
            }
        }
        let now = ui.input(|i| i.time);
        if control {
            if ui.add(danger("Restituisci il controllo")).clicked() {
                l.ask(Ask::LetControl { share: id, people: Vec::new() });
            }
        } else {
            let waiting = self.asked.is_some_and(|(a, t)| a == id && now - t < 10.0);
            let text = if waiting { "Controllo richiesto…" } else { "Chiedi il controllo" };
            if ui.add_enabled(!waiting, egui::Button::new(text)).clicked() {
                self.asked = Some((id, now));
                l.ask(Ask::AskControl { share: id });
            }
            for (k, name) in [(ShapeKind::Arrow, "Freccia"), (ShapeKind::Circle, "Cerchio")] {
                if ui.selectable_label(self.tool == Some(k), name).clicked() {
                    self.tool = (self.tool != Some(k)).then_some(k);
                }
            }
        }
        if let Some(t) = self.tiles.iter().find(|t| t.share == id) {
            record.bar(ui, Some((l, id)), Some(t.receiver.screen()), |to| t.receiver.tap(to));
        }
        if ui.button("Schermo intero").on_hover_text("F11").clicked() {
            self.full = true;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }
        if self.tiles.len() > 1 && self.big.is_some() && ui.button("Vedi tutti").clicked() {
            self.big = None;
        }
        if ui.add(danger("Chiudi")).clicked() {
            return self.close(l, id);
        }
        if let Some(t) = self.tiles.iter().find(|t| t.share == id) {
            let r = t.receiver.status();
            ui.weak(format!("{} · {:.0} fps · {:.2} Mbps", t.title, r.rates.fps, r.rates.mbps));
        }
        super::record::who(ui, s, id);
        for g in s.share(id).into_iter().flat_map(|s| &s.guests) {
            if talking(s, id, g.person) {
                ui.colored_label(color(g.person), format!("Parla {}", s.name(g.person)));
                ui.ctx().request_repaint_after(TALK);
            }
        }
    }

    fn tile(&mut self, ui: &mut egui::Ui, i: usize, l: &Lobby, s: &State, focus: bool, control: bool) {
        let ctx = ui.ctx().clone();
        let t = &mut self.tiles[i];
        let (id, r) = (t.share, t.receiver.status());
        t.picture.update(&ctx, &r.frame, r.version);
        let shown = t.picture.show(ui, Sense::click_and_drag());
        super::watch::message(ui, &r, shown.is_none());
        let area = ui.max_rect();
        if !focus {
            let name = ui.painter().layout_no_wrap(t.title.clone(), egui::FontId::proportional(14.0), Color32::WHITE);
            let at = Rect::from_min_size(area.min + egui::vec2(8.0, 8.0), name.size());
            ui.painter().rect_filled(at.expand(5.0), 5, Color32::from_black_alpha(190));
            ui.painter().galley(at.min, name, Color32::WHITE);
        }
        let Some(p) = shown else { return };
        let rect = p.rect;
        super::shapes::paint(&ui.painter().with_clip_rect(rect), rect, &r.shapes);
        paint_pointers(ui, rect, &pointers(s, id));
        if !focus {
            if p.clicked() {
                self.big = Some(id);
            }
            return;
        }
        let now = ctx.input(|i| i.time);
        let at = p.hover_pos().or(p.interact_pointer_pos()).map(|q| super::shapes::relative(rect, q));
        // Al massimo 30 posizioni al secondo, e solo se cambia.
        let moved = at.filter(|a| self.pointed.is_none_or(|(o, t)| o != *a && now - t > 1.0 / 30.0));
        if control {
            for input in self.inputs(ui, &p, at, moved) {
                l.ask(Ask::Input { share: id, input });
            }
        } else if let Some(kind) = self.tool {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            if p.drag_started() {
                let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(Pos2::ZERO);
                self.from = Some(super::shapes::relative(rect, start));
            }
            if let (Some(from), Some(to)) = (self.from, at) {
                let me = s.me.as_ref().map_or(0, |m| m.id);
                let shape = Shape { kind, from, to, color: color(me).to_array(), text: String::new() };
                super::shapes::paint(ui.painter(), rect, std::slice::from_ref(&shape));
                if p.drag_stopped() {
                    l.ask(Ask::Draw { share: id, shape });
                    self.from = None;
                }
            }
        } else if let Some(at) = moved {
            l.ask(Ask::Point { share: id, at });
        }
        if let Some(a) = moved {
            self.pointed = Some((a, now));
        }
    }

    fn inputs(
        &mut self,
        ui: &egui::Ui,
        p: &egui::Response,
        at: Option<[f32; 2]>,
        moved: Option<[f32; 2]>,
    ) -> Vec<Input> {
        let mut out: Vec<Input> = moved.map(|at| Input::Move { at }).into_iter().collect();
        ui.input(|i| {
            for (b, button) in [
                (egui::PointerButton::Primary, Button::Left),
                (egui::PointerButton::Middle, Button::Middle),
                (egui::PointerButton::Secondary, Button::Right),
            ] {
                if let Some(at) = at {
                    if i.pointer.button_pressed(b) && p.contains_pointer() {
                        out.push(Input::Button { at, button, down: true });
                    }
                    if i.pointer.button_released(b) {
                        out.push(Input::Button { at, button, down: false });
                    }
                }
            }
            if p.contains_pointer() {
                self.scroll += i.smooth_scroll_delta();
                let lines = egui::vec2((self.scroll.x / 40.0).trunc(), (self.scroll.y / 40.0).trunc());
                if lines != egui::Vec2::ZERO {
                    self.scroll -= lines * 40.0;
                    out.push(Input::Scroll { x: -lines.x as i32, y: -lines.y as i32 });
                }
            }
            out.extend(i.events.iter().filter_map(typed));
        });
        out
    }
}

/// Dalla tastiera di qui a quella dell'altro computer.
pub fn typed(e: &egui::Event) -> Option<Input> {
    use egui::{Event, Key};
    let ctrl = |key: &str| Some(Input::Key { key: key.into(), ctrl: true, alt: false, shift: false, meta: false });
    match e {
        Event::Text(text) => Some(Input::Text { text: text.clone() }),
        Event::Copy => ctrl("c"),
        Event::Cut => ctrl("x"),
        Event::Paste(_) => ctrl("v"),
        Event::Key { key, pressed: true, modifiers: m, .. } => {
            let name = match key {
                Key::Enter => "Enter",
                Key::Escape => "Escape",
                Key::Backspace => "Backspace",
                Key::Tab => "Tab",
                Key::Delete => "Delete",
                Key::ArrowLeft => "ArrowLeft",
                Key::ArrowRight => "ArrowRight",
                Key::ArrowUp => "ArrowUp",
                Key::ArrowDown => "ArrowDown",
                Key::Home => "Home",
                Key::End => "End",
                Key::PageUp => "PageUp",
                Key::PageDown => "PageDown",
                k => {
                    let n = k.symbol_or_name();
                    let function = n.len() > 1 && n.starts_with('F') && n[1..].parse::<u8>().is_ok();
                    // Le lettere normali arrivano già come testo.
                    if !function && (n.chars().count() != 1 || !(m.command || m.ctrl)) {
                        return None;
                    }
                    let key = if function { n.to_string() } else { n.to_lowercase() };
                    return Some(Input::Key {
                        key,
                        ctrl: m.command || m.ctrl,
                        alt: m.alt,
                        shift: m.shift,
                        meta: false,
                    });
                }
            };
            Some(Input::Key { key: name.into(), ctrl: m.command || m.ctrl, alt: m.alt, shift: m.shift, meta: false })
        }
        _ => None,
    }
}

/// Uno in grande con gli altri in fila sotto, oppure tutti uguali.
fn layout(area: Rect, n: usize, big: Option<usize>) -> Vec<Rect> {
    if n <= 1 {
        return vec![area; n];
    }
    let grid = |area: Rect, n: usize, cols: usize| {
        let rows = n.div_ceil(cols);
        let size = egui::vec2(area.width() / cols as f32, area.height() / rows as f32);
        (0..n).map(move |i| {
            let at = egui::vec2((i % cols) as f32 * size.x, (i / cols) as f32 * size.y);
            Rect::from_min_size(area.min + at, size).shrink(3.0)
        })
    };
    let Some(b) = big else { return grid(area, n, (n as f32).sqrt().ceil() as usize).collect() };
    let cut = area.max.y - (area.height() * 0.2).max(80.0);
    let strip = Rect::from_min_max(Pos2::new(area.min.x, cut), area.max);
    let mut small = grid(strip, n - 1, n - 1);
    let top = Rect::from_min_max(area.min, Pos2::new(area.max.x, cut));
    (0..n).map(|i| if i == b { top } else { small.next().unwrap() }).collect()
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
        let area = Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 700.0));
        for n in 1..10 {
            for big in [None, Some(0), Some(n - 1)] {
                let r = layout(area, n, big);
                assert_eq!(r.len(), n);
                for (i, a) in r.iter().enumerate() {
                    assert!(area.contains_rect(*a) && a.width() > 20.0 && a.height() > 20.0, "{n} {a:?}");
                    assert!(r[i + 1..].iter().all(|b| !a.intersects(*b)));
                }
            }
        }
    }

    #[test]
    fn tastiera_verso_l_altro_computer() {
        let key =
            |key, modifiers| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        assert_eq!(typed(&key(egui::Key::A, egui::Modifiers::NONE)), None);
        assert_eq!(typed(&egui::Event::Text("à".into())), Some(Input::Text { text: "à".into() }));
        assert!(
            matches!(typed(&key(egui::Key::S, egui::Modifiers::CTRL)), Some(Input::Key { key, ctrl: true, .. }) if key == "s")
        );
        assert!(
            matches!(typed(&key(egui::Key::F5, egui::Modifiers::NONE)), Some(Input::Key { key, .. }) if key == "F5")
        );
        assert!(
            matches!(typed(&egui::Event::Paste("x".into())), Some(Input::Key { key, ctrl: true, .. }) if key == "v")
        );
    }
}
