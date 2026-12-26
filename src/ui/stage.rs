//! Quello che si vede in una chiamata: webcam, lavagna, stanze separate.

use super::*;
use crate::team::State;
use egui::{pos2, vec2, Rect, Sense, Shape, Stroke as Line};
use std::collections::HashMap;
use std::time::Duration;
use video::board::{Op, Stroke, COLORS, LETTERS, TALL, WIDE};
use video::chat::Call;
use video::look::Icon;
use video::team::Ask;

#[derive(Default)]
pub struct Stage {
    pub cameras: Vec<(String, String)>,
    faces: HashMap<(u32, u32), Picture>,
    error: Option<String>,
    open: bool,
    color: u8,
    text: bool,
    /// Il tratto che si sta facendo.
    drawing: Option<Stroke>,
    /// Appena fatto: resta finché non torna dal server.
    last: Option<Stroke>,
    /// Dove si sta scrivendo, e cosa.
    typing: Option<([u16; 2], String)>,
    wipe: bool,
    saved: Option<Result<std::path::PathBuf, String>>,
    rooms: usize,
    /// In che stanza va ogni persona.
    places: HashMap<u32, usize>,
}

/// Le dimensioni di un JPEG, senza aprirlo: da un collega arrivano solo immagini piccole.
fn small(jpeg: &[u8]) -> bool {
    let mut at = 2;
    while let Some(h) = jpeg.get(at..at + 9) {
        let size = u16::from_be_bytes([h[2], h[3]]) as usize;
        if h[0] != 0xff || size < 2 {
            return false;
        }
        if matches!(h[1], 0xc0..=0xc2) {
            let (high, wide) = (u16::from_be_bytes([h[5], h[6]]), u16::from_be_bytes([h[7], h[8]]));
            return (1..=1280).contains(&wide) && (1..=1280).contains(&high);
        }
        at += 2 + size;
    }
    false
}

impl Stage {
    pub fn camera(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, chosen: &Option<String>) {
        let on = s.cam.is_some() && s.cam == s.call;
        let name = if on { "Spegni webcam" } else { "Webcam" };
        if parts::big(ui, Icon::Camera, name, on, false).clicked() {
            self.error = None;
            let known = |id: &&String| self.cameras.iter().any(|c| c.0 == **id);
            match chosen.as_ref().filter(known).or(self.cameras.first().map(|c| &c.0)) {
                _ if on => l.camera(None),
                Some(id) => l.camera(Some(id)),
                None => self.error = Some("Non trovo nessuna webcam collegata.".into()),
            }
        }
        if let Some(e) = l.mirror().and_then(|c| c.error()) {
            l.camera(None);
            self.error = Some(e);
        }
        if let Some(e) = &self.error {
            ui.label(e);
        }
    }

