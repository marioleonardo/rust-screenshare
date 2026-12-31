//! Messaggi, chiamate e riunioni del team. Il server li passa e basta, salvo cronologia accesa.

use serde::{Deserialize, Serialize};

pub const MAX_MESSAGE_CHARS: usize = 6000;
/// Come si indica tutto il team al posto di una persona.
pub const EVERYONE: &str = "";
/// Così comincia il nome di un messaggio programmato per sé stessi.
pub const REMINDER: &str = "promemoria-";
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
        /// Il messaggio sotto cui se ne parla. Chi non lo conosce lo vede come una risposta.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        under: Option<String>,
    },
    /// Una cosa da fare. Chi la segna fatta manda un `Vote` con una scelta; senza scelte la riapre.
    Task {
        text: String,
        /// `tag` di chi la deve fare.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        who: Option<String>,
        /// Entro quando, come "2027-01-31".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        due: Option<String>,
    },
    /// Il contenuto si prende dal server con `file`, finché tutti non lo hanno.
    File {
        name: String,
        size: u64,
        file: String,
        /// Per aprirlo, se la conversazione è cifrata.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// È un messaggio vocale, lungo tanti secondi.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice: Option<u32>,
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
    /// Qualcosa che questa versione non conosce ancora.
    #[serde(other)]
    New,
}

impl Body {
    pub fn text(text: impl Into<String>) -> Body {
        Body::Text { text: text.into(), reply: None, mentions: Vec::new(), under: None }
    }

    /// È un messaggio, non qualcosa che ne riguarda un altro.
    pub fn letter(&self) -> bool {
        matches!(
            self,
            Body::Text { .. }
                | Body::File { .. }
                | Body::Poll { .. }
                | Body::Task { .. }
                | Body::Sealed(Sealed { letter: true, .. })
                | Body::New
        )
    }

    /// Quello che c'è da leggere, se si legge.
    pub fn words(self) -> Option<String> {
        match self {
            Body::Text { text, .. } => Some(text),
            Body::File { name, .. } => Some(name),
            Body::Poll { question, .. } => Some(format!("Sondaggio: {question}")),
            Body::Task { text, .. } => Some(format!("Da fare: {text}")),
            _ => None,
        }
    }

    /// Per una notifica. None se non è un messaggio.
    pub fn brief(&self) -> Option<String> {
        let t = match self {
            Body::Text { text, .. } => text.clone(),
            Body::File { voice: Some(_), .. } => "Messaggio vocale".into(),
            Body::File { name, .. } => format!("File: {name}"),
            Body::Poll { question, .. } => format!("Sondaggio: {question}"),
            Body::Task { text, .. } => format!("Da fare: {text}"),
            Body::Sealed(s) if s.letter => "Messaggio cifrato".into(),
            _ => return None,
        };
        Some(t.chars().map(|c| if c.is_control() { ' ' } else { c }).take(200).collect())
    }

    /// L'allegato da prendere dal server.
    pub fn file(&self) -> Option<&str> {
        match self {
            // Vuoto se è andato direttamente all'altro.
            Body::File { file, .. } => Some(file.as_str()).filter(|f| !f.is_empty()),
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
    /// Conversazioni messe insieme da me.
    pub folders: Vec<Folder>,
    /// Messaggi da ritrovare.
    pub saved: Vec<Mark>,
}

pub const MAX_FOLDERS: usize = 20;
pub const MAX_SAVED: usize = 300;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    pub name: String,
    pub chats: Vec<String>,
}

/// Un messaggio, e la conversazione in cui sta.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub with: String,
    pub id: String,
}

impl Wishes {
    pub fn saves(&self, id: &str) -> bool {
        self.saved.iter().any(|m| m.id == id)
    }

    /// Mette un messaggio tra i salvati, o lo toglie. I più vecchi escono quando sono troppi.
    pub fn mark(&mut self, with: &str, id: &str) {
        let old = self.saves(id);
        self.saved.retain(|m| m.id != id);
        if !old {
            self.saved.push(Mark { with: with.into(), id: id.into() });
            let many = self.saved.len().saturating_sub(MAX_SAVED);
            self.saved.drain(..many);
        }
    }

