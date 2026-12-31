//! Quello che si vede in una chiamata: webcam, lavagna, stanze separate.

use super::kit::{big, button, colors, danger, does, hue, person, primary, row, strong, u, weak, Shape as Look};
use super::picture::{disc, stroke as draw, words, Area, Words};
use super::*;
use crate::team::State;
use gpui_kit::component::{Disableable, Sizable};
use std::collections::HashMap;
use video::board::{Op, Stroke, COLORS, LETTERS, TALL, WIDE};
use video::chat::Call;
use video::team::{camera_fits, Ask};

#[derive(Default)]
pub struct Stage {
    faces: HashMap<(u32, u32), Picture>,
    error: Option<String>,
    open: bool,
    color: u8,
    text: bool,
    /// Dove sta il foglio, dall'ultimo disegno.
    paper: std::rc::Rc<std::cell::Cell<Area>>,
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

impl App {
    pub(super) fn camera_button(&mut self, cx: &mut Cx) -> Vec<AnyElement> {
        let Some(l) = self.squad.live() else { return Vec::new() };
        let s = l.state();
        let on = s.cam.is_some() && s.cam == s.call;
        if let Some(e) = l.mirror().and_then(|c| c.error()) {
            l.camera(None);
            self.stage.error = Some(e);
        }
        let name = if on { "Spegni webcam" } else { "Webcam" };
        let b = big(if on { "video" } else { "video-off" }, name, on, false, cx, |a, _, _| a.flip_camera());
        let error = self.stage.error.clone().map(|e| say(e).into_any_element());
        std::iter::once(b.into_any_element()).chain(error).collect()
    }

    pub(super) fn flip_camera(&mut self) {
        self.stage.error = None;
        let Some(l) = self.squad.live() else { return };
        let s = l.state();
        let known = |id: &&String| self.cameras.iter().any(|c| c.0 == **id);
        let id = self.squad.prefs.camera.as_ref().filter(known).or(self.cameras.first().map(|c| &c.0));
        match id {
            _ if s.cam.is_some() && s.cam == s.call => l.camera(None),
            Some(id) => l.camera(Some(id)),
            None => self.stage.error = Some("Non trovo nessuna webcam collegata.".into()),
        }
    }

    pub(super) fn stage_tools(&mut self, c: &Call, w: &mut Window, cx: &mut Cx) -> Vec<AnyElement> {
        let Some(s) = self.live(|l| l.state()) else { return Vec::new() };
        let open = self.stage.open;
        let board = big("presentation", "Lavagna", open, false, cx, move |a, _, _| a.stage.open = !open);
        let mut all = vec![board.into_any_element()];
        let main = c.of.unwrap_or(c.id);
        let rooms: Vec<Call> = s.calls.iter().filter(|x| x.of == Some(main)).cloned().collect();
        let me = s.me.as_ref().map(|m| m.id);
        let gone = !s.calls.iter().filter(|x| x.id == main || x.of == Some(main)).any(|x| {
            // Chi ha cominciato è ancora qui?
            x.people.iter().any(|p| p.person == c.by.id)
        });
        let leads = Some(c.by.id) == me || gone;
        if rooms.is_empty() && !leads {
            return all;
        }
        let b = big("door-open", "Stanze", c.of.is_some(), false, cx, |a, w, _| a.toggle("stanze", w));
        let c = c.clone();
        let pop = self.pop("stanze", b, 340.0, w, cx, move |a, w, cx| {
            if rooms.is_empty() {
                return a.split(&c, me, w, cx);
            }
            let mut list = kit::column().gap_2().child(strong("Stanze aperte"));
            let main = s.calls.iter().find(|x| x.id == main).filter(|_| c.of.is_some());
            for r in main.into_iter().chain(&rooms) {
                let id = r.id;
                let who: Vec<&str> = r.people.iter().map(|p| p.name.as_str()).collect();
                let who = if who.is_empty() { "nessuno".into() } else { who.join(", ") };
                let line = row().id(("stanza", id as usize));
                let line = match id == c.id {
                    true => line.child(weak("Sei qui", cx)),
                    false => line.child(button("Entra").small().on_click(does(cx, move |a, _, _| {
                        if let Some(l) = a.squad.live() {
                            a.squad.enter(&l, id);
                        }
                        a.open = None;
                    }))),
                };
                list = list.child(line.child(say(format!("{}: {who}", r.title))));
            }
            let share = c.of.unwrap_or(c.id);
            list.when(leads, |d| {
                d.child(primary("Riporta tutti nella riunione").on_click(does(cx, move |a, _, _| {
                    a.live(|l| l.ask(Ask::Reunite { share }));
                    a.open = None;
                })))
            })
        });
        all.push(pop.into_any_element());
        all
    }

