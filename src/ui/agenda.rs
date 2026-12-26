//! Il calendario delle riunioni.

use super::talk::local;
use super::*;
use crate::team::{Phase, State};
use egui::{DragValue, TextEdit};
use jiff::civil::Date;
use jiff::{ToSpan, ZonedDateTime};
use video::chat::{Every, Meeting};
use video::team::Ask;

const MONTHS: [&str; 12] = [
    "gennaio",
    "febbraio",
    "marzo",
    "aprile",
    "maggio",
    "giugno",
    "luglio",
    "agosto",
    "settembre",
    "ottobre",
    "novembre",
    "dicembre",
];
const DAYS: [&str; 7] = ["lun", "mar", "mer", "gio", "ven", "sab", "dom"];

pub struct Agenda {
    day: Date,
    /// Un giorno qualsiasi del mese mostrato.
    month: Date,
    form: Option<Form>,
    note: Option<(String, bool)>,
    /// Riunione che si sta per annullare.
    cancel: Option<String>,
}

struct Form {
    m: Meeting,
    hour: i8,
    minute: i8,
    emails: String,
    link: bool,
}

fn begin(m: &Meeting) -> ZonedDateTime {
    local(m.start * 1000)
}

pub fn long(d: Date) -> String {
    let w = d.weekday().to_monday_zero_offset() as usize;
    format!("{} {} {} {}", DAYS[w], d.day(), MONTHS[d.month() as usize - 1], d.year())
}

/// Le settimane di un mese, da lunedì a domenica.
fn weeks(month: Date) -> Vec<[Date; 7]> {
    let first = month.first_of_month();
    let back = first.weekday().to_monday_zero_offset() as i64;
    let start = first.checked_sub(back.days()).unwrap_or(first);
    let rows = (back + month.days_in_month() as i64 + 6) / 7;
    let day = |n: i64| start.checked_add(n.days()).unwrap_or(start);
    (0..rows).map(|r| std::array::from_fn(|c| day(r * 7 + c as i64))).collect()
}

impl Default for Agenda {
    fn default() -> Self {
        let day = ZonedDateTime::now().date();
        Agenda { day, month: day, form: None, note: None, cancel: None }
    }
}

