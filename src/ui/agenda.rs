//! Il calendario delle riunioni.

use super::kit::{
    alert, button, colors, danger, does, hint, named, panel, pill, primary, row, strong, tool, u, weak, Shape,
};
use super::talk::local;
use super::*;
use crate::team::{Phase, State};
use gpui_kit::component::{Disableable, Sizable};
use jiff::civil::Date;
use jiff::{ToSpan, ZonedDateTime};
use video::chat::{free, work_hours, Every, Meeting};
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
    /// Orari liberi per tutti: None finché il server non risponde. Con durata e invitati per cui valgono.
    slots: Option<Slots>,
}

struct Slots {
    minutes: u32,
    invited: Vec<String>,
    open: Vec<(u64, u64)>,
    found: Option<Vec<u64>>,
}

/// Le ore di lavoro dei prossimi giorni, sabato e domenica esclusi.
fn working(from: Date, days: usize, minutes: u32) -> Vec<(u64, u64)> {
    let zone = ZonedDateTime::now().time_zone().clone();
    let at = |d: Date, h: u32| {
        Some(d.at(h as i8, 0, 0, 0).to_zoned_datetime(zone.clone()).ok()?.timestamp().as_second() as u64)
    };
    let all = from.series(1.day()).filter(|d| d.weekday().to_monday_zero_offset() < 5).take(days);
    all.flat_map(|d| work_hours(minutes).iter().map(move |(a, b)| (d, *a, *b)))
        .filter_map(|(d, a, b)| Some((at(d, a)?, at(d, b)?)))
        .collect()
}

#[derive(Clone)]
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
        Agenda { day, month: day, form: None, note: None, cancel: None, slots: None }
    }
}

impl App {
    fn form(&mut self, f: impl FnOnce(&mut Form)) {
        if let Some(x) = &mut self.agenda.form {
            f(x)
        }
    }

    /// Com'è andata con l'ultima riunione salvata.
    pub(super) fn agenda_news(&mut self, _: &State) {
        let Some((text, ok)) = self.with(|l| l.take(|s| &mut s.planned)).flatten() else { return };
        if ok {
            self.agenda.form = None;
        }
        self.agenda.note = Some((text, ok));
    }

    pub(super) fn calendar(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let mut page = kit::column().gap_4();
        let Some(s) = self.with(|l| l.state()) else {
            return page.child(say("Per vedere le riunioni entra prima nel team."));
        };
        page = match self.agenda.note.clone() {
            Some((t, true)) => page.child(say(t)),
            Some((t, false)) => page.child(alert(t, cx)),
            None => page,
        };
        if s.phase != Phase::Online {
            return page.child(say("Il calendario torna appena c'è il collegamento."));
        }
        if self.agenda.form.is_some() {
            return page.child(self.meeting_form(&s, w, cx));
        }
        let new = primary("Nuova riunione").on_click(does(cx, |a, _, _| {
            let next = (ZonedDateTime::now().hour() + 1) % 24;
            let m = Meeting { minutes: 30, ..Meeting::default() };
            a.agenda.form = Some(Form { m, hour: next, minute: 0, emails: String::new(), link: false });
            a.agenda.note = None;
        }));
        page = page.child(self.month(&s.meetings, cx));
        page = page.child(row().justify_between().child(strong(long(self.agenda.day))).child(new));
        let day = self.agenda.day;
        let today: Vec<&Meeting> = s.meetings.iter().filter(|m| begin(m).date() == day).collect();
        if today.is_empty() {
            page = page.child(weak("Nessuna riunione in questo giorno.", cx));
        }
        for m in today {
            page = page.child(self.meeting(&s, m, cx));
        }
        page
    }

