//! Pezzi disegnati a mano: barra delle sezioni, iniziali, righe dell'elenco.

use super::*;
use egui::{pos2, vec2, Align2, FontId, Rect, Sense, Shape, Stroke, WidgetInfo};
use video::chat::Status;
use video::look::{self, Colors, Look, Part, Rgb, Tab, Theme};

pub fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn id() -> egui::Id {
    egui::Id::unique("aspetto")
}

pub fn look(ctx: &egui::Context) -> Look {
    ctx.data(|d| d.get_temp(id())).unwrap_or_default()
}

pub fn colors(ui: &egui::Ui) -> Colors {
    look(ui.ctx()).accent.colors(ui.visuals().dark_mode)
}

pub fn theme(ctx: &egui::Context, l: &Look) {
    ctx.data_mut(|d| d.insert_temp(id(), l.clone()));
    ctx.set_theme(match l.theme {
        Theme::System => egui::ThemePreference::System,
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    });
    ctx.set_zoom_factor(l.zoom.clamp(*Look::ZOOM.start(), *Look::ZOOM.end()) as f32 / 100.0);
    for (t, mut v, dark) in
        [(egui::Theme::Dark, egui::Visuals::dark(), true), (egui::Theme::Light, egui::Visuals::light(), false)]
    {
        let c = l.accent.colors(dark);
        v.panel_fill = rgb(c.back);
        v.extreme_bg_color = rgb(c.card);
        v.text_edit_bg_color = Some(v.panel_fill);
        v.hyperlink_color = rgb(c.accent);
        v.override_text_color = Some(rgb(c.text));
        v.weak_text_color = Some(rgb(c.soft));
        v.selection.bg_fill = v.hyperlink_color.gamma_multiply(0.35);
        v.selection.stroke.color = rgb(c.text);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = 8.into();
        }
        v.widgets.inactive.weak_bg_fill = rgb(c.card);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, rgb(c.line));
        ctx.set_visuals_of(t, v);
    }
    let (gap, pad, high) = match l.density {
        look::Density::Compact => (6.0, 4.0, 28.0),
        look::Density::Normal => (10.0, 8.0, 36.0),
        look::Density::Airy => (14.0, 10.0, 44.0),
    };
    ctx.all_styles_mut(|s| {
        use egui::{FontFamily::Proportional, TextStyle::*};
        s.text_styles.insert(Heading, FontId::new(22.0, Proportional));
        s.text_styles.insert(Body, FontId::new(15.0, Proportional));
        s.text_styles.insert(Button, FontId::new(15.0, Proportional));
        s.text_styles.insert(Small, FontId::new(13.0, Proportional));
        s.spacing.item_spacing = vec2(gap, gap);
        s.spacing.button_padding = vec2(14.0, pad);
        s.spacing.interact_size.y = high;
        s.spacing.combo_width = 260.0;
        s.spacing.slider_width = 200.0;
    });
}

/// Un comando col solo disegno: il nome lo dicono il suggerimento e i lettori di schermo.
pub fn tool(ui: &mut egui::Ui, i: look::Icon, name: &str, on: bool) -> egui::Response {
    tool_if(ui, true, i, name, on)
}

pub fn tool_if(ui: &mut egui::Ui, enabled: bool, i: look::Icon, name: &str, on: bool) -> egui::Response {
    let c = colors(ui);
    let side = ui.spacing().interact_size.y.min(34.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(side, side), sense);
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, name));
    let lit = enabled && (on || resp.hovered() || resp.has_focus());
    if lit {
        ui.painter().rect_filled(r, 6, rgb(c.accent).gamma_multiply(0.15));
    }
    let color = if lit { rgb(c.accent) } else { rgb(c.soft).gamma_multiply(if enabled { 1.0 } else { 0.45 }) };
    icon(ui.painter(), i.strokes(), Rect::from_center_size(r.center(), vec2(20.0, 20.0)), Stroke::new(1.6, color));
    resp.on_hover_text(name)
}

/// Un comando di chiamata: disegno sopra, nome sotto.
pub fn big(ui: &mut egui::Ui, i: look::Icon, name: &str, on: bool, red: bool) -> egui::Response {
    big_with(ui, i.strokes(), name, on, red)
}