    pub fn tools(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, c: &Call) {
        if parts::big(ui, Icon::Board, "Lavagna", self.open, false).clicked() {
            self.open = !self.open;
        }
        let main = c.of.unwrap_or(c.id);
        let rooms: Vec<&Call> = s.calls.iter().filter(|x| x.of == Some(main)).collect();
        let me = s.me.as_ref().map(|m| m.id);
        let gone = !s.calls.iter().filter(|x| x.id == main || x.of == Some(main)).any(|x| {
            // Chi ha cominciato è ancora qui?
            x.people.iter().any(|p| p.person == c.by.id)
        });
        let leads = Some(c.by.id) == me || gone;
        if rooms.is_empty() && !leads {
            return;
        }
        let b = parts::big(ui, Icon::Rooms, "Stanze", c.of.is_some(), false);
        egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(320.0);
            if rooms.is_empty() {
                return self.split(ui, l, c, me);
            }
            ui.strong("Stanze aperte");
            let main = s.calls.iter().find(|x| x.id == main).filter(|_| c.of.is_some());
            for r in main.into_iter().chain(rooms) {
                ui.horizontal_wrapped(|ui| {
                    if r.id == c.id {
                        ui.weak("Sei qui");
                    } else if ui.button("Entra").clicked() {
                        l.enter(r.id);
                    }
                    let who: Vec<&str> = r.people.iter().map(|p| p.name.as_str()).collect();
                    let who = if who.is_empty() { "nessuno".into() } else { who.join(", ") };
                    ui.label(format!("{}: {who}", r.title));
                });
            }
            if leads && ui.add(primary(ui, "Riporta tutti nella riunione")).clicked() {
                l.ask(Ask::Reunite { share: c.of.unwrap_or(c.id) });
                ui.close();
            }
        });
    }

    fn split(&mut self, ui: &mut egui::Ui, l: &Lobby, c: &Call, me: Option<u32>) {
        ui.strong("Dividi in stanze");
        ui.weak("Ognuno va nella sua, poi li riporti tutti qui.");
        let others: Vec<_> = c.people.iter().filter(|p| Some(p.person) != me).collect();
        self.rooms = self.rooms.clamp(2, 20);
        ui.horizontal(|ui| {
            let label = ui.label("Quante");
            ui.add(egui::DragValue::new(&mut self.rooms).range(2..=20)).labelled_by(label.id);
        });
        for (i, p) in others.iter().enumerate() {
            let place = self.places.entry(p.person).or_insert(i % self.rooms);
            *place = (*place).min(self.rooms - 1);
            ui.horizontal(|ui| {
                let label = ui.label(&p.name);
                egui::ComboBox::from_id_salt(("stanza", p.person))
                    .width(110.0)
                    .selected_text(format!("Stanza {}", *place + 1))
                    .show_ui(ui, |ui| {
                        (0..self.rooms).for_each(|r| _ = ui.selectable_value(place, r, format!("Stanza {}", r + 1)))
                    })
                    .response
                    .labelled_by(label.id);
            });
        }
        if others.is_empty() {
            ui.weak("Per ora ci sei solo tu.");
        }
        if ui.add_enabled(!others.is_empty(), primary(ui, "Apri le stanze")).clicked() {
            let people = |r| others.iter().map(|p| p.person).filter(|p| self.places.get(p) == Some(&r)).collect();
            l.ask(Ask::Rooms { share: c.id, rooms: (0..self.rooms).map(people).collect() });
            self.places.clear();
            ui.close();
        }
    }

    /// Chi ha la webcam accesa, me compreso. Senza webcam non si vede niente.
    pub fn faces(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, c: &Call, side: bool) {
        let me = s.me.as_ref().map(|m| m.id);
        let mut all: Vec<(u32, &str)> = c.people.iter().filter(|p| p.cam).map(|p| (p.person, &*p.name)).collect();
        self.faces.retain(|k, _| k.0 == c.id && all.iter().any(|p| p.0 == k.1));
        if all.is_empty() {
            return;
        }
        // Prima gli altri.
        all.sort_by_key(|p| Some(p.0) == me);
        let high = ui.ctx().content_rect().height();
        let id = if side || self.open { "volti-piccoli" } else { "volti" };
        let size = if side || self.open { 130.0 } else { (high * 0.42).max(150.0) };
        let back = egui::Frame::new().fill(Color32::BLACK).inner_margin(3);
        egui::Panel::top(id).resizable(true).default_size(size).min_size(90.0).max_size(high * 0.7).frame(back).show(
            ui,
            |ui| {
                let area = ui.available_rect_before_wrap();
                for ((person, name), cell) in all.iter().zip(cells(area, all.len())) {
                    self.face(ui, l, s, c.id, *person, name, cell, Some(*person) == me);
                }
                ui.allocate_rect(area, Sense::hover());
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn face(&mut self, ui: &egui::Ui, l: &Lobby, s: &State, share: u32, person: u32, name: &str, r: Rect, mine: bool) {
        let p = ui.painter().with_clip_rect(r);
        p.rect_filled(r, 8, Color32::from_gray(28));
        let pic = self.faces.entry((share, person)).or_default();
        let fresh = if mine {
            let (f, n) = l.mirror().map(|c| c.last()).unwrap_or_default();
            f.inspect(|f| pic.update(ui.ctx(), f, n)).is_some()
        } else {
            let shot = l.shot(share, person);
            if let Some(s) = shot.as_ref().filter(|s| pic.version != s.seq as u64 + 1 && small(&s.jpeg)) {
                if let Ok(f) = video::jpeg(&s.jpeg) {
                    pic.update(ui.ctx(), &f, s.seq as u64 + 1);
                }
            }
            shot.is_some()
        };
        match pic.texture.as_ref().filter(|_| fresh) {
            Some(t) => {
                // Riempie il riquadro, tagliando i bordi.
                let size = t.resolution_vec2();
                let zoom = (r.width() / size.x).max(r.height() / size.y);
                let part = r.size() / (size * zoom);
                let mut uv = Rect::from_center_size(pos2(0.5, 0.5), part);
                if mine {
                    // Come allo specchio.
                    (uv.min.x, uv.max.x) = (uv.max.x, uv.min.x);
                }
                p.add(egui::epaint::RectShape::filled(r, 8, Color32::WHITE).with_texture(t.id(), uv));
            }
            None => {
                let tag = s.people.iter().find(|x| x.id == person).map_or(name, |x| &x.tag);
                let size = (r.height() * 0.4).min(72.0);
                parts::avatar(&p, r.center(), size, tag, name, None, &parts::colors(ui));
                ui.ctx().request_repaint_after(Duration::from_millis(500));
            }
        }
        if super::wall::talking(s, share, person) {
            let edge = Line::new(3.0, accent(ui));
            p.rect_stroke(r, 8, edge, egui::StrokeKind::Inside);
        }
        let name = if mine { "Tu" } else { name };
        let text = p.layout_no_wrap(name.into(), egui::FontId::proportional(13.0), Color32::WHITE);
        let at = r.left_bottom() + vec2(10.0, -10.0 - text.size().y);
        p.rect_filled(Rect::from_min_size(at, text.size()).expand2(vec2(5.0, 2.0)), 5, Color32::from_black_alpha(170));
        p.galley(at, text, Color32::WHITE);
        // La webcam accesa si dice anche a chi non vede lo schermo.
        let label = if mine { "La tua webcam è accesa".into() } else { format!("Webcam di {name}") };
        let r = ui.interact(r, ui.scope_id().with(("volto", person)), Sense::hover());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
    }

    pub fn drawing(&self, s: &State) -> bool {
        self.open && s.in_call().is_some()
    }

    pub fn board(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State) {
        let Some(share) = s.call else { return };
        let me = s.me.as_ref().map(|m| m.id);
        let board = (s.board.0 == share).then(|| s.board.1.clone()).unwrap_or_default();
        let send = |op| l.ask(Ask::Board { share, op });
        ui.horizontal_wrapped(|ui| {
            for (i, (name, [r, g, b])) in COLORS.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                let on = self.color as usize == i;
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, *name));
                ui.painter().circle_filled(rect.center(), 9.0, Color32::from_rgb(*r, *g, *b));
                let edge = if on { Line::new(2.5, accent(ui)) } else { Line::new(1.0, Color32::from_gray(150)) };
                ui.painter().circle_stroke(rect.center(), if on { 12.5 } else { 9.5 }, edge);
                if resp.on_hover_text(*name).clicked() {
                    self.color = i as u8;
                }
            }
            if ui.selectable_label(self.text, "Scritta").on_hover_text("Poi premi dove vuoi scrivere").clicked() {
                (self.text, self.typing) = (!self.text, None);
            }
            let mine = board.strokes.iter().any(|s| Some(s.by) == me);
            if ui.add_enabled(mine, egui::Button::new("Annulla l'ultimo")).clicked() {
                send(Op::Undo { n: 0 });
            }
            let some = !board.strokes.is_empty();
            if self.wipe && some {
                if ui.add(danger("Sì, cancella per tutti")).clicked() {
                    send(Op::Clear);
                    self.wipe = false;
                }
                if ui.button("No").clicked() {
                    self.wipe = false;
                }
            } else if ui.add_enabled(some, egui::Button::new("Cancella tutto")).clicked() {
                self.wipe = true;
            }
            if ui.add_enabled(some, egui::Button::new("Salva")).clicked() {
                self.saved = Some(crate::recording::folder().and_then(|d| {
                    let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d-%H%M%S");
                    let file = d.join(format!("lavagna-{now}.svg"));
                    std::fs::write(&file, board.svg()).map_err(|e| e.to_string())?;
                    Ok(file)
                }));
            }
            if ui.button("Chiudi lavagna").clicked() {
                self.open = false;
            }
        });
        let mut done = false;
        match &self.saved {
            Some(Ok(f)) => drop(ui.horizontal_wrapped(|ui| {
                ui.label(format!("Salvata: {}", f.file_name().unwrap_or_default().to_string_lossy()));
                if ui.button("Apri").clicked() {
                    let _ = open::that_detached(f);
                }
                done = ui.button("Ok").clicked();
            })),
            Some(Err(e)) => drop(ui.label(format!("Non riesco a salvarla: {e}"))),
            None => {}
        }
        if done {
            self.saved = None;
        }
        let area = ui.available_rect_before_wrap();
        let zoom = (area.width() / WIDE as f32).min(area.height() / TALL as f32);
        let paper = Rect::from_center_size(area.center(), vec2(WIDE as f32, TALL as f32) * zoom);
        let r = ui.allocate_rect(paper, Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Crosshair);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Foglio della lavagna"));
        let p = ui.painter().with_clip_rect(paper);
        p.rect_filled(paper, 6, Color32::WHITE);
        if self.last.as_ref().is_some_and(|l| board.strokes.iter().any(|s| s.points == l.points && s.text == l.text)) {
            self.last = None;
        }
        for s in board.strokes.iter().chain(&self.last).chain(&self.drawing) {
            ink(&p, paper, zoom, s);
        }
        let at = r.interact_pointer_pos().map(|q| {
            let v = (q - paper.min) / zoom;
            [v.x.clamp(0.0, WIDE as f32) as u16, v.y.clamp(0.0, TALL as f32) as u16]
        });
        if self.text {
            if let (true, Some(at)) = (r.clicked(), at) {
                self.typing = Some((at, String::new()));
            }
            return self.write(ui, paper, zoom, send);
        }
        if let Some(at) = at.filter(|_| r.is_pointer_button_down_on() || r.dragged()) {
            let new = || Stroke { color: self.color, ..Stroke::default() };
            self.drawing.get_or_insert_with(new).extend(at);
        } else if let Some(s) = self.drawing.take() {
            send(Op::Add { stroke: s.clone() });
            self.last = Some(s);
        }
    }

    fn write(&mut self, ui: &mut egui::Ui, paper: Rect, zoom: f32, send: impl Fn(Op)) {
        let Some((at, text)) = &mut self.typing else { return };
        let from = paper.min + vec2(at[0] as f32, at[1] as f32) * zoom;
        let size = vec2((paper.right() - from.x).max(160.0), LETTERS as f32 * zoom + 14.0);
        let edit = egui::TextEdit::singleline(text).char_limit(200).hint_text("Scrivi e premi Invio");
        let r = ui.put(Rect::from_min_size(from, size), edit);
        if text.is_empty() && !r.has_focus() && !r.lost_focus() {
            r.request_focus();
        }
        if !r.lost_focus() {
            return;
        }
        let stroke = Stroke { color: self.color, points: vec![*at], text: text.trim().into(), ..Stroke::default() };
        if !stroke.text.is_empty() {
            send(Op::Add { stroke: stroke.clone() });
            self.last = Some(stroke);
        }
        self.typing = None;
    }
}

