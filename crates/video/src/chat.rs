//! Messaggi, chiamate e riunioni del team. Il server li passa e basta: restano sui computer.

use serde::{Deserialize, Serialize};

pub const MAX_MESSAGE_CHARS: usize = 6000;
/// Come si indica tutto il team al posto di una persona.
pub const EVERYONE: &str = "";
pub const EMOJI: [&str; 40] = [
    "👍", "❤", "😂", "😮", "😢", "🙏", "🎉", "👏", "😀", "😁", "😅", "😊", "😍", "😎", "🤔", "😐", "😴", "😡", "😱",
    "😇", "👋", "👌", "💪", "🙌", "👀", "✅", "❌", "⚠", "❓", "❗", "🔥", "⭐", "💡", "📌", "📎", "📅", "☕", "🍕",
    "🚀", "🐛",
];

/// Una persona del team, anche se adesso non è collegata.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub tag: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Body {
    Text {
        text: String,
    },
    /// Il contenuto si prende dal server con `file`, finché tutti non lo hanno.
    File {
        name: String,
        size: u64,
        file: String,
    },
    /// Vuota toglie la reazione.
    React {
        to: String,
        emoji: String,
    },
    /// Arrivati, o letti.
    Seen {
        ids: Vec<String>,
        read: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// Lo sceglie chi scrive: se arriva due volte si riconosce.
    pub id: String,
    pub from: Contact,
    /// `tag` di chi riceve, o `EVERYONE`.
    pub to: String,
    /// Millisecondi dal 1970, dall'orologio del server.
    pub at: u64,
    pub body: Body,
}

impl Said {
    /// Con chi è la conversazione, vista da `me`.
    pub fn with(&self, me: &str) -> &str {
        match self.to.as_str() {
            EVERYONE => EVERYONE,
            to if self.from.tag == me => to,
            _ => &self.from.tag,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Caller {
    pub person: u32,
    pub name: String,
    pub mic: bool,
    #[serde(default)]
    pub recording: bool,
}

/// Una chiamata in corso. Ci si entra e si parla come in una trasmissione, con lo stesso numero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: u32,
    pub title: String,
    pub by: crate::team::Person,
    #[serde(default)]
    pub meeting: Option<String>,
    /// Per alcune persone soltanto: deve squillare.
    #[serde(default)]
    pub ring: bool,
    pub people: Vec<Caller>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meeting {
    /// Vuoto quando è nuova.
    pub id: String,
    pub title: String,
    pub note: String,
    pub by: Contact,
    /// Secondi dal 1970.
    pub start: u64,
    pub minutes: u32,
    /// `tag` degli invitati; vuoto = tutto il team.
    pub invited: Vec<String>,
    /// Invitati per posta. Li vede solo chi organizza.
    pub emails: Vec<String>,
    /// PIN del link per chi non ha un account.
    pub link: Option<String>,
    /// Quante volte è cambiata: serve ai calendari.
    pub version: u32,
}

impl Meeting {
    pub fn end(&self) -> u64 {
        self.start + self.minutes as u64 * 60
    }

    /// L'indirizzo da aprire nel browser, se il link è acceso.
    pub fn url(&self, server: &str) -> Option<String> {
        let pin = self.link.as_ref()?;
        Some(format!("{}/#riunione={}&pin={pin}", server.trim_end_matches('/'), self.id))
    }

    /// Per i calendari: Outlook, Google, Apple e simili. `organizer` è l'indirizzo di chi manda.
    pub fn ics(&self, server: &str, organizer: Option<&str>, cancelled: bool) -> String {
        let method = match (organizer, cancelled) {
            (_, true) => "CANCEL",
            (Some(_), _) => "REQUEST",
            _ => "PUBLISH",
        };
        let url = self.url(server);
        let note = [Some(self.note.clone()).filter(|n| !n.is_empty()), url.clone()];
        let note = note.into_iter().flatten().collect::<Vec<_>>().join("\n");
        let mut l = vec![
            "BEGIN:VCALENDAR".into(),
            "VERSION:2.0".into(),
            "PRODID:-//condivisione-schermo//IT".into(),
            format!("METHOD:{method}"),
            "BEGIN:VEVENT".into(),
            format!("UID:{}@condivisione-schermo", self.id),
            format!("SEQUENCE:{}", self.version),
            format!("DTSTAMP:{}", utc(self.start)),
            format!("DTSTART:{}", utc(self.start)),
            format!("DTEND:{}", utc(self.end())),
            format!("SUMMARY:{}", escape(&self.title)),
            format!("DESCRIPTION:{}", escape(&note)),
            format!("STATUS:{}", if cancelled { "CANCELLED" } else { "CONFIRMED" }),
        ];
        l.extend(url.map(|u| format!("URL:{u}")));
        if let Some(o) = organizer {
            let name: String = self.by.name.chars().filter(|c| !matches!(c, '"' | ';' | ':' | ',')).collect();
            l.push(format!("ORGANIZER;CN=\"{name}\":mailto:{o}"));
            l.extend(self.emails.iter().map(|e| format!("ATTENDEE;ROLE=REQ-PARTICIPANT;RSVP=TRUE:mailto:{e}")));
        }
        if !cancelled {
            let alarm = ["BEGIN:VALARM", "ACTION:DISPLAY", "DESCRIPTION:Riunione", "TRIGGER:-PT5M", "END:VALARM"];
            l.extend(alarm.map(String::from));
        }
        l.extend(["END:VEVENT".into(), "END:VCALENDAR".into()]);
        l.iter().map(|l| fold(l)).collect()
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace('\r', "").replace('\n', "\\n")
}

/// Le righe del formato non superano 75 byte.
fn fold(l: &str) -> String {
    let (mut out, mut n) = (String::new(), 0);
    for c in l.chars() {
        if n + c.len_utf8() > 74 {
            out += "\r\n ";
            n = 1;
        }
        out.push(c);
        n += c.len_utf8();
    }
    out + "\r\n"
}

/// Anno, mese, giorno di un numero di giorni dal 1970.
pub fn date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = ((doy - (153 * mp + 2) / 5 + 1) as u32, if mp < 10 { mp + 3 } else { mp - 9 } as u32);
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

fn utc(secs: u64) -> String {
    let ((y, m, d), s) = (date((secs / 86_400) as i64), secs % 86_400);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invito_per_i_calendari() {
        let m = Meeting {
            id: "ab".into(),
            title: "Prova, con; segni".into(),
            note: "Riga lunga ".repeat(12) + "è",
            by: Contact { tag: "t".into(), name: "Anna: \"Prova\"".into() },
            start: 1_798_189_200, // 2026-12-25 09:00 UTC
            minutes: 90,
            emails: vec!["bruno@example.com".into()],
            link: Some("77".into()),
            ..Meeting::default()
        };
        let i = m.ics("https://x.example/", Some("team@example.com"), false);
        assert!(i.split("\r\n").all(|l| l.len() <= 75));
        let flat = i.replace("\r\n ", "");
        assert!(flat.contains("DTSTART:20261225T090000Z\r\nDTEND:20261225T103000Z"), "{flat}");
        assert!(flat.contains("SUMMARY:Prova\\, con\\; segni\r\n") && flat.contains("METHOD:REQUEST"));
        assert!(flat.contains("https://x.example/#riunione=ab&pin=77"));
        assert!(flat.contains("CN=\"Anna Prova\":mailto:team@example.com"));
        assert!(m.ics("", None, true).contains("METHOD:CANCEL"));
        assert_eq!((date(0), date(19_782), date(-1)), ((1970, 1, 1), (2024, 2, 29), (1969, 12, 31)));
    }
}
