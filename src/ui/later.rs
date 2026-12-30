//! Messaggi che partono più tardi e promemoria.

use super::kit::{button, does, primary, row, strong, weak};
use super::talk::local;
use super::*;
use crate::team::State;
use gpui_kit::component::{Disableable, Sizable};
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

impl App {
    /// La scelta di quando mandare quello che si è scritto.
    pub(super) fn when_form(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let (day, hour, minute) = (self.talk.later.day, self.talk.later.hour, self.talk.later.minute);
        let mut form = kit::column().gap_2().child(strong("Manda più tardi"));
        let send = |a: &mut App, t: u64, cx: &Gpui| {
            a.open = None;
            a.send_draft(Some(t), cx);
        };
        for (name, t) in soon() {
            form = form.child(button(name).small().on_click(does(cx, move |a, _, cx| send(a, t, cx))));
        }
        let step = |n: i64| {
            move |a: &mut App, _: &mut Window, _: &mut Cx| {
                let day = a.talk.later.day.checked_add(n.days()).unwrap_or(a.talk.later.day);
                a.talk.later.day = day.max(ZonedDateTime::now().date());
            }
        };
        let before = kit::tool("chevron-left", "Giorno prima", false, cx).on_click(does(cx, step(-1)));
        let after = kit::tool("chevron-right", "Giorno dopo", false, cx).on_click(does(cx, step(1)));
        let h = self.number("ora", "Ora", hour as u32, 0..=23, w, cx, |a, v| a.talk.later.hour = v as i8);
        let m = self.number("minuti", "Minuti", minute as u32, 0..=59, w, cx, |a, v| a.talk.later.minute = v as i8);
        let t = at(&ZonedDateTime::now(), day, hour, minute).filter(|t| *t > crate::chat::now());
        let ok = primary("Programma").disabled(t.is_none()).on_click(does(cx, move |a, _, cx| {
            if let Some(t) = t {
                send(a, t, cx);
            }
        }));
        form.child(kit::line(cx))
            .child(row().child(before).child(say(super::agenda::long(day))).child(after))
            .child(row().child(say("alle")).child(h).child(say(":")).child(m).child(ok))
    }

    /// Quelli già programmati in questa conversazione.
    pub(super) fn waiting(&mut self, s: &State, with: &str, cx: &mut Cx) -> Vec<Div> {
        let mut all: Vec<_> = s.later.iter().filter(|m| m.to == with).collect();
        all.sort_by_key(|m| m.at);
        let one = |m: &&video::chat::Said| {
            let id = m.id.clone();
            let stop = button("Annulla").small().tooltip("Non lo mando più").on_click(does(cx, move |a, _, _| {
                a.with(|l| l.ask(Ask::NotLater { id: id.clone() }));
            }));
            let text = self.with(|l| l.book(|b| b.ring.unwrap(m).ok().and_then(|b| b.words()))).flatten().flatten();
            let text = format!("Parte {}: {}", when(m.at), text.unwrap_or("messaggio cifrato".into()));
            div().flex().items_center().gap_2().child(stop).child(weak(text, cx).truncate())
        };
        let mut lines: Vec<Div> = all.iter().take(5).map(one).collect();
        if all.len() > 5 {
            lines.push(div().child(weak(format!("e altri {}", all.len() - 5), cx)));
        }
        lines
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
