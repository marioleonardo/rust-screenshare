//! Messaggi, chiamate e riunioni del team. Il server li passa e basta, salvo cronologia accesa.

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
        /// Il messaggio a cui risponde.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<String>,
        /// `tag` di chi è nominato; `EVERYONE` per tutti.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mentions: Vec<String>,
    },
    /// Il contenuto si prende dal server con `file`, finché tutti non lo hanno.
    File {
        name: String,
        size: u64,
        file: String,
        /// Per aprirlo, se la conversazione è cifrata.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    /// Cambia un messaggio proprio.
    Edit {
        to: String,
        text: String,
    },
    /// Elimina un messaggio proprio, per tutti.
    Delete {
        to: String,
    },
    Pin {
        to: String,
        on: bool,
    },
    Poll {
        question: String,
        options: Vec<String>,
        /// Si può scegliere più di una risposta.
        #[serde(default)]
        many: bool,
    },
    /// Le risposte di chi scrive a un sondaggio, al posto di quelle di prima.
    Vote {
        to: String,
        picks: Vec<u8>,
    },
    /// Uno degli altri, che il server non può leggere.
    Sealed(Sealed),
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

impl Body {
    pub fn text(text: impl Into<String>) -> Body {
        Body::Text { text: text.into(), reply: None, mentions: Vec::new() }
    }

    /// È un messaggio, non qualcosa che ne riguarda un altro.
    pub fn letter(&self) -> bool {
        matches!(
            self,
            Body::Text { .. } | Body::File { .. } | Body::Poll { .. } | Body::Sealed(Sealed { letter: true, .. })
        )
    }

    /// L'allegato da prendere dal server.
    pub fn file(&self) -> Option<&str> {
        match self {
            Body::File { file, .. } => Some(file),
            Body::Sealed(s) => s.file.as_deref(),
            _ => None,
        }
    }

    /// Il messaggio che riguarda.
    pub fn target(&self) -> Option<&str> {
        match self {
            Body::React { to, .. }
            | Body::Edit { to, .. }
            | Body::Delete { to }
            | Body::Pin { to, .. }
            | Body::Vote { to, .. } => Some(to),
            Body::Sealed(s) => s.about.as_deref(),
            _ => None,
        }
    }
}

/// Un messaggio chiuso per alcune persone. I testi binari sono in base64.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sealed {
    /// Chiave usata solo per questo messaggio.
    pub key: String,
    /// Per ogni persona, la chiave del contenuto chiusa con la sua.
    pub to: Vec<(String, String)>,
    pub data: String,
    pub sign: String,
    /// Il messaggio che riguarda: il server lo deve sapere per eliminarlo con lui.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    /// L'allegato, già cifrato: il server lo deve consegnare.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// È un messaggio e non una reazione o altro: conta tra quelli da leggere.
    #[serde(default)]
    pub letter: bool,
}

/// Una regola del server: vietato, a scelta di ognuno, o per tutti.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Off,
    #[default]
    Choice,
    On,
}

impl std::str::FromStr for Rule {
    type Err = String;

    fn from_str(s: &str) -> Result<Rule, String> {
        match s.to_lowercase().as_str() {
            "off" | "no" | "false" => Ok(Rule::Off),
            "choice" | "scelta" => Ok(Rule::Choice),
            "on" | "yes" | "true" => Ok(Rule::On),
            _ => Err("off, choice oppure on".into()),
        }
    }
}

/// Quello che ha deciso chi gestisce il server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rules {
    /// Messaggi conservati sul server.
    pub history: Rule,
    /// Per quanti giorni.
    pub days: u32,
    /// Cifratura completa.
    pub seal: Rule,
    /// Dal link di una riunione si entra senza account.
    pub guests: bool,
    pub mail: bool,
}

/// Le scelte di una persona, uguali su tutti i suoi computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wishes {
    /// Conserva sul server tutte le conversazioni, o solo queste.
    pub keep_all: bool,
    pub keep: Vec<String>,
    /// Cifra tutte le conversazioni, o solo queste.
    pub seal_all: bool,
    pub seal: Vec<String>,
    /// Conversazioni senza notifiche, salvo quando si è nominati.
    pub mute: Vec<String>,
    /// Dopo quanti minuti avvisare per posta di un messaggio non letto.
    pub mail: Option<u32>,
}

impl Wishes {
    pub fn keeps(&self, with: &str) -> bool {
        self.keep_all || self.keep.iter().any(|k| k == with)
    }

    pub fn seals(&self, with: &str) -> bool {
        self.seal_all || self.seal.iter().any(|k| k == with)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Free,
    Busy,
    /// Niente notifiche.
    Quiet,
    Away,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::Free, Status::Busy, Status::Quiet, Status::Away];

    pub fn label(self) -> &'static str {
        match self {
            Status::Free => "Disponibile",
            Status::Busy => "Occupato",
            Status::Quiet => "Non disturbare",
            Status::Away => "Assente",
        }
    }
}

/// Quello che si sa di una persona, collegata o no.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Card {
    pub tag: String,
    pub status: Status,
    pub note: String,
    /// La sua chiave pubblica; vuota se non ne ha ancora una.
    pub key: String,
}

/// Un gruppo, o un canale aperto a tutto il team se `members` è vuoto.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    /// Vuoto quando è nuovo.
    pub id: String,
    pub name: String,
    /// `tag` di chi lo gestisce.
    pub by: String,
    pub members: Vec<String>,
}

impl Group {
    pub fn has(&self, tag: &str) -> bool {
        self.members.is_empty() || self.members.iter().any(|m| m == tag)
    }
}

/// Il numero di un gruppo: quelli delle persone non hanno la `g`.
pub fn is_group(to: &str) -> bool {
    to.len() == 33 && to.starts_with('g') && to[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Tutto quello che non cambia spesso, in un colpo solo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Office {
    pub rules: Rules,
    pub mine: Wishes,
    /// Arrivano a parte, con `Cards`.
    #[serde(skip)]
    pub cards: Vec<Card>,
    pub groups: Vec<Group>,
    /// Conversazioni conservate sul server, perché lo vuole almeno uno.
    pub kept: Vec<String>,
    /// Conversazioni che il server accetta solo cifrate.
    pub sealed: Vec<String>,
    /// Fin dove ho letto, da qualsiasi computer.
    pub read: std::collections::BTreeMap<String, u64>,
    /// L'accesso dice a che indirizzo scrivermi.
    pub email: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    /// Lo sceglie chi scrive: se arriva due volte si riconosce.
    pub id: String,
    pub from: Contact,
    /// `tag` di chi riceve, un gruppo, o `EVERYONE`.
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
            to if is_group(to) => to,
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
    /// Ha alzato la mano.
    #[serde(default)]
    pub hand: bool,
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
            "PRODID:-//rustrovo//IT".into(),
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