pub fn big_with(ui: &mut egui::Ui, i: &[look::Stroke], name: &str, on: bool, red: bool) -> egui::Response {
    let c = colors(ui);
    let font = FontId::proportional(12.0);
    let ink = if red { Color32::WHITE } else { rgb(c.text) };
    let text = ui.fonts_mut(|f| f.layout_no_wrap(name.into(), font, ink));
    let (r, resp) = ui.allocate_exact_size(vec2(text.size().x.max(30.0) + 20.0, 46.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, on, name));
    let fill = match (red, on || resp.hovered() || resp.has_focus()) {
        (true, lit) => rgb(c.danger).gamma_multiply(if lit { 0.85 } else { 1.0 }),
        (_, true) => rgb(c.accent).gamma_multiply(0.15),
        _ => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(r, 8, fill);
    let at = Rect::from_center_size(pos2(r.center().x, r.top() + 15.0), vec2(20.0, 20.0));
    icon(ui.painter(), i, at, Stroke::new(1.6, ink));
    ui.painter().galley(pos2(r.center().x - text.size().x / 2.0, r.bottom() - 19.0), text, ink);
    resp
}

/// Una persona in chiamata: un bordo attorno a chi parla.
pub fn seat(ui: &mut egui::Ui, tag: &str, name: &str, talks: bool) {
    let c = colors(ui);
    let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    avatar(ui.painter(), r.center(), 24.0, tag, name, None, &c);
    if talks {
        ui.painter().circle_stroke(r.center(), 14.0, Stroke::new(2.0, rgb(c.accent)));
    }
}

/// Le sezioni: di lato, o in basso se la finestra è stretta.
pub fn rail(ui: &mut egui::Ui, now: Tab, unread: usize) -> Option<Tab> {
    let l = look(ui.ctx());
    let all: Vec<Tab> = Tab::ALL.into_iter().filter(|t| t.shown(&l)).collect();
    let low = ui.available_width() < 620.0;
    let names = l.shows(Part::Labels);
    let c = colors(ui);
    let frame = egui::Frame::new().fill(rgb(c.side)).inner_margin(4);
    let mut found = None;
    let mut draw = |ui: &mut egui::Ui, size: egui::Vec2| {
        for t in &all {
            if section(ui, *t, *t == now, if *t == Tab::Chat { unread } else { 0 }, names, size, &c) {
                found = Some(*t);
            }
        }
    };
    if low {
        egui::Panel::bottom("sezioni").show_separator_line(false).frame(frame).show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let w = ui.available_width() / all.len() as f32;
            ui.horizontal(|ui| draw(ui, vec2(w, 50.0)));
        });
    } else {
        egui::Panel::left("sezioni")
            .resizable(false)
            .show_separator_line(false)
            .exact_size(if names { 84.0 } else { 52.0 })
            .frame(frame)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let w = ui.available_width();
                draw(ui, vec2(w, if names { 56.0 } else { 46.0 }));
            });
    }
    found
}

fn section(ui: &mut egui::Ui, t: Tab, on: bool, n: usize, name: bool, size: egui::Vec2, c: &Colors) -> bool {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let label = if n > 0 { format!("{} ({n})", t.label()) } else { t.label().to_string() };
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, on, &label));
    let p = ui.painter();
    if on {
        p.rect_filled(r.shrink(2.0), 8, rgb(c.card));
        // Il segno di dove si è: di lato, o sopra quando la barra è in basso.
        let mark = match size.y < 55.0 && name {
            true => Rect::from_center_size(r.center_top() + vec2(0.0, 1.5), vec2(size.x * 0.4, 3.0)),
            false => Rect::from_center_size(r.left_center() + vec2(1.5, 0.0), vec2(3.0, size.y * 0.5)),
        };
        p.rect_filled(mark, 2, rgb(c.accent));
    }
    let color = if on || resp.hovered() || resp.has_focus() { rgb(c.accent) } else { rgb(c.soft) };
    let middle = pos2(r.center().x, if name { r.top() + 20.0 } else { r.center().y });
    icon(p, t.icon(), Rect::from_center_size(middle, vec2(22.0, 22.0)), Stroke::new(1.7, color));
    if name {
        // Sei sezioni ci stanno anche in 420 punti.
        let font = FontId::proportional(if size.x < 74.0 { 10.5 } else { 11.5 });
        p.text(pos2(r.center().x, r.bottom() - 5.0), Align2::CENTER_BOTTOM, t.label(), font, color);
    }
    if n > 0 {
        badge(p, middle + vec2(13.0, -9.0), n, c);
    }
    let resp = if name { resp } else { resp.on_hover_text(t.label()) };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn badge(p: &egui::Painter, at: egui::Pos2, n: usize, c: &Colors) {
    let text = if n > 99 { "99+".into() } else { n.to_string() };
    let w = 10.0 + 7.0 * text.len() as f32;
    p.rect_filled(Rect::from_center_size(at, vec2(w, 17.0)), 8, rgb(c.danger));
    p.text(at, Align2::CENTER_CENTER, text, FontId::proportional(11.5), Color32::WHITE);
}

pub fn icon(p: &egui::Painter, all: &[look::Stroke], r: Rect, s: Stroke) {
    let at = |(x, y): (f32, f32)| r.min + vec2(x, y) * (r.width() / 24.0);
    for i in all {
        match *i {
            look::Stroke::Line(l) => drop(p.add(Shape::line(l.iter().map(|p| at(*p)).collect(), s))),
            look::Stroke::Ring(x, y, n) => drop(p.circle_stroke(at((x, y)), n * r.width() / 24.0, s)),
        }
    }
}

