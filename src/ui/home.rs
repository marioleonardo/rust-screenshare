use super::*;
use crate::receiver;
use egui::{ComboBox, DragValue, Slider, TextEdit};
use relay::client::percent_decode;
use video::Codec;

/// Accetta un indirizzo semplice o l'intero link copiato da chi trasmette.
pub fn parse_link(text: &str, room: &str, pin: &str) -> (String, String, String) {
    let (address, hash) = text.trim().split_once('#').unwrap_or((text.trim(), ""));
    let get = |k: &str| hash.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(percent_decode);
    let room = get("stanza").unwrap_or(room.into());
    (address.trim_end_matches('/').into(), room, get("pin").unwrap_or(pin.into()))
}

fn field(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    let l = ui.weak(label);
    add(ui).labelled_by(l.id);
}

impl App {
    pub(super) fn show_home(&mut self, ui: &mut egui::Ui, action: Option<Action>) {
        let ctx = ui.ctx().clone();
        if matches!(self.tab, Tab::Cast | Tab::Watch) {
            egui::Panel::bottom("avvio").show_separator_line(false).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_max_width(ui.available_width().min(560.0));
                    ui.add_space(6.0);
                    match self.tab {
                        Tab::Watch => self.watch_button(ui, &ctx),
                        _ => self.cast_button(ui, &ctx, action),
                    }
                    ui.add_space(10.0);
                });
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if self.tab == Tab::Chat {
                // La chat scorre per conto suo.
                ui.add_space(12.0);
                self.tabs(ui);
                return self.squad.chat(ui);
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let width = ui.available_width().min(560.0);
                ui.vertical_centered(|ui| {
                    ui.set_max_width(width);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.add_space(12.0);
                        self.tabs(ui);
                        card(ui).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match self.tab {
                                Tab::Team | Tab::Chat => self.squad.form(ui),
                                Tab::Agenda => self.squad.calendar(ui),
                                Tab::Cast => self.cast_form(ui, &ctx),
                                Tab::Watch => self.watch_form(ui, &ctx),
                                Tab::Shortcuts => self.settings.shortcuts.edit(ui, &mut self.editing),
                            }
                        });
                        ui.add_space(12.0);
                    });
                });
            });
        });
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.heading("Condivisione schermo");
        let unread = self.squad.unread();
        let chat = if unread > 0 { format!("Chat ({unread})") } else { "Chat".into() };
        ui.horizontal_wrapped(|ui| {
            for (t, name) in [
                (Tab::Team, "Team"),
                (Tab::Chat, &chat),
                (Tab::Agenda, "Calendario"),
                (Tab::Cast, "Trasmetti"),
                (Tab::Watch, "Guarda"),
                (Tab::Shortcuts, "Scorciatoie"),
            ] {
                if ui.selectable_label(self.tab == t, name).clicked() {
                    self.tab = t;
                    self.editing = None;
                }
            }
        });
        if let Some(n) = &self.notice {
            alert(ui, n);
        }
    }

    fn cast_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let what = ui.weak("Cosa mostrare");
        ui.horizontal(|ui| {
            let now = self.choices.get(self.choice).map_or("Cerco gli schermi…", |c| &c.label);
            ComboBox::from_id_salt("sorgente")
                .width((ui.available_width() - 110.0).max(160.0))
                .truncate()
                .selected_text(now)
                .show_ui(ui, |ui| {
                    for (i, c) in self.choices.iter().enumerate() {
                        ui.selectable_value(&mut self.choice, i, &c.label);
                    }
                })
                .response
                .labelled_by(what.id);
            if ui.add_enabled(self.scan.is_none(), egui::Button::new("Aggiorna")).clicked() {
                self.rescan(ctx);
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.settings.sound, "Audio del computer")
                .on_hover_text("Musica, video, avvisi: tutto quello che senti tu. La tua voce resta fuori.");
            if !self.cameras.is_empty() {
                camera_menu(ui, &self.cameras, &mut self.settings.camera);
            }
        });

        ui.weak("Ottimizza per");
        ui.horizontal_wrapped(|ui| {
            for p in Preset::ALL {
                let on = self.settings.params == p.params();
                if ui.selectable_label(on, p.label()).clicked() {
                    self.settings.params = p.params();
                }
            }
        });
        let p = &self.settings.params;
        let title = format!("Compressione: {}, {} fps", p.codec.label(), p.fps);
        egui::CollapsingHeader::new(title).id_salt("compressione").show(ui, |ui| self.params_form(ui));

        ui.weak("Dove");
        ui.horizontal(|ui| {
            let (online, s) = (self.squad.online(), &mut self.settings);
            let team = s.team && online;
            for (now, t, r, name) in [
                (team, true, s.remote, "Team"),
                (!team && !s.remote, false, false, "Rete locale"),
                (!team && s.remote, false, true, "Server"),
            ] {
                if (!t || online) && ui.selectable_label(now, name).clicked() {
                    (s.team, s.remote) = (t, r);
                }
            }
        });
        if self.to_team() {
            return self.squad.audience(ui);
        }
        if self.settings.remote {
            let s = &mut self.settings;
            field(ui, "Indirizzo del server", |ui| {
                ui.add(TextEdit::singleline(&mut s.server).hint_text("https://esempio.it").desired_width(f32::INFINITY))
            });
            field(ui, "Stanza", |ui| ui.add(TextEdit::singleline(&mut s.room).char_limit(64)));
            field(ui, "Chiave del server", |ui| {
                ui.add(TextEdit::singleline(&mut self.key).password(true).hint_text("Solo se richiesta"))
            });
        }
        field(ui, "PIN per chi guarda", |ui| ui.add(TextEdit::singleline(&mut self.pin).char_limit(64)));
    }

    fn cast_button(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, action: Option<Action>) {
        let room_ok = self.settings.room.trim().chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !self.settings.room.trim().is_empty();
        let problem = if self.choices.is_empty() || self.squad.asking() {
            Some("")
        } else if self.to_team() {
            None
        } else if self.pin.trim().is_empty() {
            Some("Scegli un PIN: senza, chiunque in rete potrebbe guardare.")
        } else if self.settings.remote && self.settings.server.trim().is_empty() {
            Some("Scrivi l'indirizzo del server.")
        } else if self.settings.remote && !room_ok {
            Some("Il nome della stanza può avere solo lettere, numeri, - e _.")
        } else {
            None
        };
        if let Some(p) = problem.filter(|p| !p.is_empty()) {
            ui.weak(p);
        }
        let clicked = big(ui, problem.is_none(), "Inizia a trasmettere");
        if clicked || problem.is_none() && action == Some(Action::Start) {
            self.start_cast(ctx);
        }
    }

    fn params_form(&mut self, ui: &mut egui::Ui) {
        let p = &mut self.settings.params;
        egui::Grid::new("parametri").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            let l = ui.label("Modulo");
            ComboBox::from_id_salt("modulo")
                .selected_text(p.codec.label())
                .show_ui(ui, |ui| {
                    for c in Codec::ALL {
                        let missing = c == Codec::Ffmpeg && self.ffmpeg.get().is_none_or(|f| f.is_empty());
                        ui.add_enabled_ui(!missing, |ui| {
                            ui.selectable_value(&mut p.codec, c, c.label())
                                .on_hover_text(c.hint())
                                .on_disabled_hover_text("FFmpeg non trovato, o nessun encoder utilizzabile");
                        });
                    }
                })
                .response
                .labelled_by(l.id);
            ui.end_row();
            let row = |ui: &mut egui::Ui, name: &str, w: &mut dyn FnMut(&mut egui::Ui) -> egui::Response| {
                let l = ui.label(name);
                w(ui).labelled_by(l.id);
                ui.end_row();
            };
            row(ui, "Fotogrammi al secondo", &mut |ui| ui.add(Slider::new(&mut p.fps, 1..=60)));
            if p.codec.uses_bitrate() {
                row(ui, "Banda", &mut |ui| {
                    ui.add(Slider::new(&mut p.bitrate_kbps, 200..=30_000).logarithmic(true).suffix(" kbps"))
                });
                row(ui, "Immagine completa ogni", &mut |ui| {
                    ui.add(DragValue::new(&mut p.keyframe_secs).range(1..=60).suffix(" s"))
                });
            }
            if p.codec.uses_quality() {
                let name = if p.codec == Codec::Tiles { "Qualità delle foto" } else { "Qualità" };
                row(ui, name, &mut |ui| ui.add(Slider::new(&mut p.quality, 10..=100)));
            }
            if p.codec == Codec::Tiles {
                row(ui, "Risparmia banda", &mut |ui| ui.checkbox(&mut p.compact, "usa un po' più di CPU"));
            }
            if p.codec == Codec::H264 {
                row(ui, "Thread (0 = automatico)", &mut |ui| ui.add(DragValue::new(&mut p.threads).range(0..=16)));
            }
            if p.codec == Codec::Ffmpeg {
                let l = ui.label("Encoder");
                let auto = "Automatico";
                let now = if p.ffmpeg_encoder.is_empty() { auto } else { &p.ffmpeg_encoder };
                ComboBox::from_id_salt("encoder")
                    .selected_text(now.to_string())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut p.ffmpeg_encoder, String::new(), auto);
                        for e in self.ffmpeg.get().into_iter().flatten() {
                            ui.selectable_value(&mut p.ffmpeg_encoder, e.to_string(), *e);
                        }
                    })
                    .response
                    .labelled_by(l.id);
                ui.end_row();
            }
            let l = ui.label("Risoluzione");
            let name = |h: u32| if h == 0 { "Originale".to_string() } else { format!("al massimo {h}p") };
            ComboBox::from_id_salt("altezza")
                .selected_text(name(p.max_height))
                .show_ui(ui, |ui| {
                    for h in [0, 2160, 1440, 1080, 720, 480] {
                        ui.selectable_value(&mut p.max_height, h, name(h));
                    }
                })
                .response
                .labelled_by(l.id);
            ui.end_row();
        });
        ui.weak(p.codec.hint());
    }

    fn watch_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let s = &mut self.settings;
        let mut enter = false;
        let mut line = |ui: &mut egui::Ui, e: TextEdit<'_>| {
            let r = ui.add(e.desired_width(f32::INFINITY));
            enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            r
        };
        field(ui, "Indirizzo o link", |ui| {
            line(ui, TextEdit::singleline(&mut s.watch_address).hint_text("192.168.1.20"))
        });
        let (_, _, pin) = parse_link(&s.watch_address, "", "");
        // Il link contiene già tutto il resto.
        if pin.is_empty() {
            field(ui, "PIN", |ui| line(ui, TextEdit::singleline(&mut self.watch_pin).char_limit(64)));
            field(ui, "Stanza", |ui| line(ui, TextEdit::singleline(&mut s.watch_room).char_limit(64)));
        }
        if enter && !self.settings.watch_address.trim().is_empty() {
            self.start_watch(ctx);
        }
    }

    fn watch_button(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if big(ui, !self.settings.watch_address.trim().is_empty(), "Entra") {
            self.start_watch(ctx);
        }
    }
}