impl Agenda {
    pub fn show(&mut self, ui: &mut egui::Ui, l: &Lobby) {
        if let Some((text, ok)) = l.take(|s| &mut s.planned) {
            if ok {
                self.form = None;
            }
            self.note = Some((text, ok));
        }
        match &self.note {
            Some((t, true)) => drop(ui.label(t)),
            Some((t, false)) => alert(ui, t),
            None => {}
        }
        let s = l.state();
        if s.phase != Phase::Online {
            ui.label("Il calendario torna appena c'è il collegamento.");
            return;
        }
        if self.form.is_some() {
            return self.edit(ui, l, &s);
        }
        self.grid(ui, &s.meetings);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(long(self.day));
            if ui.add(primary(ui, "Nuova riunione")).clicked() {
                let next = (ZonedDateTime::now().hour() + 1) % 24;
                let m = Meeting { minutes: 30, ..Meeting::default() };
                self.form = Some(Form { m, hour: next, minute: 0, emails: String::new(), link: false });
                self.note = None;
            }
        });
        let today: Vec<&Meeting> = s.meetings.iter().filter(|m| begin(m).date() == self.day).collect();
        if today.is_empty() {
            ui.weak("Nessuna riunione in questo giorno.");
        }
        for m in today {
            self.meeting(ui, l, &s, m);
        }
    }

    fn grid(&mut self, ui: &mut egui::Ui, all: &[Meeting]) {
        ui.horizontal(|ui| {
            let step = |d: Date, n: i64| d.first_of_month().checked_add(n.months()).unwrap_or(d);
            if ui.button("<").on_hover_text("Mese prima").clicked() {
                self.month = step(self.month, -1);
            }
            if ui.button(">").on_hover_text("Mese dopo").clicked() {
                self.month = step(self.month, 1);
            }
            ui.strong(format!("{} {}", MONTHS[self.month.month() as usize - 1], self.month.year()));
            if ui.button("Oggi").clicked() {
                self.day = ZonedDateTime::now().date();
                self.month = self.day;
            }
        });
        let busy: Vec<Date> = all.iter().map(|m| begin(m).date()).collect();
        let today = ZonedDateTime::now().date();
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        let width = ((ui.available_width() - 24.0) / 7.0).floor();
        ui.horizontal(|ui| {
            DAYS.iter().for_each(|d| drop(ui.add_sized([width, 18.0], egui::Label::new(RichText::new(*d).weak()))));
        });
        for w in weeks(self.month) {
            ui.horizontal(|ui| {
                for d in w {
                    let n = busy.iter().filter(|b| **b == d).count();
                    let mut t = RichText::new(if n > 0 { format!("{} •{n}", d.day()) } else { d.day().to_string() });
                    if d.month() != self.month.month() {
                        t = t.weak();
                    }
                    if d == today {
                        t = t.strong().underline();
                    }
                    let r = ui.add_sized([width, 36.0], egui::Button::selectable(d == self.day, t));
                    if r.on_hover_text(long(d)).clicked() {
                        self.day = d;
                    }
                }
            });
        }
        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
    }

    fn meeting(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State, m: &Meeting) {
        let mine = s.me.as_ref().is_some_and(|me| me.tag == m.by.tag);
        let end = local(m.end() * 1000);
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} - {}", begin(m).strftime("%H:%M"), end.strftime("%H:%M")));
            ui.label(&m.title);
            ui.weak(if mine { "la tua".into() } else { format!("di {}", m.by.name) });
            if m.every != Every::Never {
                ui.weak(m.every.label());
            }
        });
        if !m.note.is_empty() {
            ui.weak(&m.note);
        }
        let server = crate::login::base(&l.server).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            let call = s.calls.iter().find(|c| c.meeting.as_ref() == Some(&m.id));
            let inside = call.is_some_and(|c| Some(c.id) == s.call);
            let text = match call {
                Some(c) => format!("Entra ({} dentro)", c.people.len()),
                None => "Inizia".into(),
            };
            if inside {
                ui.weak("Sei dentro");
            } else if ui.add(primary(ui, &text)).clicked() {
                l.call(String::new(), vec![], Some(m.id.clone()));
            }
            if let Some(u) = m.url(&server) {
                if ui.button("Copia link").on_hover_text("Chi lo apre entra dal browser, senza account.").clicked() {
                    ui.ctx().copy_text(u);
                }
            }
            if ui.button("Nel mio calendario").clicked() {
                let file = std::env::temp_dir().join(format!("riunione-{}.ics", &m.id[..m.id.len().min(8)]));
                let done = std::fs::write(&file, m.ics(&server, None, false))
                    .and_then(|_| open::that_detached(&file))
                    .map_err(|e| (format!("Il calendario non si apre: {e}"), false));
                self.note = done.err();
            }
            if !mine {
                return;
            }
            if ui.button("Cambia").clicked() {
                let t = begin(m);
                self.form = Some(Form {
                    hour: t.hour(),
                    minute: t.minute(),
                    emails: m.emails.join("\n"),
                    link: m.link.is_some(),
                    m: m.clone(),
                });
                self.note = None;
            }
            if self.cancel.as_ref() == Some(&m.id) {
                if ui.add(danger("Sì, annulla")).clicked() {
                    l.ask(Ask::Cancel { meeting: m.id.clone() });
                    self.cancel = None;
                }
                if ui.button("No").clicked() {
                    self.cancel = None;
                }
            } else if ui.button("Annulla riunione").clicked() {
                self.cancel = Some(m.id.clone());
            }
        });
        ui.separator();
    }

    fn edit(&mut self, ui: &mut egui::Ui, l: &Lobby, s: &State) {
        let Some(f) = &mut self.form else { return };
        let label = ui.weak("Titolo");
        ui.add(TextEdit::singleline(&mut f.m.title).char_limit(120).desired_width(f32::INFINITY)).labelled_by(label.id);
        ui.horizontal_wrapped(|ui| {
            if ui.button("<").on_hover_text("Giorno prima").clicked() {
                self.day = self.day.yesterday().unwrap_or(self.day);
            }
            ui.label(long(self.day));
            if ui.button(">").on_hover_text("Giorno dopo").clicked() {
                self.day = self.day.tomorrow().unwrap_or(self.day);
            }
            let at = ui.label("alle");
            ui.add(DragValue::new(&mut f.hour).range(0..=23)).labelled_by(at.id);
            let sep = ui.label(":").on_hover_text("Minuti");
            ui.add(DragValue::new(&mut f.minute).range(0..=59).custom_formatter(|n, _| format!("{n:02}")))
                .labelled_by(sep.id);
            let long = ui.label("per");
            ui.add(DragValue::new(&mut f.m.minutes).range(5..=1440).suffix(" min")).labelled_by(long.id);
        });
        let label = ui.weak("Si ripete");
        egui::ComboBox::from_id_salt("ripete")
            .selected_text(f.m.every.label())
            .show_ui(ui, |ui| {
                Every::ALL.iter().for_each(|e| drop(ui.selectable_value(&mut f.m.every, *e, e.label())));
            })
            .response
            .labelled_by(label.id);
        ui.weak("Chi del team");
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(f.m.invited.is_empty(), "Tutti").clicked() {
                f.m.invited.clear();
            }
            for c in s.contacts.iter().filter(|c| s.me.as_ref().is_none_or(|m| m.tag != c.tag)) {
                let on = f.m.invited.contains(&c.tag);
                if ui.selectable_label(on, &c.name).clicked() {
                    match on {
                        true => f.m.invited.retain(|t| *t != c.tag),
                        false => f.m.invited.push(c.tag.clone()),
                    }
                }
            }
        });
        if s.office.rules.guests {
            ui.checkbox(&mut f.link, "Link per chi non ha un account");
        }
        if s.post.as_ref().is_some_and(|p| p.2) {
            let label = ui.weak("Invita anche per posta, un indirizzo per riga");
            ui.add(TextEdit::multiline(&mut f.emails).desired_rows(2).desired_width(f32::INFINITY))
                .labelled_by(label.id);
        }
        let label = ui.weak("Note");
        ui.add(TextEdit::multiline(&mut f.m.note).desired_rows(2).desired_width(f32::INFINITY)).labelled_by(label.id);
        let (mut save, mut close) = (false, false);
        ui.horizontal(|ui| {
            let b = primary(ui, if f.m.id.is_empty() { "Crea riunione" } else { "Salva" });
            save = ui.add_enabled(!f.m.title.trim().is_empty(), b).clicked();
            close = ui.button("Lascia stare").clicked();
        });
        if save {
            let with = ZonedDateTime::now().with().date(self.day).hour(f.hour).minute(f.minute);
            if let Ok(t) = with.second(0).subsec_nanosecond(0).build() {
                let mut m = f.m.clone();
                m.zone = t.time_zone().iana_name().unwrap_or_default().into();
                m.start = t.timestamp().as_second().max(0) as u64;
                m.emails = f.emails.split([',', ';', '\n', ' ']).map(str::trim).map(String::from).collect();
                m.emails.retain(|e| !e.is_empty());
                m.link = f.link.then(String::new);
                self.month = self.day;
                l.ask(Ask::Plan { meeting: m });
            }
        }
        if close {
            (self.form, self.note) = (None, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settimane_da_lunedi() {
        let feb = weeks(jiff::civil::date(2027, 2, 14));
        assert_eq!(
            (feb.len(), feb[0][0], feb[3][6]),
            (4, jiff::civil::date(2027, 2, 1), jiff::civil::date(2027, 2, 28))
        );
        let aug = weeks(jiff::civil::date(2026, 8, 1));
        assert_eq!(
            (aug.len(), aug[0][5], aug[5][0]),
            (6, jiff::civil::date(2026, 8, 1), jiff::civil::date(2026, 8, 31))
        );
    }
}