    fn split(&mut self, c: &Call, me: Option<u32>, w: &mut Window, cx: &mut Cx) -> Div {
        let mut others: Vec<_> = c.people.iter().filter(|p| Some(p.person) != me).cloned().collect();
        // Una riga per persona: i suoi dispositivi si spostano insieme.
        others.dedup_by_key(|p| p.person);
        let rooms = self.stage.rooms.clamp(2, 20);
        self.stage.rooms = rooms;
        let n = self.number("quante-stanze", "Quante", rooms as u32, 2..=20, w, cx, |a, v| a.stage.rooms = v as usize);
        let mut form = kit::column().gap_2().child(strong("Dividi in stanze"));
        form = form.child(weak("Ognuno va nella sua, poi li riporti tutti qui.", cx));
        form = form.child(row().child(say("Quante")).child(n));
        for (i, p) in others.iter().enumerate() {
            let place = self.stage.places.entry(p.person).or_insert(i % rooms);
            *place = (*place).min(rooms - 1);
            let (now, who) = (*place, p.person);
            let one = |r: usize| {
                kit::tick(format!("Stanza {}", r + 1), r == now, move |a, _, _| {
                    a.stage.places.insert(who, r);
                })
            };
            let pick = kit::choose("Stanza", format!("Stanza {}", now + 1), (0..rooms).map(one).collect(), cx);
            let line = div().id(("posto", who as usize)).flex().items_center().justify_between();
            form = form.child(line.child(say(p.name.clone())).child(pick));
        }
        if others.is_empty() {
            form = form.child(weak("Per ora ci sei solo tu.", cx));
        }
        let (share, all) = (c.id, others.iter().map(|p| p.person).collect::<Vec<_>>());
        form.child(primary("Apri le stanze").disabled(others.is_empty()).on_click(does(cx, move |a, _, _| {
            let people = |r| all.iter().copied().filter(|p| a.stage.places.get(p) == Some(&r)).collect();
            let rooms = (0..rooms).map(people).collect();
            a.live(|l| l.ask(Ask::Rooms { share, rooms }));
            a.stage.places.clear();
            a.open = None;
        })))
    }

    /// Chi ha la webcam accesa, me compreso. Senza webcam non si vede niente.
    pub(super) fn faces(&mut self, s: &State, c: &Call, side: bool, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let me = s.me.as_ref().map_or(0, |m| m.id);
        let mut all: Vec<_> = c.people.iter().filter(|p| p.cam).cloned().collect();
        self.stage.faces.retain(|k, f| {
            let keep = k.0 == c.id && all.iter().any(|p| p.seat() == k.1);
            if !keep {
                f.clear(w, cx);
            }
            keep
        });
        if all.is_empty() {
            return None;
        }
        // Prima gli altri.
        all.sort_by_key(|p| p.is_me(me));
        let size = w.viewport_size();
        let high = if side || self.stage.open { px(140.0) } else { (size.height * 0.42).max(px(150.0)) };
        let mut area = div().relative().flex_none().w_full().h(high).bg(black());
        let places = cells(size.width.as_f32(), high.as_f32(), all.len());
        for (p, [x, y, wide, tall]) in all.into_iter().zip(places) {
            let cell = div().absolute().left(px(x)).top(px(y)).w(px(wide)).h(px(tall)).p(px(3.0));
            area = area.child(cell.child(self.face(s, c.id, &p, tall, p.is_me(me), w, cx)));
        }
        Some(area)
    }

