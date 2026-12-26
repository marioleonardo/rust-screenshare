//! Messaggi che partono più tardi e promemoria.

use super::talk::local;
use super::*;
use crate::team::State;
use egui::DragValue;
use jiff::civil::{Date, Weekday};
use jiff::{ToSpan, ZonedDateTime};
use video::team::Ask;

fn at(t: &ZonedDateTime, d: Date, hour: i8, minute: i8) -> Option<u64> {
    let t = t.with().date(d).hour(hour).minute(minute).second(0).subsec_nanosecond(0).build().ok()?;
    Some(t.timestamp().as_millisecond().max(0) as u64)
}

/// I momenti più comodi, dal più vicino.
pub fn soon() -> Vec<(String, u64)> {
    from(&ZonedDateTime::now())
}

fn from(now: &ZonedDateTime) -> Vec<(String, u64)> {
    let ms = now.timestamp().as_millisecond().max(0) as u64;
    let mut all = vec![("Tra 20 minuti".to_string(), ms + 1_200_000), ("Tra un'ora".into(), ms + 3_600_000)];
    let today = now.date();
    if now.hour() < 17 {
        all.extend(at(now, today, 18, 0).map(|t| ("Stasera alle 18".into(), t)));
    }
    let next = today.tomorrow().unwrap_or(today);
    all.extend(at(now, next, 9, 0).map(|t| ("Domani alle 9".into(), t)));
    if let Ok(monday) = today.nth_weekday(1, Weekday::Monday) {
        if monday != next {
            all.extend(at(now, monday, 9, 0).map(|t| ("Lunedì alle 9".into(), t)));
        }
    }
    all
}

pub fn when(ms: u64) -> String {
    let (t, today) = (local(ms), ZonedDateTime::now().date());
    let day = match (t.date() - today).get_days() {
        0 => "oggi".into(),
        1 => "domani".into(),
        _ => super::agenda::long(t.date()),
    };
    format!("{day} alle {}", t.strftime("%H:%M"))
}

/// Un giorno e un'ora a scelta.
pub struct When {
    day: Date,
    hour: i8,
    minute: i8,
}

impl Default for When {
    fn default() -> Self {
        When { day: ZonedDateTime::now().date().tomorrow().unwrap_or_default(), hour: 9, minute: 0 }
    }
}

impl When {
    pub fn pick(&mut self, ui: &mut egui::Ui) -> Option<u64> {
        ui.set_width(250.0);
        let mut found = None;
        ui.strong("Manda più tardi");
        for (name, t) in soon() {
            if ui.button(name).clicked() {
                found = Some(t);
            }
        }
        ui.separator();
        let now = ZonedDateTime::now();
        ui.horizontal(|ui| {
            if ui.button("<").on_hover_text("Giorno prima").clicked() && self.day > now.date() {
                self.day = self.day.checked_sub(1.day()).unwrap_or(self.day);
            }
            ui.label(super::agenda::long(self.day));
            if ui.button(">").on_hover_text("Giorno dopo").clicked() {
                self.day = self.day.checked_add(1.day()).unwrap_or(self.day);
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label("alle");
            ui.add(DragValue::new(&mut self.hour).range(0..=23)).labelled_by(label.id);
            let sep = ui.label(":").on_hover_text("Minuti");
            ui.add(DragValue::new(&mut self.minute).range(0..=59).custom_formatter(|n, _| format!("{n:02}")))
                .labelled_by(sep.id);
            let t = at(&now, self.day, self.hour, self.minute).filter(|t| *t > crate::chat::now());
            if ui.add_enabled(t.is_some(), primary(ui, "Programma")).clicked() {
                found = t;
            }
        });
        if found.is_some() {
            ui.close();
        }
        found
    }
}

/// Quelli già programmati in questa conversazione.
pub fn list(ui: &mut egui::Ui, l: &Lobby, s: &State, with: &str) {
    let mut all: Vec<_> = s.later.iter().filter(|m| m.to == with).collect();
    if all.is_empty() {
        return;
    }
    all.sort_by_key(|m| m.at);
    for m in all.iter().take(5) {
        ui.horizontal(|ui| {
            if ui.button("Annulla").on_hover_text("Non lo mando più").clicked() {
                l.ask(Ask::NotLater { id: m.id.clone() });
            }
            let text = l.book(|b| b.ring.unwrap(m).ok().and_then(|b| b.words())).flatten();
            let text = format!("Parte {}: {}", when(m.at), text.unwrap_or("messaggio cifrato".into()));
            ui.add(egui::Label::new(RichText::new(text).weak()).truncate());
        });
    }
    if all.len() > 5 {
        ui.weak(format!("e altri {}", all.len() - 5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn momenti_comodi_e_sempre_dopo() {
        for (t, n) in [("2026-12-25T10:30[Europe/Rome]", 5), ("2026-12-27T22:00[Europe/Rome]", 3)] {
            let t: ZonedDateTime = t.parse().unwrap();
            let all = from(&t);
            assert_eq!(all.len(), n, "{all:?}");
            assert!(all.windows(2).all(|w| w[0].1 < w[1].1), "{all:?}");
            assert!(all[0].1 > t.timestamp().as_millisecond() as u64);
        }
    }
}