/// Vero se è stata cambiata.
pub(super) fn camera_menu(ui: &mut egui::Ui, all: &[(String, String)], now: &mut Option<String>) -> bool {
    let before = now.clone();
    let name = now.as_ref().and_then(|n| all.iter().find(|c| c.0 == *n)).map_or("Webcam spenta", |c| &c.1);
    ComboBox::from_id_salt("webcam").selected_text(name).show_ui(ui, |ui| {
        ui.selectable_value(now, None, "Webcam spenta");
        for (id, name) in all {
            ui.selectable_value(now, Some(id.clone()), name);
        }
    });
    *now != before
}

fn big(ui: &mut egui::Ui, enabled: bool, text: &str) -> bool {
    let b = primary(ui, text);
    let size = egui::vec2(ui.available_width(), 44.0);
    ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, b)).inner.clicked()
}

pub(super) fn watch_error(p: &receiver::Phase) -> Option<String> {
    match p {
        receiver::Phase::Failed(e) => Some(format!("Impossibile guardare: {e}.")),
        receiver::Phase::Ended => Some("La trasmissione è finita.".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_link;

    #[test]
    fn link_e_indirizzi() {
        let t = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(parse_link(" 10.0.0.2 ", "schermo", "1"), t("10.0.0.2", "schermo", "1"));
        let link = relay::client::page_url("10.0.0.2", "sala-1", "42");
        assert_eq!(link, "http://10.0.0.2:7878/#stanza=sala-1&pin=42");
        assert_eq!(parse_link(&link, "x", "y"), t("http://10.0.0.2:7878", "sala-1", "42"));
        let odd = relay::client::page_url("10.0.0.2", "a", "è & #1%");
        assert_eq!(parse_link(&odd, "", "").2, "è & #1%");
        assert_eq!(parse_link("h#pin=100%", "", "").2, "100%");
        assert_eq!(relay::client::page_url("https://esempio.it/", "a", "b"), "https://esempio.it/#stanza=a&pin=b");
    }
}
