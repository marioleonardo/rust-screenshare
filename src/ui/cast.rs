use super::shortcuts::Global;
use super::*;
use crate::caster::{Config, Phase, FULL};
use egui::{Pos2, Rect, Sense};
use video::proto::{Shape, ShapeKind, State};

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    None,
    Crop,
    Draw(ShapeKind),
}

pub struct View {
    /// Prima della trasmissione, così le scorciatoie si sganciano per prime.
    _global: Option<Global>,
    pub caster: Caster,
    config: Config,
    address: String,
    link: String,
    /// Lo stesso, per chi è nella stessa rete Tailscale.
    tailscale: Option<String>,
    pub cameras: Vec<(String, String)>,
    /// Trasmissione del team, se lo è: la vede chi può, più chi ha il link se lo si apre a tutti.
    pub team: Option<u32>,
    pointers: Vec<super::wall::Pointer>,
    qr: Option<egui::TextureHandle>,
    picture: Picture,
    tool: Tool,
    color: Color32,
    /// Punto di partenza del trascinamento, nell'immagine.
    from: Option<[f32; 2]>,
    /// Testo che si sta scrivendo, e dove.
    typing: Option<([f32; 2], String)>,
    copied: Option<f64>,
}

fn qr(ctx: &egui::Context, text: &str) -> Option<egui::TextureHandle> {
    let code = qrcode::QrCode::new(text).ok()?;
    let n = code.width();
    let mut img = egui::ColorImage::filled([n + 8, n + 8], Color32::WHITE);
    for (i, c) in code.to_colors().into_iter().enumerate() {
        if c == qrcode::Color::Dark {
            img[(i % n + 4, i / n + 4)] = Color32::BLACK;
        }
    }
    Some(ctx.load_texture("qr", img, egui::TextureOptions::NEAREST))
}

impl View {
    pub fn new(
        ctx: &egui::Context,
        caster: Caster,
        config: Config,
        address: String,
        link: String,
        tailscale: Option<String>,
        keys: &Shortcuts,
    ) -> Self {
        Self {
            _global: Global::register(keys, caster.remote()),
            qr: qr(ctx, &link),
            caster,
            config,
            address,
            link,
            tailscale,
            cameras: Vec::new(),
            team: None,
            pointers: Vec::new(),
            picture: Picture::default(),
            tool: Tool::None,
            color: Color32::from_rgb(255, 60, 60),
            from: None,
            typing: None,
            copied: None,
        }
    }