    fn month(&mut self, all: &[Meeting], cx: &mut Cx) -> Div {
        let c = colors(cx);
        let step = |n: i64| {
            move |a: &mut App, _: &mut Window, _: &mut Cx| {
                let d = a.agenda.month;
                a.agenda.month = d.first_of_month().checked_add(n.months()).unwrap_or(d);
            }
        };
        let (month, picked) = (self.agenda.month, self.agenda.day);
        let top = row()
            .child(tool("chevron-left", "Mese prima", false, cx).on_click(does(cx, step(-1))))
            .child(tool("chevron-right", "Mese dopo", false, cx).on_click(does(cx, step(1))))
            .child(strong(format!("{} {}", MONTHS[month.month() as usize - 1], month.year())).flex_1())
            .child(button("Oggi").small().on_click(does(cx, |a, _, _| {
                a.agenda.day = ZonedDateTime::now().date();
                a.agenda.month = a.agenda.day;
            })));
        let busy: Vec<Date> = all.iter().map(|m| begin(m).date()).collect();
        let today = ZonedDateTime::now().date();
        let names = div().flex().children(DAYS.map(|d| weak(d, cx).flex_1().text_center()));
        let mut grid = div().flex().flex_col().gap_1().child(top).child(names);
        for week in weeks(month) {
            grid = grid.child(div().flex().gap_1().children(week.map(|d| {
                let n = busy.iter().filter(|b| **b == d).count();
                let (on, now) = (d == picked, d == today);
                let label = if n > 0 { format!("{} •{n}", d.day()) } else { d.day().to_string() };
                let ink = if d.month() == month.month() { c.text } else { c.soft.opacity(0.7) };
                let b = div().id(SharedString::from(d.to_string())).role(Role::Button).aria_label(long(d));
                let b = b.aria_selected(on).test_support().flex_1().h(u(42.0)).rounded_lg().cursor_pointer();
                let b = b.flex().flex_col().items_center().justify_center().text_color(ink).bg(c.card);
                let b = b.hover(move |s| s.bg(c.accent.opacity(0.12))).focusable().tab_stop(true);
                let b = b.focus_visible(move |s| s.border_2().border_color(c.accent));
                let b = b.when(on, |b| b.bg(c.accent.opacity(0.2))).when(now, |b| b.border_1().border_color(c.accent));
                b.child(say(label)).on_click(does(cx, move |a, _, _| a.agenda.day = d))
            })));
        }
        grid
    }