    /// Mette una conversazione in una cartella, che se serve nasce, o la toglie. Vuota sparisce.
    pub fn file(&mut self, folder: &str, with: &str) {
        match self.folders.iter_mut().find(|f| f.name == folder) {
            Some(f) if f.chats.iter().any(|c| c == with) => f.chats.retain(|c| c != with),
            Some(f) => f.chats.push(with.into()),
            None => self.folders.push(Folder { name: folder.into(), chats: vec![with.into()] }),
        }
        self.folders.retain(|f| !f.chats.is_empty());
        self.folders.truncate(MAX_FOLDERS);
    }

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
    /// Ce l'hanno solo le room temporanee.
    pub door: Option<Door>,
    /// In due ci si collega senza passare dal server. `None`: chi scrive non lo sa, resta com'è.
    pub direct: Option<bool>,
}

/// Da dove entra chi non è tra i membri di una room temporanea.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Door {
    /// Come "abc-defg-hij". Lo sceglie il server; vuoto per chi non si occupa degli ospiti.
    pub code: String,
    /// Gli ospiti aspettano sempre che qualcuno li accetti.
    pub ask: bool,
    /// Degli ospiti si occupa solo chi gestisce la room.
    pub own: bool,
    /// Quando c'è l'evento, in secondi dal 1970. Zero: in qualsiasi momento.
    pub start: u64,
    pub minutes: u32,
    /// Finito l'evento si archivia da sola.
    pub once: bool,
    pub closed: bool,
    /// L'ultima volta che è servita.
    pub used: u64,
}

impl Door {
    pub fn end(&self) -> u64 {
        self.start + self.minutes as u64 * 60
    }

    /// È l'ora dell'evento.
    pub fn on(&self, now: u64) -> bool {
        !self.closed && self.start != 0 && (self.start..self.end()).contains(&now)
    }

    pub fn url(&self, server: &str) -> String {
        format!("{}/#room={}", server.trim_end_matches('/'), self.code)
    }
}

/// Il codice di una room da come lo si scrive o si incolla, anche dentro il suo link.
pub fn room_code(s: &str) -> Option<String> {
    let s = s.rsplit("#room=").next()?.to_lowercase();
    let c: String = s.chars().filter(|c| *c != '-' && !c.is_whitespace()).collect();
    (c.len() == 10 && c.bytes().all(|b| b.is_ascii_lowercase()))
        .then(|| format!("{}-{}-{}", &c[..3], &c[3..7], &c[7..]))
}

/// Un ospite che aspetta di entrare.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Knock {
    pub id: u32,
    pub group: String,
    pub name: String,
}

impl Group {
    /// Può far entrare e uscire gli ospiti.
    pub fn hosts(&self, tag: &str) -> bool {
        self.door.as_ref().is_some_and(|d| self.by == tag || !d.own && self.has(tag))
    }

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
    /// Posso gestire le persone della mia organizzazione.
    pub admin: bool,
    /// I miei computer e browser, dall'ultimo usato.
    pub devices: Vec<Device>,
    /// Il mio indirizzo per le altre aziende; vuoto se non posso parlarci.
    pub address: String,
    pub outside: Vec<crate::ally::Outside>,
    /// Solo se le posso gestire.
    pub links: Option<crate::ally::Links>,
}

impl Office {
    /// Lo stato e la chiave di una persona, anche di un'altra azienda.
    pub fn card(&self, tag: &str) -> Option<&Card> {
        self.cards.iter().find(|c| c.tag == tag).or_else(|| self.outsider(tag).map(|o| &o.card))
    }

    pub fn outsider(&self, tag: &str) -> Option<&crate::ally::Outside> {
        self.outside.iter().find(|o| o.card.tag == tag)
    }

