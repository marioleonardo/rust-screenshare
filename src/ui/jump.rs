//! Ctrl+K: persone, gruppi, messaggi e sezioni in un campo solo. E la barra in alto che lo apre.

use super::parts;
use super::*;
use egui::{vec2, Key, Modifiers};
use video::chat::{is_group, EVERYONE};
use video::look::{rank, Icon};

#[derive(Default)]
pub struct Jump {
    query: Option<String>,
    at: usize,
}

pub enum To {
    Tab(Tab),
    Talk(String),
    Message(String, String),
}

struct Place {
    name: String,
    kind: String,
    to: To,
}

impl Jump {
    /// La barra in alto: al centro la ricerca, a destra la propria faccia.
    pub fn bar(&mut self, ui: &mut egui::Ui, squad: &team::Squad) -> Option<To> {
        let c = parts::colors(ui);
        let mut to = None;
        let frame = egui::Frame::new().fill(parts::rgb(c.side)).inner_margin(egui::Margin::symmetric(12, 7));
        egui::Panel::top("in-alto").show_separator_line(false).frame(frame).show(ui, |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), egui::Sense::hover());
            let wide = r.width() > 560.0;
            if wide {
                let font = egui::FontId::proportional(15.0);
                ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, "Rustrovo", font, parts::rgb(c.text));
            }
            let w = if wide { (r.width() - 240.0).min(460.0) } else { r.width() - 44.0 };
            let middle = if wide { r.center() } else { egui::pos2(r.left() + w / 2.0, r.center().y) };
            let area = egui::Rect::from_center_size(middle, vec2(w, 32.0));
            let b = ui.interact(area, ui.scope_id().with("cerca"), egui::Sense::click());
            b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Cerca o vai a…"));
            let edge = if b.hovered() || b.has_focus() { parts::rgb(c.accent) } else { Color32::TRANSPARENT };
            ui.painter().rect(area, 8, parts::rgb(c.card), egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            let soft = parts::rgb(c.soft);
            let glass = egui::Rect::from_center_size(area.left_center() + vec2(18.0, 0.0), vec2(16.0, 16.0));
            parts::icon(ui.painter(), Icon::Search.strokes(), glass, egui::Stroke::new(1.5, soft));
            let small = egui::FontId::proportional(14.0);
            let at = area.left_center() + vec2(34.0, 0.0);
            ui.painter().text(at, egui::Align2::LEFT_CENTER, "Cerca o vai a…", small.clone(), soft);
            if wide {
                let keys = ui.ctx().format_shortcut(&egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::K));
                let at = area.right_center() - vec2(10.0, 0.0);
                ui.painter().text(at, egui::Align2::RIGHT_CENTER, keys, small, soft);
            }
            if b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.query = Some(String::new());
            }
            let Some(s) = squad.lobby.as_ref().map(|l| l.state()) else { return };
            let Some(me) = &s.me else { return };
            let area = egui::Rect::from_center_size(r.right_center() - vec2(16.0, 0.0), vec2(32.0, 32.0));
            let b = ui.interact(area, ui.scope_id().with("io"), egui::Sense::click());
            b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Il tuo profilo"));
            let state = s.card(&me.tag).map_or(video::chat::Status::Free, |c| c.status);
            let dot = Some(parts::state_color(squad.online(), state));
            parts::avatar(ui.painter(), area.center(), 30.0, &me.tag, &me.name, dot, &c);
            if b.on_hover_text(format!("{}: {}", me.name, state.label())).clicked() {
                to = Some(To::Tab(Tab::Settings));
            }
        });
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.query = Some(String::new());
        }
        self.window(ui.ctx(), squad).or(to)
    }

    fn places(&self, q: &str, look: &video::look::Look, squad: &team::Squad) -> Vec<Place> {
        let mut all: Vec<(usize, Place)> = Vec::new();
        let mut add = |name: &str, kind: &str, to: To| {
            if let Some(r) = rank(q, name) {
                all.push((r, Place { name: name.into(), kind: kind.into(), to }));
            }
        };
        let state = squad.lobby.as_ref().map(|l| l.state()).unwrap_or_default();
        if let Some(me) = &state.me {
            for c in state.contacts.iter().filter(|c| c.tag != me.tag) {
                add(&c.name, "Persona", To::Talk(c.tag.clone()));
            }
            for g in &state.office.groups {
                add(&g.name, "Gruppo", To::Talk(g.id.clone()));
            }
            add("Tutto il team", "Canale", To::Talk(EVERYONE.into()));
        }
        for t in Tab::ALL.into_iter().filter(|t| t.shown(look)) {
            add(t.label(), "Sezione", To::Tab(t));
        }
        all.sort_by_key(|a| a.0);
        let mut all: Vec<Place> = all.into_iter().map(|a| a.1).take(8).collect();
        let q = q.trim().to_lowercase();
        if let Some(l) = squad.lobby.as_ref().filter(|_| q.chars().count() > 1) {
            let name = |w: &str| match w {
                EVERYONE => "Tutto il team".into(),
                w if is_group(w) => {
                    state.office.groups.iter().find(|g| g.id == w).map_or("Gruppo di prima".into(), |g| g.name.clone())
                }
                w => state.contacts.iter().find(|c| c.tag == w).map_or("Persona".into(), |c| c.name.clone()),
            };
            let found = l.book(|b| {
                let all = b.threads().iter().flat_map(|(w, t)| t.messages.iter().map(move |m| (w, m)));
                let mut all: Vec<_> = all.filter(|(_, m)| m.has(&q)).collect();
                all.sort_by_key(|(_, m)| std::cmp::Reverse(m.at));
                let place = |(w, m): &(&String, &crate::chat::Message)| Place {
                    name: m.preview(),
                    kind: format!("Messaggio, {}", name(w)),
                    to: To::Message(w.to_string(), m.id.clone()),
                };
                all.iter().take(6).map(place).collect::<Vec<_>>()
            });
            all.extend(found.unwrap_or_default());
        }
        all
    }

    fn window(&mut self, ctx: &egui::Context, squad: &team::Squad) -> Option<To> {
        let mut q = self.query.clone()?;
        let look = parts::look(ctx);
        let (down, up, enter) = ctx.input_mut(|i| {
            let mut key = |k| i.consume_key(Modifiers::NONE, k);
            (key(Key::ArrowDown), key(Key::ArrowUp), key(Key::Enter))
        });
        let mut to = None;
        let id = egui::Id::unique("vai");
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, [0.0, 60.0]);
        let r = egui::Modal::new(id).area(area).show(ctx, |ui| {
            ui.set_width(520.0f32.min(ui.ctx().content_rect().width() - 40.0));
            let hint = egui::TextEdit::singleline(&mut q).hint_text("Persone, gruppi, messaggi, sezioni");
            let field = ui.add(hint.desired_width(f32::INFINITY));
            field.request_focus();
            if field.changed() {
                self.at = 0;
            }
            let all = self.places(&q, &look, squad);
            self.at = (self.at + down as usize).saturating_sub(up as usize).min(all.len().saturating_sub(1));
            if all.is_empty() {
                ui.weak("Niente con questo nome.");
            }
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for (i, p) in all.into_iter().enumerate() {
                    let on = i == self.at;
                    let line = egui::Button::selectable(on, p.name).truncate().right_text(RichText::new(p.kind).weak());
                    let r = ui.add_sized([ui.available_width(), 36.0], line);
                    if on && (up || down) {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() || on && enter {
                        to = Some(p.to);
                    }
                }
            });
        });
        self.query = Some(q);
        if r.should_close() || to.is_some() {
            (self.query, self.at) = (None, 0);
        }
        to
    }
}