    fn meeting(&mut self, s: &State, m: &Meeting, cx: &mut Cx) -> Div {
        let mine = s.me.as_ref().is_some_and(|me| me.tag == m.by.tag);
        let end = local(m.end() * 1000);
        let head = row()
            .child(strong(format!("{} - {}", begin(m).strftime("%H:%M"), end.strftime("%H:%M"))))
            .child(say(m.title.clone()))
            .child(weak(if mine { "la tua".into() } else { format!("di {}", m.by.name) }, cx));
        let head = head.when(m.every != Every::Never, |d| d.child(weak(m.every.label(), cx)));
        let server = self.with(|l| crate::login::base(&l.server).unwrap_or_default()).unwrap_or_default();
        let call = s.calls.iter().find(|c| c.meeting.as_ref() == Some(&m.id));
        let mut foot = row().id(SharedString::from(format!("riunione-{}", m.id)));
        if call.is_some_and(|c| Some(c.id) == s.call) {
            foot = foot.child(weak("Sei dentro", cx));
        } else {
            let text = call.map_or("Inizia".into(), |c| format!("Entra ({} dentro)", c.people.len()));
            let id = m.id.clone();
            foot = foot.child(primary(text).small().on_click(does(cx, move |a, _, _| {
                a.with(|l| a.squad.call(l, String::new(), vec![], Some(id.clone())));
            })));
        }
        if let Some(u) = m.url(&server) {
            let copy = button("Copia link").small().tooltip("Chi lo apre entra dal browser, senza account.");
            foot =
                foot.child(copy.on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(u.clone()))));
        }
        let (one, base) = (m.clone(), server.clone());
        foot = foot.child(button("Nel mio calendario").small().on_click(does(cx, move |a, _, _| {
            let file = std::env::temp_dir().join(format!("riunione-{}.ics", &one.id[..one.id.len().min(8)]));
            let done = std::fs::write(&file, one.ics(&base, None, false)).and_then(|_| open::that_detached(&file));
            a.agenda.note = done.err().map(|e| (format!("Il calendario non si apre: {e}"), false));
        })));
        if mine {
            let one = m.clone();
            foot = foot.child(button("Cambia").small().on_click(does(cx, move |a, _, _| {
                let t = begin(&one);
                a.agenda.form = Some(Form {
                    hour: t.hour(),
                    minute: t.minute(),
                    emails: one.emails.join("\n"),
                    link: one.link.is_some(),
                    m: one.clone(),
                });
                a.agenda.note = None;
            })));
            let id = m.id.clone();
            if self.agenda.cancel.as_ref() == Some(&m.id) {
                let yes = danger("Sì, annulla").small().on_click(does(cx, move |a, _, _| {
                    a.with(|l| l.ask(Ask::Cancel { meeting: id.clone() }));
                    a.agenda.cancel = None;
                }));
                let no = button("No").small().on_click(does(cx, |a, _, _| a.agenda.cancel = None));
                foot = foot.child(yes).child(no);
            } else {
                let stop = button("Annulla riunione").small();
                foot = foot.child(stop.on_click(does(cx, move |a, _, _| a.agenda.cancel = Some(id.clone()))));
            }
        }
        let note = (!m.note.is_empty()).then(|| weak(m.note.clone(), cx));
        panel(cx).child(head).children(note).child(foot)
    }

    fn meeting_form(&mut self, s: &State, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(f) = self.agenda.form.clone() else { return div() };
        let shape = Shape { most: 120, focus: f.m.id.is_empty(), ..Shape::default() };
        let title = self.entry("riunione", "Titolo", &f.m.title, shape, w, cx, |a, t| a.form(|f| f.m.title = t));
        let step = |n: i64| {
            move |a: &mut App, _: &mut Window, _: &mut Cx| {
                a.agenda.day = a.agenda.day.checked_add(n.days()).unwrap_or(a.agenda.day);
            }
        };
        let hour = self.number("alle", "Ora", f.hour as u32, 0..=23, w, cx, |a, v| a.form(|f| f.hour = v as i8));
        let minute = self.number("e", "Minuti", f.minute as u32, 0..=59, w, cx, |a, v| a.form(|f| f.minute = v as i8));
        let long_ = self.number("per", "Durata", f.m.minutes, 5..=1440, w, cx, |a, v| a.form(|f| f.m.minutes = v));
        let when = row()
            .child(tool("chevron-left", "Giorno prima", false, cx).on_click(does(cx, step(-1))))
            .child(say(long(self.agenda.day)))
            .child(tool("chevron-right", "Giorno dopo", false, cx).on_click(does(cx, step(1))))
            .child(say("alle"))
            .child(hour)
            .child(say(":"))
            .child(minute)
            .child(say("per"))
            .child(long_)
            .child(say("minuti"));
        let every =
            Every::ALL.iter().map(|e| kit::tick(e.label(), f.m.every == *e, move |a, _, _| a.form(|f| f.m.every = *e)));
        let every = kit::choose("Si ripete", f.m.every.label(), every.collect(), cx);
        let mut who = row().child(pill("Tutti", f.m.invited.is_empty(), cx, |a, _, _| a.form(|f| f.m.invited.clear())));
        for c in s.contacts.iter().filter(|c| s.me.as_ref().is_none_or(|m| m.tag != c.tag)) {
            let (on, tag) = (f.m.invited.contains(&c.tag), c.tag.clone());
            who = who.child(kit::pick(SharedString::from(c.tag.clone()), c.name.clone(), on, cx, move |a, _, _| {
                a.form(|f| match on {
                    true => f.m.invited.retain(|t| *t != tag),
                    false => f.m.invited.push(tag.clone()),
                })
            }));
        }
        let mut form = kit::column().gap_4().child(title).child(named("Chi del team", who, cx)).child(when);
        if s.level >= 6 {
            form = form.child(self.slots(s, &f, cx));
        }
        form = form.child(named("Si ripete", every, cx));
        if s.office.rules.guests {
            let name = "Link per chi non ha un account";
            form = form.child(kit::check(name, f.link, cx, |a, on, _, _| a.form(|f| f.link = on)));
        }
        if s.post.as_ref().is_some_and(|p| p.2) {
            let name = "Invita anche per posta, un indirizzo per riga";
            let mail = self.area("posta", name, &f.emails, (2, 6), hint(""), w, cx, |a, t| a.form(|f| f.emails = t));
            form = form.child(named(name, mail, cx).w_full());
        }
        let note = self.area("note", "Note", &f.m.note, (2, 6), hint(""), w, cx, |a, t| a.form(|f| f.m.note = t));
        form = form.child(named("Note", note, cx).w_full());
        let save = primary(if f.m.id.is_empty() { "Crea riunione" } else { "Salva" });
        let save = save.disabled(f.m.title.trim().is_empty()).on_click(does(cx, |a, _, _| a.plan()));
        let close = button("Lascia stare").on_click(does(cx, |a, _, _| (a.agenda.form, a.agenda.note) = (None, None)));
        form.child(row().child(save).child(close))
    }

    /// Quando sono liberi tutti: si cerca a richiesta, e un clic sceglie.
    fn slots(&mut self, s: &State, f: &Form, cx: &mut Cx) -> Div {
        // Se intanto cambiano invitati o durata, gli orari di prima non valgono più.
        self.agenda.slots.take_if(|x| x.minutes != f.m.minutes || x.invited != f.m.invited);
        if self.agenda.slots.as_ref().is_some_and(|x| x.found.is_none()) {
            let busy = self.with(|l| l.take(|s| &mut s.busy)).flatten();
            if let Some((x, busy)) = self.agenda.slots.as_mut().zip(busy) {
                let now = ZonedDateTime::now().timestamp().as_second() as u64;
                x.found = Some(free(&busy, &x.open, x.minutes, now));
            }
        }
        let Some(x) = &self.agenda.slots else {
            let mut people = f.m.invited.clone();
            if people.is_empty() {
                people = s.contacts.iter().map(|c| c.tag.clone()).take(100).collect();
            }
            people.extend(s.me.as_ref().map(|m| m.tag.clone()).filter(|t| !people.contains(t)));
            people.truncate(100);
            let (except, minutes, invited) = (f.m.id.clone(), f.m.minutes, f.m.invited.clone());
            let find = button("Trova un orario libero per tutti").on_click(does(cx, move |a, _, _| {
                let open = working(a.agenda.day.max(ZonedDateTime::now().date()), 10, minutes);
                let (Some(first), Some(last)) = (open.first(), open.last()) else { return };
                let ask = Ask::Busy { people: people.clone(), from: first.0, to: last.1, except: except.clone() };
                a.with(|l| {
                    l.take(|s| &mut s.busy);
                    l.ask(ask);
                });
                a.agenda.slots = Some(Slots { minutes, invited: invited.clone(), open, found: None });
            }));
            return row().child(find);
        };
        let Some(found) = &x.found else { return row().child(weak("Guardo i calendari…", cx)) };
        if found.is_empty() {
            return row().child(say("Nei prossimi dieci giorni di lavoro non c'è un orario libero per tutti."));
        }
        let mut all = row();
        for t in found {
            let z = local(t * 1000);
            let on = z.date() == self.agenda.day && (z.hour(), z.minute()) == (f.hour, f.minute);
            let day = DAYS[z.weekday().to_monday_zero_offset() as usize];
            let name = format!("{day} {} alle {}", z.day(), z.strftime("%H:%M"));
            all = all.child(pill(name, on, cx, move |a, _, _| {
                a.agenda.day = z.date();
                a.form(|f| (f.hour, f.minute) = (z.hour(), z.minute()));
            }));
        }
        named("Liberi tutti", all, cx)
    }

    fn plan(&mut self) {
        let Some(f) = &self.agenda.form else { return };
        let with = ZonedDateTime::now().with().date(self.agenda.day).hour(f.hour).minute(f.minute);
        let Ok(t) = with.second(0).subsec_nanosecond(0).build() else { return };
        let mut m = f.m.clone();
        m.zone = t.time_zone().iana_name().unwrap_or_default().into();
        m.start = t.timestamp().as_second().max(0) as u64;
        m.emails = f.emails.split([',', ';', '\n', ' ']).map(str::trim).map(String::from).collect();
        m.emails.retain(|e| !e.is_empty());
        m.link = f.link.then(String::new);
        self.agenda.month = self.agenda.day;
        self.with(|l| l.ask(Ask::Plan { meeting: m }));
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