    /// Chi si conosce di persona, non solo perché è in una room.
    pub fn friends(&self) -> impl Iterator<Item = &crate::ally::Outside> {
        self.outside.iter().filter(|o| o.bond != crate::ally::Bond::Room)
    }

    /// Chi di un'altra azienda si può mettere in questa room, o c'è già. Una sola azienda, e mai col link.
    pub fn invitable<'a>(&'a self, g: &'a Group) -> impl Iterator<Item = (&'a String, &'a String)> {
        let partner = self.partner(g);
        let fits = move |o: &&crate::ally::Outside| {
            g.members.contains(&o.card.tag)
                || g.door.is_none() && o.bond == crate::ally::Bond::Open && partner.is_none_or(|p| p == o.company)
        };
        self.outside.iter().filter(fits).map(|o| (&o.card.tag, &o.name))
    }

    /// Chi di un'altra azienda si può nominare in questa conversazione.
    pub fn visitors(&self, with: &str) -> Vec<Contact> {
        let group = self.groups.iter().find(|g| g.id == with);
        let there = |t: &String| group.is_some_and(|g| g.members.contains(t));
        let all = self.outside.iter().filter(|o| there(&o.card.tag));
        all.map(|o| Contact { tag: o.card.tag.clone(), name: o.name.clone() }).collect()
    }

    /// L'altra azienda che è in questa room.
    pub fn partner(&self, g: &Group) -> Option<&str> {
        g.members.iter().find_map(|m| self.outsider(m)).map(|o| o.company.as_str())
    }
}

/// Da dove entra una persona.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    /// Non è il codice del dispositivo: conoscerlo non serve a entrare.
    pub id: String,
    pub name: String,
    pub web: bool,
    /// L'ultima volta che si è visto, in secondi dal 1970.
    pub seen: u64,
    pub online: bool,
    /// È quello che sto usando.
    pub here: bool,
}

impl Device {
    /// Quel tanto del codice che basta a riconoscerlo.
    pub fn code(&self) -> &str {
        self.id.get(self.id.len().saturating_sub(8)..).unwrap_or_default()
    }
}

/// Il posto di un dispositivo in una chiamata: la stessa persona ne può avere più di uno.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Seat {
    /// Il numero con cui arrivano voce e webcam. Zero dai server che non lo conoscono: vale quello della persona.
    #[serde(rename = "seat")]
    pub id: u32,
    /// Sono io, da questo dispositivo.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
    /// Il nome del dispositivo, se la stessa persona ne ha più di uno dentro.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub device: String,
}

impl Seat {
    pub fn number(&self, person: u32) -> u32 {
        if self.id == 0 {
            person
        } else {
            self.id
        }
    }
}

impl Caller {
    pub fn seat(&self) -> u32 {
        self.seat.number(self.person)
    }

    pub fn is_me(&self, me: u32) -> bool {
        self.seat.mine || self.seat.id == 0 && self.person == me
    }

    /// Il nome, col dispositivo se serve a distinguerlo.
    pub fn label(&self) -> String {
        match self.seat.device.as_str() {
            "" => self.name.clone(),
            d => format!("{} · {d}", self.name),
        }
    }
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
    /// Ha la webcam accesa.
    #[serde(default)]
    pub cam: bool,
    /// Il suo computer scrive i sottotitoli per tutti.
    #[serde(default)]
    pub captions: bool,
    #[serde(flatten)]
    pub seat: Seat,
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
    /// È una stanza di questa chiamata.
    #[serde(default)]
    pub of: Option<u32>,
    pub people: Vec<Caller>,
    /// In due ci si può collegare senza passare dal server.
    #[serde(default)]
    pub direct: bool,
    /// Lo decido io.
    #[serde(default)]
    pub rule: bool,
    /// È di un'altra azienda: si raggiunge da `/away/` seguito da questo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<String>,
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
    pub every: Every,
    /// Il fuso di chi l'ha creata, come "Europe/Rome": una riunione alle 9 resta alle 9 anche con l'ora legale.
    pub zone: String,
    /// Secondi da aggiungere a `start` per avere l'ora in quel fuso. Lo calcola il server.
    pub offset: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Every {
    #[default]
    Never,
    Day,
    Workday,
    Week,
    TwoWeeks,
    Month,
}

impl Every {
    pub const ALL: [Every; 6] = [Every::Never, Every::Day, Every::Workday, Every::Week, Every::TwoWeeks, Every::Month];