    #[allow(clippy::too_many_arguments)]
    fn face(
        &mut self,
        s: &State,
        share: u32,
        p: &video::chat::Caller,
        tall: f32,
        mine: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) -> impl IntoElement {
        let (who, name) = (p.seat(), p.label());
        let mirror = if mine { self.live(|l| l.mirror()).flatten() } else { None };
        let shot = if mine { None } else { self.live(|l| l.shot(share, who)).flatten() };
        let pic = self.stage.faces.entry((share, who)).or_default();
        pic.mirror = mine;
        let fresh = if mine {
            let (f, n) = mirror.map(|c| c.last()).unwrap_or_default();
            f.inspect(|f| pic.update(f, n, w, cx)).is_some()
        } else {
            if let Some(s) = shot.as_ref().filter(|s| pic.version != s.seq as u64 + 1 && camera_fits(&s.jpeg)) {
                if let Ok(f) = video::jpeg(&s.jpeg) {
                    pic.update(&f, s.seq as u64 + 1, w, cx);
                }
            }
            shot.is_some()
        };
        let talks = super::wall::talking(s, share, who);
        let shown = fresh && !pic.is_empty();
        let inside = if shown {
            pic.filled().into_any_element()
        } else {
            let tag = s.people.iter().find(|x| x.id == p.person).map_or(&*p.name, |x| &x.tag);
            person(tag, &p.name, (tall * 0.4).min(72.0), None, cx).into_any_element()
        };
        if !shown {
            self.later(500);
        }
        // La webcam accesa si dice anche a chi non vede lo schermo.
        let label = if mine { "La tua webcam è accesa".into() } else { format!("Webcam di {name}") };
        let name = SharedString::from(if mine { "Tu".to_string() } else { name });
        let tag = div().absolute().left(px(8.0)).bottom(px(8.0)).px_2().py(px(1.0)).rounded_md().text_color(white());
        let tag = tag.bg(black().opacity(0.65)).text_size(u(12.5)).child(name);
        let cheer = s.cheer(share, who).map(|e| {
            let d = div().absolute().right(px(10.0)).bottom(px(6.0)).text_size(px((tall * 0.3).clamp(26.0, 80.0)));
            d.child(e.to_string())
        });
        let edge = if talks { colors(cx).ok } else { transparent_black() };
        let d = div().id(("volto", who as usize)).role(Role::Image).aria_label(label).test_support().relative();
        let d = d.size_full().rounded_xl().overflow_hidden().bg(rgb(0x26262e)).border_2().border_color(edge);
        d.flex().items_center().justify_center().child(inside).child(tag).children(cheer)
    }

    /// La lavagna è aperta.
    pub(super) fn drawing(&self) -> bool {
        self.stage.open && self.live(|l| l.state().in_call().is_some()).unwrap_or(false)
    }