/// Dove e come si trova una persona.
pub fn state_color(online: bool, s: Status) -> Color32 {
    match (online, s) {
        (false, _) => Color32::from_rgb(0x8a, 0x91, 0x9c),
        (_, Status::Free) => Color32::from_rgb(0x2e, 0xa0, 0x5a),
        (_, Status::Away) => Color32::from_rgb(0xd9, 0x9a, 0x1c),
        _ => Color32::from_rgb(0xd0, 0x3a, 0x30),
    }
}

/// Le iniziali in un tondo, con il pallino dello stato.
pub fn avatar(p: &egui::Painter, at: egui::Pos2, size: f32, tag: &str, name: &str, dot: Option<Color32>, c: &Colors) {
    p.circle_filled(at, size / 2.0, rgb(look::tint(tag)));
    p.text(at, Align2::CENTER_CENTER, look::initials(name), FontId::proportional(size * 0.4), Color32::WHITE);
    if let Some(d) = dot {
        let at = at + vec2(size * 0.35, size * 0.35);
        p.circle_filled(at, size * 0.19, rgb(c.card));
        p.circle_filled(at, size * 0.14, d);
    }
}

/// Una conversazione nell'elenco.
pub struct Row<'a> {
    pub tag: &'a str,
    pub name: &'a str,
    /// Seconda riga: l'ultimo messaggio, o cosa sta facendo.
    pub under: &'a str,
    /// Un messaggio lasciato a metà.
    pub draft: bool,
    /// Quando è arrivato l'ultimo.
    pub when: &'a str,
    pub unread: usize,
    /// Mi hanno nominato.
    pub called: bool,
    pub dot: Option<Color32>,
    pub sealed: bool,
    pub on: bool,
}

pub fn row(ui: &mut egui::Ui, w: &Row<'_>) -> bool {
    let (l, c) = (look(ui.ctx()), colors(ui));
    let faces = l.shows(Part::Avatars);
    let two = l.shows(Part::Previews) && !w.under.is_empty();
    let high = match l.density {
        look::Density::Compact => 32.0,
        look::Density::Normal => 48.0,
        look::Density::Airy => 58.0,
    } + if two && l.density == look::Density::Compact { 10.0 } else { 0.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::click());
    let label = if w.unread > 0 { format!("{} ({})", w.name, w.unread) } else { w.name.to_string() };
    resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, w.on, &label));
    if !ui.is_rect_visible(r) {
        return resp.clicked();
    }
    if w.on || resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 8, if w.on { rgb(c.card) } else { rgb(c.accent).gamma_multiply(0.08) });
    }
    let mut x = r.left() + 10.0;
    let face = (high * 0.7).min(36.0);
    if faces {
        avatar(ui.painter(), pos2(x + face / 2.0, r.center().y), face, w.tag, w.name, w.dot, &c);
        x += face + 10.0;
    } else if let Some(d) = w.dot {
        ui.painter().circle_filled(pos2(x + 4.0, r.center().y), 4.0, d);
        x += 16.0;
    }
    let mut right = r.right() - 10.0;
    if w.unread > 0 {
        badge(ui.painter(), pos2(right - 10.0, r.center().y), w.unread, &c);
        right -= 34.0;
    }
    if w.called {
        let at = pos2(right, r.center().y);
        ui.painter().text(at, Align2::RIGHT_CENTER, "@", FontId::proportional(16.0), rgb(c.accent));
        right -= 20.0;
    }
    if w.sealed {
        lock(ui.painter(), pos2(right - 6.0, r.center().y), rgb(c.soft));
        right -= 20.0;
    }
    let mut name_right = right;
    if !w.when.is_empty() {
        let at = pos2(right, if two { r.center().y - 9.0 } else { r.center().y });
        let t = ui.painter().text(at, Align2::RIGHT_CENTER, w.when, FontId::proportional(11.5), rgb(c.soft));
        name_right = t.left() - 6.0;
    }
    let line = |t: &str, size: f32, color: Color32, right: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(t.into(), FontId::proportional(size), color);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(20.0));
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let name = line(w.name, 15.0, rgb(c.text), name_right);
    let up = if two { name.size().y * 0.95 } else { name.size().y / 2.0 };
    ui.painter().galley(pos2(x, r.center().y - up), name, Color32::PLACEHOLDER);
    if two {
        let color = match (w.draft, w.unread > 0) {
            (true, _) => rgb(c.accent),
            (_, true) => rgb(c.text),
            _ => rgb(c.soft),
        };
        ui.painter().galley(pos2(x, r.center().y + 1.0), line(w.under, 13.0, color, right), Color32::PLACEHOLDER);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

pub fn lock(p: &egui::Painter, at: egui::Pos2, color: Color32) {
    let s = Stroke::new(1.5, color);
    p.rect_stroke(Rect::from_center_size(at + vec2(0.0, 2.5), vec2(10.0, 7.5)), 2, s, egui::StrokeKind::Middle);
    let arc = [(-3.0, -1.5), (-3.0, -4.0), (-1.5, -5.8), (1.5, -5.8), (3.0, -4.0), (3.0, -1.5)];
    p.add(Shape::line(arc.iter().map(|(x, y)| at + vec2(*x, *y)).collect(), s));
}