    pub fn label(self) -> &'static str {
        match self {
            Every::Never => "No",
            Every::Day => "Ogni giorno",
            Every::Workday => "Dal lunedì al venerdì",
            Every::Week => "Ogni settimana",
            Every::TwoWeeks => "Ogni due settimane",
            Every::Month => "Ogni mese",
        }
    }

    /// Il giorno della volta dopo; i giorni si contano dal 1970.
    pub fn after(self, day: i64) -> Option<i64> {
        // Il 1970 è cominciato di giovedì.
        let weekday = |d: i64| (d + 3).rem_euclid(7);
        Some(match self {
            Every::Never => return None,
            Every::Day => day + 1,
            Every::Workday => (day + 1..).find(|d| weekday(*d) < 5)?,
            Every::Week => day + 7,
            Every::TwoWeeks => day + 14,
            // Il 31 salta i mesi che non ce l'hanno, come nei calendari.
            Every::Month => (day + 28..day + 62).find(|d| date(*d).2 == date(day).2)?,
        })
    }

    fn rule(self) -> Option<&'static str> {
        Some(match self {
            Every::Never => return None,
            Every::Day => "FREQ=DAILY",
            Every::Workday => "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR",
            Every::Week => "FREQ=WEEKLY",
            Every::TwoWeeks => "FREQ=WEEKLY;INTERVAL=2",
            Every::Month => "FREQ=MONTHLY",
        })
    }
}

/// Unisce i periodi che si toccano, in ordine.
pub fn merge(mut all: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    all.sort();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (from, to) in all {
        match out.last_mut().filter(|l| from <= l.1) {
            Some(l) => l.1 = l.1.max(to),
            None => out.push((from, to)),
        }
    }
    out
}

/// I primi orari liberi, uno per mezza giornata: `open` sono le ore di lavoro, in ordine.
pub fn free(busy: &[(u64, u64)], open: &[(u64, u64)], minutes: u32, now: u64) -> Vec<u64> {
    let long = minutes as u64 * 60;
    let first = |(from, to): &(u64, u64)| {
        let step = |t: u64| t.div_ceil(900) * 900;
        let mut t = step(*from.max(&now));
        for (b, e) in busy {
            if *b < t + long && t < *e {
                t = step(*e);
            }
        }
        (t + long <= *to).then_some(t)
    };
    open.iter().filter_map(first).take(6).collect()
}

/// Le ore di lavoro di un giorno, come (dalle, alle). Una riunione lunga non bada al pranzo.
pub fn work_hours(minutes: u32) -> &'static [(u32, u32)] {
    if minutes > 4 * 60 {
        &[(9, 18)]
    } else {
        &[(9, 13), (14, 18)]
    }
}

impl Meeting {
    /// Chi può entrare: tutti se è vuoto.
    pub fn only(&self) -> Vec<String> {
        let mut only = self.invited.clone();
        if !only.is_empty() {
            only.push(self.by.tag.clone());
        }
        only
    }

    pub fn end(&self) -> u64 {
        self.start + self.minutes as u64 * 60
    }

    /// Quanto manca, se sta per cominciare o è già cominciata. `now` in secondi.
    pub fn soon(&self, now: u64) -> Option<String> {
        if now + 600 < self.start || now >= self.end() {
            return None;
        }
        Some(match self.start.saturating_sub(now).div_ceil(60) {
            0 => format!("{}: adesso", self.title),
            1 => format!("{}: tra un minuto", self.title),
            n => format!("{}: tra {n} minuti", self.title),
        })
    }

