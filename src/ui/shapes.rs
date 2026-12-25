use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2};
use video::proto::{Shape, ShapeKind};

pub fn color(s: &Shape) -> Color32 {
    let [r, g, b, a] = s.color;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Stesse proporzioni della versione web, così tutti vedono lo stesso disegno.
/// Il contorno scuro li tiene leggibili su qualunque sfondo.
pub fn paint(painter: &Painter, rect: Rect, shapes: &[Shape]) {
    let h = rect.height();
    let at = |p: [f32; 2]| rect.min + Vec2::new(p[0], p[1]) * rect.size();
    let thick = (h / 300.0).max(2.0);
    let halo = Color32::from_black_alpha(170);
    for s in shapes {
        let (from, to, c) = (at(s.from), at(s.to), color(s));
        if s.kind == ShapeKind::Text {
            let text = painter.layout_no_wrap(s.text.clone(), font(h), c);
            let r = Align2::CENTER_CENTER.anchor_size(from, text.size());
            painter.rect_filled(r.expand(4.0), 4, halo);
            painter.galley(r.min, text, c);
            continue;
        }
        for stroke in [Stroke::new(thick + 3.0, halo), Stroke::new(thick, c)] {
            if s.kind == ShapeKind::Circle {
                painter.circle_stroke(from, from.distance(to), stroke);
                continue;
            }
            painter.line_segment([from, to], stroke);
            if s.kind == ShapeKind::Arrow {
                let angle = (to - from).angle();
                for turn in [2.6, -2.6] {
                    painter.line_segment([to, to + Vec2::angled(angle + turn) * (h / 45.0).max(10.0)], stroke);
                }
            }
        }
    }
}

pub fn font(h: f32) -> FontId {
    FontId::proportional((h / 40.0).max(14.0))
}

pub fn relative(rect: Rect, p: Pos2) -> [f32; 2] {
    let v = (p - rect.min) / rect.size();
    [v.x.clamp(0.0, 1.0), v.y.clamp(0.0, 1.0)]
}