    /// Some quando si torna alla pagina iniziale, con un eventuale messaggio.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        action: Option<Action>,
        keys: &Shortcuts,
        lobby: Option<&Lobby>,
        record: &mut super::record::Panel,
    ) -> Option<Option<String>> {
        let ctx = ui.ctx().clone();
        let s = self.caster.status();
        if let Phase::Failed(e) = &s.phase {
            return Some(Some(format!("Trasmissione interrotta: {e}.")));
        }
        if self.caster.stopping() {
            return Some(None);
        }
        self.picture.update(&ctx, &s.preview, s.version);
        let state = self.caster.state();
        let mut next = match action {
            Some(Action::Start) => Some(State::Live),
            Some(Action::Pause) => Some(State::Paused),
            Some(Action::Blank) => Some(State::Blank),
            Some(Action::Stop) => return Some(None),
            None => None,
        };
        let mut stop = false;
        egui::Panel::top("comandi").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (st, name, a) in [
                    (State::Live, "In onda", Action::Start),
                    (State::Paused, "Pausa", Action::Pause),
                    (State::Blank, "Oscura", Action::Blank),
                ] {
                    if ui.selectable_label(state == st, name).on_hover_text(keys.text(&ctx, a)).clicked() {
                        next = Some(st);
                    }
                }
                stop = ui.add(danger("Ferma")).on_hover_text(keys.text(&ctx, Action::Stop)).clicked();
                if ui.max_rect().width() < 640.0 {
                    ui.end_row();
                }
                let mut sound = self.caster.sound();
                if ui.toggle_value(&mut sound, "Audio del computer").clicked() {
                    self.caster.set_sound(sound);
                }
                if !self.cameras.is_empty() {
                    let mut now = self.caster.camera();
                    if super::home::camera_menu(ui, &self.cameras, &mut now) {
                        self.caster.set_camera(now);
                    }
                }
                let team = lobby.zip(self.team);
                record.bar(ui, team, Some(self.caster.screen()), |to| self.caster.tap(to));
                ui.label(match (&s.phase, state) {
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
                });
            });
            record.captions(ui);
            ui.add_space(6.0);
        });
        if let Some(n) = &s.notice {
            egui::Panel::top("avviso").show(ui, |ui| alert(ui, n));
        }
        if let Some(n) = next.filter(|n| *n != state) {
            self.caster.set_state(n);
            ctx.request_repaint();
        }
        if stop {
            return Some(None);
        }
        self.pointers.clear();
        if let (Some(l), Some(id)) = (lobby, self.team) {
            let s = l.state();
            self.pointers = super::wall::pointers(&s, id);
            egui::Panel::top("squadra").show(ui, |ui| super::wall::sharing(ui, l, &s, id));
        }
        let open = lobby.zip(self.team).and_then(|(l, id)| l.state().links.get(&id).cloned());
        let link = open.map_or(String::new(), |pin| relay::client::page_url(&self.server(), &self.config.room, &pin));
        if self.team.is_some() && link != self.link {
            self.qr = qr(&ctx, &link).filter(|_| !link.is_empty());
            self.link = link;
        }
        let wide = ui.available_width() > 720.0;
        let side = |v: &mut Self, ui: &mut egui::Ui| {
            egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| v.side(ui, &s, lobby));
        };
        if wide {
            egui::Panel::right("dettagli").resizable(false).exact_size(250.0).show(ui, |ui| side(self, ui));
        } else {
            egui::Panel::bottom("dettagli").resizable(true).default_size(190.0).show(ui, |ui| side(self, ui));
        }
        egui::Panel::top("strumenti").show(ui, |ui| self.tools(ui));
        egui::CentralPanel::default().show(ui, |ui| self.canvas(ui));
        None
    }

    fn server(&self) -> String {
        self.config.server.clone().unwrap_or_default()
    }

    /// Per far vedere uno schermo del team anche a chi non ha un account.
    fn open_link(&mut self, ui: &mut egui::Ui, l: &Lobby, share: u32) {
        let mut on = !self.link.is_empty();
        let hint = "Chiunque abbia il link vede lo schermo, senza account. Spegnendolo smette subito di valere.";
        if ui.checkbox(&mut on, "Link aperto a tutti").on_hover_text(hint).clicked() {
            l.ask(video::team::Ask::OpenLink { share, on });
        }
        if !self.link.is_empty() {
            ui.weak("Chiunque abbia il link può guardare.");
            self.share_link(ui);
        }
    }

    fn side(&mut self, ui: &mut egui::Ui, s: &crate::caster::Status, lobby: Option<&Lobby>) {
        ui.add_space(8.0);
        ui.spacing_mut().interact_size.y = 20.0;
        ui.spacing_mut().item_spacing.y = 6.0;
        if self.team.is_none() {
            self.invite(ui);
            ui.separator();
        } else if let Some((l, id)) = lobby.zip(self.team) {
            self.open_link(ui, l, id);
            ui.separator();
        }
        ui.strong("Andamento");
        egui::Grid::new("andamento").num_columns(2).show(ui, |ui| {
            for (k, v) in [
                ("Modulo", s.engine.clone()),
                ("Immagine", format!("{}×{}", s.preview.width, s.preview.height)),
                ("Fotogrammi", format!("{:.0} al secondo", s.rates.fps)),
                ("Banda", format!("{:.2} Mbps", s.rates.mbps)),
                ("Cattura", format!("{}, {:.1} ms", s.capture.0, s.capture.1)),
                ("Compressione", format!("{:.1} ms", s.encode_ms)),
                ("Saltati", s.skipped.to_string()),
            ] {
                ui.weak(k);
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            }
        });
        ui.add_space(8.0);
    }

    fn invite(&mut self, ui: &mut egui::Ui) {
        ui.strong("Per guardare");
        ui.label("Apri il link nel browser, o inquadra il codice.");
        self.share_link(ui);
        if let Some(t) = &self.tailscale {
            if ui
                .button("Copia link per Tailscale")
                .on_hover_text("Per chi è nella tua stessa rete Tailscale")
                .clicked()
            {
                ui.ctx().copy_text(t.clone());
            }
        }
        egui::Grid::new("accesso").num_columns(2).show(ui, |ui| {
            let mut rows = vec![("Indirizzo", &self.address), ("PIN", &self.config.pin)];
            if self.config.server.is_some() {
                rows.insert(1, ("Stanza", &self.config.room));
            }
            for (k, v) in rows {
                ui.weak(k);
                ui.add(egui::Label::new(egui::RichText::new(v).monospace()).truncate().selectable(true));
                ui.end_row();
            }
        });
    }

    fn share_link(&mut self, ui: &mut egui::Ui) {
        if let Some(q) = &self.qr {
            ui.image((q.id(), egui::Vec2::splat(170.0)));
        }
        let now = ui.input(|i| i.time);
        let fresh = self.copied.is_some_and(|t| now - t < 2.0);
        if ui.button(if fresh { "Copiato" } else { "Copia link" }).clicked() {
            ui.ctx().copy_text(self.link.clone());
            self.copied = Some(now);
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
        }
    }

    fn tools(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (t, name) in [
                (Tool::Draw(ShapeKind::Arrow), "Freccia"),
                (Tool::Draw(ShapeKind::Line), "Linea"),
                (Tool::Draw(ShapeKind::Circle), "Cerchio"),
                (Tool::Draw(ShapeKind::Text), "Testo"),
                (Tool::Crop, "Ritaglia"),
            ] {
                if ui.selectable_label(self.tool == t, name).clicked() {
                    self.tool = if self.tool == t { Tool::None } else { t };
                    (self.from, self.typing) = (None, None);
                }
            }
            ui.color_edit_button_srgba(&mut self.color).on_hover_text("Colore");
            let undo = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
            let some = !self.caster.shapes().is_empty();
            let clicked = ui.add_enabled(some, egui::Button::new("Annulla")).clicked();
            if clicked || some && self.typing.is_none() && ui.input_mut(|i| i.consume_shortcut(&undo)) {
                self.caster.remote().draw(|s| drop(s.pop()));
            }
            if ui.add_enabled(some, egui::Button::new("Cancella tutto")).clicked() {
                self.caster.set_shapes(Vec::new());
            }
            if self.caster.crop() != FULL && ui.button("Schermo intero").clicked() {
                self.set_crop(FULL);
            }
        });
        ui.add_space(4.0);
    }

    /// I disegni seguono l'inquadratura: con un altro ritaglio finirebbero nel posto sbagliato.
    fn set_crop(&mut self, crop: [f32; 4]) {
        self.caster.set_crop(crop);
        self.caster.set_shapes(Vec::new());
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let Some(r) = self.picture.show(ui, Sense::click_and_drag()) else {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        };
        let rect = r.rect;
        if self.tool != Tool::None {
            ui.ctx().set_cursor_icon(if r.hovered() { egui::CursorIcon::Crosshair } else { Default::default() });
        }
        if self.tool != Tool::None && r.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(rect.min);
            self.from = Some(super::shapes::relative(rect, origin));
        }
        let to = r.interact_pointer_pos().map(|p| super::shapes::relative(rect, p));
        super::shapes::paint(&ui.painter().with_clip_rect(rect), rect, &self.caster.shapes());
        super::wall::paint_pointers(ui, rect, &self.pointers);
        if let (Some(a), Some(b)) = (self.from, to) {
            self.drag(ui, rect, a, b, r.drag_stopped());
        }
        if r.drag_stopped() {
            self.from = None;
        }
        if self.tool == Tool::Draw(ShapeKind::Text) {
            if let (true, Some(at)) = (r.clicked(), to) {
                self.finish_text();
                self.typing = Some((at, String::new()));
            }
            self.type_text(ui, rect);
        }
    }

    fn drag(&mut self, ui: &egui::Ui, rect: Rect, a: [f32; 2], b: [f32; 2], done: bool) {
        let at = |p: [f32; 2]| rect.min + egui::vec2(p[0], p[1]) * rect.size();
        match self.tool {
            Tool::Crop => {
                let area = Rect::from_two_pos(at(a), at(b));
                let p = ui.painter();
                let shade = Color32::from_black_alpha(140);
                for r in [
                    Rect::from_min_max(rect.min, Pos2::new(rect.max.x, area.min.y)),
                    Rect::from_min_max(Pos2::new(rect.min.x, area.max.y), rect.max),
                    Rect::from_min_max(Pos2::new(rect.min.x, area.min.y), Pos2::new(area.min.x, area.max.y)),
                    Rect::from_min_max(Pos2::new(area.max.x, area.min.y), Pos2::new(rect.max.x, area.max.y)),
                ] {
                    p.rect_filled(r, 0, shade);
                }
                if done && area.width() > 20.0 && area.height() > 20.0 {
                    // L'anteprima può essere già ritagliata: il nuovo ritaglio vale dentro il vecchio.
                    let old = self.caster.crop();
                    self.set_crop([
                        old[0] + a[0].min(b[0]) * old[2],
                        old[1] + a[1].min(b[1]) * old[3],
                        (a[0] - b[0]).abs() * old[2],
                        (a[1] - b[1]).abs() * old[3],
                    ]);
                    self.tool = Tool::None;
                }
            }
            Tool::Draw(kind) if kind != ShapeKind::Text => {
                let shape = self.shape(kind, a, b, String::new());
                super::shapes::paint(&ui.painter().with_clip_rect(rect), rect, std::slice::from_ref(&shape));
                if done {
                    self.caster.remote().draw(|s| s.push(shape));
                }
            }
            _ => {}
        }
    }

    fn shape(&self, kind: ShapeKind, from: [f32; 2], to: [f32; 2], text: String) -> Shape {
        Shape { kind, from, to, color: self.color.to_srgba_unmultiplied(), text }
    }

    fn finish_text(&mut self) {
        if let Some((at, text)) = self.typing.take().filter(|t| !t.1.trim().is_empty()) {
            let shape = self.shape(ShapeKind::Text, at, at, text.trim().into());
            self.caster.remote().draw(|s| s.push(shape));
        }
    }

    fn type_text(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some((at, text)) = &mut self.typing else { return };
        let pos = rect.min + egui::vec2(at[0], at[1]) * rect.size();
        let area = Rect::from_center_size(pos, egui::vec2(240.0, 36.0)).translate(egui::Vec2::ZERO);
        let edit = egui::TextEdit::singleline(text).hint_text("Scrivi e premi Invio").char_limit(200);
        let r = ui.put(area, edit);
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            self.typing = None;
        } else if enter {
            self.finish_text();
        } else if !r.has_focus() {
            r.request_focus();
        }
    }
}