    /// L'indirizzo da aprire nel browser, se il link è acceso.
    pub fn url(&self, server: &str) -> Option<String> {
        let pin = self.link.as_ref()?;
        Some(format!("{}/#riunione={}&pin={pin}", server.trim_end_matches('/'), self.id))
    }

    fn time(&self, name: &str, secs: u64) -> String {
        match self.every {
            // Una serie va scritta nel suo fuso, o con l'ora legale si sposta.
            Every::Never => format!("{name}:{}", utc(secs)),
            _ if self.zone.is_empty() => format!("{name}:{}", utc(secs)),
            _ => {
                let t = utc(secs.saturating_add_signed(self.offset.into()));
                format!("{name};TZID={}:{}", self.zone, t.trim_end_matches('Z'))
            }
        }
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
            self.time("DTSTART", self.start),
            self.time("DTEND", self.end()),
            format!("SUMMARY:{}", escape(&self.title)),
            format!("DESCRIPTION:{}", escape(&note)),
            format!("STATUS:{}", if cancelled { "CANCELLED" } else { "CONFIRMED" }),
        ];
        l.extend(self.every.rule().map(|r| format!("RRULE:{r}")));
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
    fn un_codice_scritto_in_ogni_modo() {
        let right = Some("abc-defg-hij".to_string());
        for s in ["abc-defg-hij", " ABCDEFGHIJ\n", "abc defg hij", "https://x.example/#room=abc-defg-hij"] {
            assert_eq!(room_code(s), right, "{s}");
        }
        for s in ["", "abc-defg-hi", "abc-defg-hi1", "https://x.example/#s=abc", "àbc-defg-hij"] {
            assert_eq!(room_code(s), None, "{s}");
        }
    }

    #[test]
    fn il_primo_orario_libero() {
        let h = |h: f64| (h * 3600.0) as u64;
        let busy = merge(vec![(h(10.0), h(11.0)), (h(9.0), h(10.0)), (h(10.5), h(11.2)), (h(14.5), h(15.0))]);
        assert_eq!(busy, [(h(9.0), h(11.2)), (h(14.5), h(15.0))]);
        let open: Vec<_> = work_hours(60).iter().map(|(a, b)| (h(*a as f64), h(*b as f64))).collect();
        assert_eq!(free(&busy, &open, 60, 0), [h(11.25), h(15.0)]);
        assert_eq!(free(&busy, &open, 30, h(12.55)), [h(14.0)], "di mattina non c'è più tempo");
        assert!(free(&[], &open, 300, 0).is_empty());
    }

    #[test]
    fn la_volta_dopo() {
        let day = |y, m, d| (0..40_000).find(|n| date(*n) == (y, m, d)).unwrap();
        let next = |e: Every, y, m, d| date(e.after(day(y, m, d)).unwrap());
        assert_eq!(next(Every::Workday, 2027, 1, 1), (2027, 1, 4), "dal venerdì al lunedì");
        assert_eq!(next(Every::Week, 2026, 12, 30), (2027, 1, 6));
        assert_eq!(next(Every::Month, 2027, 1, 31), (2027, 3, 31));
        assert_eq!(next(Every::Month, 2027, 2, 28), (2027, 3, 28));
        assert_eq!(Every::Never.after(0), None);
        let m = Meeting { title: "Punto".into(), start: 1000, minutes: 5, ..Meeting::default() };
        assert_eq!((m.soon(399), m.soon(1300)), (None, None));
        assert_eq!(
            (m.soon(701).unwrap().as_str(), m.soon(1200).unwrap().as_str()),
            ("Punto: tra 5 minuti", "Punto: adesso")
        );
    }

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
        let m = Meeting { every: Every::Workday, zone: "Europe/Rome".into(), offset: 3600, ..m };
        let i = m.ics("", None, false);
        assert!(i.contains("DTSTART;TZID=Europe/Rome:20261225T100000\r\n") && i.contains("BYDAY=MO,TU,WE,TH,FR"));
        assert_eq!((date(0), date(19_782), date(-1)), ((1970, 1, 1), (2024, 2, 29), (1969, 12, 31)));
    }
}