    pub(super) fn board(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let page = div().size_full().flex().flex_col();
        let Some((share, s)) = self.live(|l| l.state()).and_then(|s| Some((s.call?, s))) else { return page };
        let me = s.me.as_ref().map(|m| m.id);
        let board = if s.board.0 == share { s.board.1.clone() } else { Default::default() };
        let c = colors(cx);
        let mut bar = row().flex_none().px_3().py_2();
        for (i, (name, ink)) in COLORS.iter().enumerate() {
            let on = self.stage.color as usize == i;
            let d = div().id(*name).role(Role::Button).aria_label(*name).aria_selected(on).test_support();
            let d = d.size(u(24.0)).rounded_full().bg(hue(*ink)).cursor_pointer().border_2();
            let d = d.border_color(if on { c.accent } else { c.line });
            bar = bar.child(d.on_click(does(cx, move |a, _, _| a.stage.color = i as u8)));
        }
        let text = self.stage.text;
        bar = bar.child(kit::pill("Scritta", text, cx, move |a, _, _| (a.stage.text, a.stage.typing) = (!text, None)));
        let send = move |a: &App, op: Op| {
            a.live(|l| l.ask(Ask::Board { share, op }));
        };
        let mine = board.strokes.iter().any(|s| Some(s.by) == me);
        let undo = button("Annulla l'ultimo").small().disabled(!mine);
        bar = bar.child(undo.on_click(does(cx, move |a, _, _| send(a, Op::Undo { n: 0 }))));
        let some = !board.strokes.is_empty();
        if self.stage.wipe && some {
            bar = bar
                .child(danger("Sì, cancella per tutti").small().on_click(does(cx, move |a, _, _| {
                    send(a, Op::Clear);
                    a.stage.wipe = false;
                })))
                .child(button("No").small().on_click(does(cx, |a, _, _| a.stage.wipe = false)));
        } else {
            let wipe = button("Cancella tutto").small().disabled(!some);
            bar = bar.child(wipe.on_click(does(cx, |a, _, _| a.stage.wipe = true)));
        }
        let picture = board.clone();
        bar = bar.child(button("Salva").small().disabled(!some).on_click(does(cx, move |a, _, _| {
            a.stage.saved = Some(crate::recording::folder().and_then(|d| {
                let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d-%H%M%S");
                let file = d.join(format!("lavagna-{now}.svg"));
                std::fs::write(&file, picture.svg()).map_err(|e| e.to_string())?;
                Ok(file)
            }));
        })));
        bar = bar.child(button("Chiudi lavagna").small().on_click(does(cx, |a, _, _| a.stage.open = false)));
        let mut page = page.child(bar);
        match self.stage.saved.clone() {
            Some(Ok(f)) => {
                let name = f.file_name().unwrap_or_default().to_string_lossy().to_string();
                let open = button("Apri").small().on_click(does(cx, move |_, _, _| drop(open::that_detached(&f))));
                let ok = button("Ok").small().on_click(does(cx, |a, _, _| a.stage.saved = None));
                page = page.child(row().px_3().pb_2().child(say(format!("Salvata: {name}"))).child(open).child(ok));
            }
            Some(Err(e)) => page = page.child(say(format!("Non riesco a salvarla: {e}")).px_3()),
            None => {}
        }
        let back = |l: &Stroke| board.strokes.iter().any(|s| s.points == l.points && s.text == l.text);
        if self.stage.last.as_ref().is_some_and(back) {
            self.stage.last = None;
        }
        let new: Vec<Stroke> = self.stage.last.iter().chain(&self.stage.drawing).cloned().collect();
        let place = self.stage.paper.clone();
        let fit = move |b: Area, _: &mut Window, _: &mut Gpui| {
            let zoom = (b.size.width.as_f32() / WIDE as f32).min(b.size.height.as_f32() / TALL as f32);
            let r = Bounds::centered_at(b.center(), size(px(WIDE as f32 * zoom), px(TALL as f32 * zoom)));
            place.set(r);
            (r, zoom)
        };
        let paper = canvas(fit, move |_, (r, zoom), w, cx| {
            w.paint_quad(gpui_kit::fill(r, white()).corner_radii(px(6.0)));
            w.with_content_mask(Some(ContentMask { bounds: r }), |w| {
                board.strokes.iter().chain(&new).for_each(|s| ink(w, cx, r, zoom, s));
            });
        });
        let sheet = div().id("foglio").role(Role::Image).aria_label("Foglio della lavagna").test_support();
        let sheet = sheet
            .relative()
            .flex_1()
            .min_h_0()
            .m_2()
            .rounded_md()
            .bg(c.line)
            .cursor(CursorStyle::Crosshair)
            .child(paper.size_full());
        let sheet = sheet.on_mouse_down(
            MouseButton::Left,
            cx.listener(|a, e: &MouseDownEvent, _, cx| {
                let Some(at) = a.on_paper(e.position, true) else { return };
                if a.stage.text {
                    a.stage.typing = Some((at, String::new()));
                } else {
                    let mut s = Stroke { color: a.stage.color, ..Stroke::default() };
                    s.extend(at);
                    a.stage.drawing = Some(s);
                }
                cx.notify();
            }),
        );
        let sheet = sheet.on_mouse_move(cx.listener(|a, e: &MouseMoveEvent, _, cx| {
            let at = a.on_paper(e.position, false);
            if let Some((s, at)) = a.stage.drawing.as_mut().zip(at) {
                s.extend(at);
                cx.notify();
            }
        }));
        let done = move |a: &mut App, _: &MouseUpEvent, _: &mut Window, cx: &mut Cx| {
            if let Some(s) = a.stage.drawing.take() {
                send(a, Op::Add { stroke: s.clone() });
                a.stage.last = Some(s);
                cx.notify();
            }
        };
        let sheet = sheet.on_mouse_up(MouseButton::Left, cx.listener(done));
        let sheet = sheet.on_mouse_up_out(MouseButton::Left, cx.listener(done));
        let field = self.stage.typing.clone().map(|(at, text)| {
            let enter = kit::run(move |a, _, _| {
                let Some((at, text)) = a.stage.typing.take() else { return };
                let (color, text) = (a.stage.color, text.trim().to_string());
                if !text.is_empty() {
                    let stroke = Stroke { color, points: vec![at], text, ..Stroke::default() };
                    send(a, Op::Add { stroke: stroke.clone() });
                    a.stage.last = Some(stroke);
                }
            });
            let shape = Look {
                hint: "Scrivi e premi Invio".into(),
                most: 200,
                enter: Some(enter),
                focus: true,
                ..Look::default()
            };
            let key = format!("scritta-{}-{}", at[0], at[1]);
            let f = self.field(&key, "Scritta sulla lavagna", &text, shape, w, cx, |a, t| {
                if let Some(x) = &mut a.stage.typing {
                    x.1 = t;
                }
            });
            let (r, zoom) = (self.stage.paper.get(), self.stage.paper.get().size.width.as_f32() / WIDE as f32);
            let from = r.origin + point(px(at[0] as f32 * zoom), px(at[1] as f32 * zoom));
            deferred(
                anchored()
                    .position(from)
                    .snap_to_window_with_margin(px(8.0))
                    .child(div().w(u(260.0)).occlude().child(f)),
            )
        });
        page.child(sheet).children(field)
    }

