use super::*;
use crate::receiver::Phase;
use video::proto::State;

/// Perché l'immagine manca o è ferma, scritto sopra.
pub fn message(ui: &egui::Ui, s: &crate::receiver::Status, empty: bool) {
    let message = match (&s.phase, s.state) {
        (Phase::Connecting, _) => "Collegamento…",
        (Phase::Retrying, _) => "Connessione persa, riprovo…",
        (_, State::Paused) => "In pausa",
        (_, State::Blank) => "Schermo oscurato da chi trasmette",
        _ if empty => "In attesa dell'immagine…",
        _ => return,
    };
    let at = ui.max_rect().center();
    let text = ui.painter().layout_no_wrap(message.into(), egui::FontId::proportional(18.0), Color32::WHITE);
    let r = egui::Rect::from_center_size(at, text.size());
    ui.painter().rect_filled(r.expand2(egui::vec2(16.0, 10.0)), 8, Color32::from_black_alpha(190));
    ui.painter().galley(r.min, text, Color32::WHITE);
}

pub struct View {
    receiver: Receiver,
    picture: Picture,
    full: bool,
    real_size: bool,
}

impl View {
    pub fn new(receiver: Receiver) -> Self {
        Self { receiver, picture: Picture::default(), full: false, real_size: false }
    }

    /// Some quando si torna alla pagina iniziale, con un eventuale messaggio.
    pub fn show(&mut self, ui: &mut egui::Ui, action: Option<Action>) -> Option<Option<String>> {
        let ctx = ui.ctx().clone();
        let s = self.receiver.status();
        if let Some(e) = super::home::watch_error(&s.phase) {
            self.set_full(&ctx, false);
            return Some(Some(e));
        }
        self.picture.update(&ctx, &s.frame, s.version);
        let (esc, f11) = ctx.input(|i| (i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::F11)));
        if f11 || esc && self.full {
            self.set_full(&ctx, !self.full);
        }
        let mut leave = action == Some(Action::Stop);
        if !self.full {
            egui::Panel::bottom("barra").show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let on = s.recording.is_some();
                    let ready = s.version > 0;
                    if ui
                        .add_enabled(
                            ready,
                            egui::Button::selectable(on, if on { "Ferma registrazione" } else { "Registra" }),
                        )
                        .clicked()
                    {
                        self.receiver.record(!on);
                    }
                    if s.sound {
                        let mut on = self.receiver.listening();
                        if ui.toggle_value(&mut on, "Audio").clicked() {
                            self.receiver.listen(on);
                        }
                    }
                    ui.toggle_value(&mut self.real_size, "Dimensione reale");
                    if ui.button("Schermo intero").on_hover_text("F11").clicked() {
                        self.set_full(&ctx, true);
                    }
                    leave |= ui.add(danger("Esci")).clicked();
                    if let Some(c) = s.codec {
                        ui.weak(format!(
                            "{} · {}×{} · {:.0} fps · {:.2} Mbps",
                            c.label(),
                            s.frame.width,
                            s.frame.height,
                            s.rates.fps,
                            s.rates.mbps
                        ));
                        if let Some((k, rtt)) = s.direct {
                            ui.weak(format!("diretto: {k}, {:.0} ms", rtt.as_secs_f32() * 1000.0))
                                .on_hover_text("Siete in due: il video non passa dal server.");
                        }
                    }
                });
                if let Some(n) = &s.notice {
                    ui.label(n);
                }
                ui.add_space(6.0);
            });
        }
        let back = egui::Frame::new().fill(Color32::BLACK);
        egui::CentralPanel::default().frame(back).show(ui, |ui| {
            let shown = if self.real_size && !self.full {
                egui::ScrollArea::both()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        let t = self.picture.texture.as_ref()?;
                        Some(ui.image((t.id(), t.resolution_vec2() / ui.ctx().pixels_per_point())))
                    })
                    .inner
            } else {
                self.picture.show(ui, egui::Sense::click())
            };
            if let Some(r) = &shown {
                super::shapes::paint(&ui.painter().with_clip_rect(r.rect), r.rect, &s.shapes);
                if r.double_clicked() {
                    self.set_full(&ctx, !self.full);
                }
            }
            message(ui, &s, shown.is_none());
        });
        if leave {
            self.set_full(&ctx, false);
            return Some(None);
        }
        None
    }

    fn set_full(&mut self, ctx: &egui::Context, on: bool) {
        if on != self.full {
            self.full = on;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
    }
}