fn ink(p: &egui::Painter, paper: Rect, zoom: f32, s: &Stroke) {
    let [r, g, b] = COLORS[s.color as usize % COLORS.len()].1;
    let color = Color32::from_rgba_unmultiplied(r, g, b, s.alpha());
    let at = |q: &[u16; 2]| paper.min + vec2(q[0] as f32, q[1] as f32) * zoom;
    let Some(first) = s.points.first() else { return };
    if !s.text.is_empty() {
        let font = egui::FontId::proportional(LETTERS as f32 * zoom);
        p.text(at(first), egui::Align2::LEFT_TOP, &s.text, font, Color32::from_rgb(r, g, b));
        return;
    }
    let width = s.width() as f32 * zoom;
    if s.points.len() == 1 {
        p.circle_filled(at(first), width / 2.0, color);
        return;
    }
    p.add(Shape::line(s.points.iter().map(at).collect(), Line::new(width.max(1.0), color)));
}

/// Riquadri 16:10 il più grandi possibile.
fn cells(area: Rect, n: usize) -> Vec<Rect> {
    let fit = |cols: usize| {
        let rows = n.div_ceil(cols);
        let w = (area.width() / cols as f32).min(area.height() / rows as f32 * 1.6);
        (w, cols, rows)
    };
    let Some((w, cols, rows)) = (1..=n).map(fit).max_by(|a, b| a.0.total_cmp(&b.0)) else { return Vec::new() };
    let size = vec2(w, w / 1.6);
    (0..n)
        .map(|i| {
            let (row, col) = (i / cols, i % cols);
            // L'ultima fila, se è corta, sta al centro.
            let len = if row + 1 == rows { n - row * cols } else { cols };
            let left = area.center().x - len as f32 * w / 2.0;
            let top = area.center().y - rows as f32 * size.y / 2.0;
            Rect::from_min_size(pos2(left + col as f32 * w, top + row as f32 * size.y), size).shrink(3.0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i_volti_ci_stanno_tutti() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(900.0, 300.0));
        for n in 0..=16 {
            let all = cells(area, n);
            assert_eq!(all.len(), n);
            assert!(all.iter().all(|r| area.expand(0.1).contains_rect(*r) && r.width() > 40.0), "{n}");
            assert!(all.iter().enumerate().all(|(i, a)| all[..i].iter().all(|b| !a.shrink(0.1).intersects(*b))));
        }
    }

    #[test]
    fn solo_immagini_piccole() {
        let f = |w, h| video::Frame { width: w, height: h, rgba: vec![90; (w * h * 4) as usize] };
        let jpeg = |f: &video::Frame| video::camera(f, 4000).unwrap();
        assert!(small(&jpeg(&f(320, 200))) && !small(&jpeg(&f(1600, 80))));
        assert!(!small(&[]) && !small(&[0xff; 40]) && !small(&[0; 40]));
    }
}