    /// Un punto del foglio. `inside`: fuori non vale.
    fn on_paper(&self, p: Point<Pixels>, inside: bool) -> Option<[u16; 2]> {
        let r = self.stage.paper.get();
        let [x, y] = picture::relative(r, p);
        (!inside || r.contains(&p)).then_some([(x * WIDE as f32) as u16, (y * TALL as f32) as u16])
    }
}

fn ink(w: &mut Window, cx: &mut Gpui, paper: Area, zoom: f32, s: &Stroke) {
    let c = hue(COLORS[s.color as usize % COLORS.len()].1);
    let at = |q: &[u16; 2]| paper.origin + point(px(q[0] as f32 * zoom), px(q[1] as f32 * zoom));
    let Some(first) = s.points.first() else { return };
    if !s.text.is_empty() {
        let t = Words { text: &s.text, size: LETTERS as f32 * zoom, color: c, back: None, middle: false };
        return words(w, cx, at(first), t);
    }
    let (c, width) = (c.opacity(s.alpha() as f32 / 255.0), s.width() as f32 * zoom);
    if s.points.len() == 1 {
        return disc(w, at(first), width / 2.0, c);
    }
    draw(w, &s.points.iter().map(at).collect::<Vec<_>>(), width.max(1.0), c);
}

/// Riquadri 16:10 il più grandi possibile: posizione e misure.
fn cells(wide: f32, high: f32, n: usize) -> Vec<[f32; 4]> {
    let fit = |cols: usize| {
        let rows = n.div_ceil(cols);
        ((wide / cols as f32).min(high / rows as f32 * 1.6), cols, rows)
    };
    let Some((w, cols, rows)) = (1..=n).map(fit).max_by(|a, b| a.0.total_cmp(&b.0)) else { return Vec::new() };
    let h = w / 1.6;
    let place = |i: usize| {
        let (row, col) = (i / cols, i % cols);
        // L'ultima fila, se è corta, sta al centro.
        let len = if row + 1 == rows { n - row * cols } else { cols };
        let (left, top) = ((wide - len as f32 * w) / 2.0, (high - rows as f32 * h) / 2.0);
        [left + col as f32 * w, top + row as f32 * h, w, h]
    };
    (0..n).map(place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i_volti_ci_stanno_tutti() {
        for n in 0..=16 {
            let all = cells(900.0, 300.0, n);
            assert_eq!(all.len(), n);
            for (i, [x, y, w, h]) in all.iter().copied().enumerate() {
                assert!(x > -0.1 && y > -0.1 && x + w < 900.1 && y + h < 300.1 && w > 46.0, "{n}");
                let apart = |b: &[f32; 4]| x + w < b[0] + 0.1 || b[0] + b[2] < x + 0.1 || y + h < b[1] + 0.1;
                assert!(all[i + 1..].iter().all(apart), "{n}");
            }
        }
    }

    #[test]
    fn solo_immagini_piccole() {
        let f = |w, h| video::Frame { width: w, height: h, rgba: vec![90; (w * h * 4) as usize] };
        let jpeg = |f: &video::Frame| video::camera(f, 4000).unwrap();
        assert!(camera_fits(&jpeg(&f(320, 200))) && !camera_fits(&jpeg(&f(1600, 80))));
        assert!(!camera_fits(&[]) && !camera_fits(&[0xff; 40]) && !camera_fits(&[0; 40]));
    }
}
