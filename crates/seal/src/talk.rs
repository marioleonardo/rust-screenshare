//! Una conversazione, ricostruita da quello che è successo: messaggi, modifiche, reazioni, voti.
//! Le cose possono arrivare in qualsiasi ordine, per esempio leggendo la cronologia all'indietro.

use crate::{Mystery, Ring};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use video::chat::{Body, Contact, Said, EVERYONE};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd)]
pub enum Tick {
    /// Non ancora arrivato al server.
    #[default]
    Waiting,
    Sent,
    Arrived,
    Read,
}

impl Tick {
    /// Dove i destinatari sono tanti si sa solo se è partito.
    pub fn min_sent(self) -> Tick {
        if self == Tick::Waiting {
            self
        } else {
            Tick::Sent
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tick::Waiting => "in attesa",
            Tick::Sent => "inviato",
            Tick::Arrived => "arrivato",
            Tick::Read => "letto",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    File {
        name: String,
        size: u64,
        /// Dove prenderlo sul server, e la chiave se è cifrato.
        file: String,
        key: Option<String>,
        path: Option<PathBuf>,
        /// Secondi, se è un messaggio vocale.
        voice: Option<u32>,
    },
    Poll {
        question: String,
        options: Vec<String>,
        many: bool,
    },
    Task {
        text: String,
        who: Option<String>,
        due: Option<String>,
    },
    /// Eliminato da chi lo ha scritto.
    Gone,
    /// Cifrato, e qui non si legge.
    Locked(String),
    /// Di una versione più nuova dell'app.
    New,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub from: Contact,
    pub at: u64,
    pub content: Content,
    pub mine: bool,
    /// È passato cifrato.
    pub sealed: bool,
    /// Arrivato dal server, anche se risulta mio: qui non l'ha scritto nessuno.
    pub far: bool,
    pub tick: Tick,
    pub error: Option<String>,
    /// Cosa dice, se è un vocale già trascritto.
    pub heard: Option<String>,
    pub reply: Option<String>,
    pub mentions: Vec<String>,
    /// Il messaggio sotto cui se ne parla.
    pub under: Option<String>,
    /// Chi l'ha fatta, se è una cosa da fare.
    pub done: Option<String>,
    pub edited: bool,
    pub pinned: bool,
    /// Emoji per persona.
    pub reactions: BTreeMap<String, String>,
    /// Risposte al sondaggio, per persona.
    pub votes: BTreeMap<String, Vec<u8>>,
    /// Quando è successa ogni cosa: vale l'ultima, non l'ultima arrivata.
    stamps: HashMap<String, u64>,
}

impl Message {
    fn newer(&mut self, what: String, at: u64) -> bool {
        let old = self.stamps.entry(what).or_default();
        let new = at >= *old;
        *old = at.max(*old);
        new
    }

    /// Per anteprime, notifiche e risposte.
    pub fn preview(&self) -> String {
        let t = match &self.content {
            Content::Text(t) => t.clone(),
            Content::File { voice: Some(n), .. } => format!("Messaggio vocale, {}:{:02}", n / 60, n % 60),
            Content::File { name, .. } => format!("File: {name}"),
            Content::Poll { question, .. } => format!("Sondaggio: {question}"),
            Content::Task { text, .. } => format!("Da fare: {text}"),
            Content::Gone => "Messaggio eliminato".into(),
            Content::Locked(_) => "Messaggio cifrato".into(),
            Content::New => "Aggiorna l'app per vedere questo messaggio".into(),
        };
        t.chars().map(|c| if c.is_control() { ' ' } else { c }).take(120).collect()
    }

    /// Quanti hanno scelto ogni risposta.
    pub fn count(&self, option: u8) -> usize {
        self.votes.values().filter(|v| v.contains(&option)).count()
    }

    pub fn names_me(&self, me: &str) -> bool {
        !self.mine && self.mentions.iter().any(|m| m == me || m == EVERYONE)
    }

    /// Contiene quello che si cerca, scritto anche in minuscolo.
    pub fn has(&self, low: &str) -> bool {
        let text = match &self.content {
            Content::Text(t) => t,
            Content::File { name, .. } => self.heard.as_ref().unwrap_or(name),
            Content::Poll { question, .. } => question,
            Content::Task { text, .. } => text,
            _ => return false,
        };
        text.to_lowercase().contains(low) || self.from.name.to_lowercase().contains(low)
    }
}

/// Una riga salvata.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // si scrive e si legge una riga alla volta
pub enum Line {
    Said {
        said: Said,
        #[serde(default)]
        far: bool,
    },
    Sent {
        id: String,
        at: u64,
    },
    Path {
        id: String,
        path: PathBuf,
    },
    Read {
        at: u64,
    },
    Heard {
        id: String,
        text: String,
    },
}

/// Cosa si guarda di una conversazione.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum View {
    #[default]
    All,
    /// Un messaggio e quello che ci si è detti sotto.
    Under(String),
    Tasks,
    Files,
}

impl View {
    /// Dove tenere la bozza: sotto un messaggio se ne scrive un'altra.
    pub fn slot(&self, with: &str) -> String {
        match self {
            View::Under(u) => format!("{with}/{u}"),
            _ => with.into(),
        }
    }

    pub fn under(&self) -> Option<&String> {
        match self {
            View::Under(u) => Some(u),
            _ => None,
        }
    }

    /// Un messaggio scritto da qui, in risposta a `reply`.
    pub fn text(&self, text: String, reply: Option<String>, mentions: Vec<String>) -> Body {
        let under = self.under().cloned();
        // Chi ha un'app vecchia lo vede come una risposta al primo.
        Body::Text { text, reply: reply.or(under.clone()), mentions, under }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Thread {
    pub messages: Vec<Message>,
    /// Ora dell'ultimo messaggio letto.
    pub read: u64,
    /// Reazioni, modifiche e simili già applicate.
    known: HashSet<String>,
    /// Riguardano messaggi non ancora visti.
    orphans: Vec<(Said, Body)>,
}

impl Thread {
    fn new_ones(&self) -> impl Iterator<Item = &Message> {
        self.messages.iter().rev().take_while(|m| m.at > self.read).filter(|m| !m.mine && m.content != Content::Gone)
    }

    pub fn unread(&self) -> usize {
        self.new_ones().count()
    }

    /// Tra quelli da leggere c'è chi nomina me.
    pub fn called(&self, me: &str) -> bool {
        self.new_ones().any(|m| m.names_me(me))
    }

    pub fn find(&self, id: &str) -> Option<&Message> {
        self.messages.iter().rev().find(|m| m.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Message> {
        self.messages.iter_mut().rev().find(|m| m.id == id)
    }

    /// Il messaggio sotto cui sta questo, se qui c'è ancora.
    pub fn root(&self, m: &Message) -> Option<&str> {
        self.find(m.under.as_deref()?).map(|r| r.id.as_str()).filter(|r| *r != m.id)
    }

    /// Quante risposte ha sotto, e quando è arrivata l'ultima.
    pub fn below(&self) -> HashMap<&str, (usize, u64)> {
        let mut out: HashMap<&str, (usize, u64)> = HashMap::new();
        for m in self.messages.iter().filter(|m| m.content != Content::Gone) {
            if let Some(u) = &m.under {
                let e = out.entry(u).or_default();
                *e = (e.0 + 1, m.at);
            }
        }
        out
    }

    /// I messaggi da mostrare. Di quello che sta sotto un altro, tra tutti compare solo l'ultimo:
    /// se intanto si è parlato d'altro, così non sfugge.
    pub fn view(&self, v: &View) -> Vec<&Message> {
        let all = self.messages.iter();
        match v {
            View::All if all.clone().all(|m| m.under.is_none()) => all.collect(),
            View::All => {
                let known: HashSet<&str> = all.clone().map(|m| m.id.as_str()).collect();
                let last = self.below();
                let mut out: Vec<&Message> = Vec::new();
                for m in all {
                    let show = match m.under.as_deref().filter(|u| known.contains(u) && *u != m.id) {
                        Some(u) => {
                            let after = out.last().is_some_and(|l| l.id != u);
                            after && m.content != Content::Gone && last.get(u).is_some_and(|l| l.1 == m.at)
                        }
                        None => true,
                    };
                    if show {
                        out.push(m);
                    }
                }
                out
            }
            View::Under(u) => all.filter(|m| m.id == *u || m.under.as_ref() == Some(u)).collect(),
            View::Files => all.filter(|m| matches!(m.content, Content::File { voice: None, .. })).collect(),
            View::Tasks => {
                let mut all: Vec<_> = all.filter(|m| matches!(m.content, Content::Task { .. })).collect();
                // In fondo quelle da fare, dove si guarda per prima cosa.
                all.sort_by_key(|m| m.done.is_none());
                all
            }
        }
    }

    /// Dove si trova un messaggio, per chi adesso guarda `now`.
    pub fn place(&self, id: &str, now: &View) -> View {
        if self.view(now).iter().any(|m| m.id == id && (*now != View::All || self.root(m).is_none())) {
            return now.clone();
        }
        let root = self.find(id).and_then(|m| self.root(m));
        root.map_or(View::All, |r| View::Under(r.into()))
    }

    /// È già passato di qui.
    pub fn knows(&self, id: &str) -> bool {
        self.known.contains(id) || self.find(id).is_some()
    }

    /// Da leggere: numeri di cui avvisare chi li ha scritti, e fin dove si è letto.
    pub fn to_read(&self) -> Option<(Vec<String>, u64)> {
        let ids: Vec<String> = self.new_ones().map(|m| m.id.clone()).take(200).collect();
        let last = self.messages.last()?.at;
        (!ids.is_empty()).then_some((ids, last))
    }

    pub fn apply(&mut self, me: &str, ring: &Ring, l: Line) {
        match l {
            Line::Sent { id, at } => {
                if let Some(m) = self.find_mut(&id) {
                    (m.tick, m.error) = (if m.tick < Tick::Sent { Tick::Sent } else { m.tick }, None);
                    m.at = at;
                    self.messages.sort_by_key(|m| m.at);
                }
            }
            Line::Path { id, path: p } => {
                if let Some(Message { content: Content::File { path, .. }, .. }) = self.find_mut(&id) {
                    *path = Some(p);
                }
            }
            Line::Heard { id, text } => {
                if let Some(m) = self.find_mut(&id) {
                    m.heard = Some(text);
                }
            }
            Line::Read { at } => self.read = self.read.max(at),
            Line::Said { said, far } => self.said(me, ring, said, far),
        }
    }

    fn said(&mut self, me: &str, ring: &Ring, said: Said, far: bool) {
        let sealed = matches!(said.body, Body::Sealed(_));
        let (body, locked) = match ring.unwrap(&said) {
            Ok(b) => (b, None),
            // Una reazione che non si legge non vale la pena di mostrarla.
            Err(_) if !said.body.letter() => return,
            Err(Mystery::NoKey) => (Body::text(""), Some("per leggerlo serve il tuo codice di recupero".to_string())),
            Err(Mystery::Broken(e)) => (Body::text(""), Some(e)),
        };
        if let Some(to) = body.target() {
            self.known.insert(said.id.clone());
            return match self.messages.iter().rposition(|m| m.id == to) {
                Some(i) => touch(&mut self.messages[i], &said, &body),
                None if self.orphans.len() < 5000 => self.orphans.push((said, body)),
                None => {}
            };
        }
        let mine = said.from.tag == me;
        let (mut reply, mut mentions, mut under) = (None, Vec::new(), None);
        let content = match body {
            _ if locked.is_some() => Content::Locked(locked.unwrap()),
            Body::Text { text, reply: r, mentions: m, under: u } => {
                (reply, mentions, under) = (r, m, u);
                Content::Text(text)
            }
            Body::File { name, size, file, key, voice } => Content::File { name, size, file, key, path: None, voice },
            Body::Poll { question, options, many } => Content::Poll { question, options, many },
            Body::Task { text, who, due } => Content::Task { text, who, due },
            Body::New => Content::New,
            Body::Seen { ids, read } => return self.seen(mine, ids, read),
            _ => return,
        };
        if self.find(&said.id).is_some() {
            return;
        }
        let mut m = Message {
            id: said.id,
            from: said.from,
            at: said.at,
            content,
            mine,
            sealed,
            far,
            tick: Tick::Waiting,
            error: None,
            heard: None,
            reply,
            mentions,
            under,
            done: None,
            edited: false,
            pinned: false,
            reactions: BTreeMap::new(),
            votes: BTreeMap::new(),
            stamps: HashMap::new(),
        };
        self.orphans.retain(|(s, b)| {
            let his = b.target() == Some(&m.id);
            if his {
                touch(&mut m, s, b);
            }
            !his
        });
        let at = self.messages.partition_point(|x| x.at <= m.at);
        self.messages.insert(at, m);
    }

    fn seen(&mut self, mine: bool, ids: Vec<String>, read: bool) {
        let tick = if read { Tick::Read } else { Tick::Arrived };
        for id in ids {
            let at = self.find_mut(&id).map(|m| {
                if m.mine && !mine && m.tick < tick {
                    m.tick = tick;
                }
                m.at
            });
            // Letto da un altro mio computer: non è più da leggere nemmeno qui.
            if mine && read {
                self.read = self.read.max(at.unwrap_or(0));
            }
        }
    }
}

/// Qualcosa che riguarda un messaggio.
fn touch(m: &mut Message, said: &Said, body: &Body) {
    let who = &said.from.tag;
    let his = *who == m.from.tag;
    if m.content == Content::Gone {
        return;
    }
    // Il server può scrivere in chiaro quello che vuole: non deve cambiare quello che era cifrato.
    let open = !matches!(said.body, Body::Sealed(_));
    if m.sealed && open && matches!(body, Body::Edit { .. } | Body::React { .. } | Body::Vote { .. }) {
        return;
    }
    match body {
        Body::React { emoji, .. } if m.newer(format!("r{who}"), said.at) => {
            m.reactions.remove(who);
            if !emoji.is_empty() {
                m.reactions.insert(who.clone(), emoji.clone());
            }
        }
        Body::Edit { text, .. } if his && matches!(m.content, Content::Text(_)) && m.newer("e".into(), said.at) => {
            (m.content, m.edited) = (Content::Text(text.clone()), true);
        }
        Body::Delete { .. } if his => {
            m.content = Content::Gone;
            (m.reply, m.pinned, m.error) = (None, false, None);
            m.reactions.clear();
            m.votes.clear();
            m.mentions.clear();
            m.done = None;
        }
        Body::Pin { on, .. } if m.newer("p".into(), said.at) => m.pinned = *on,
        // La può segnare chiunque: vale l'ultimo.
        Body::Vote { picks, .. } if matches!(m.content, Content::Task { .. }) => {
            if m.newer("d".into(), said.at) {
                m.done = (!picks.is_empty()).then(|| who.clone());
            }
        }
        Body::Vote { picks, .. } if m.newer(format!("v{who}"), said.at) => {
            if let Content::Poll { options, many, .. } = &m.content {
                let mut p: Vec<u8> = picks.iter().copied().filter(|p| (*p as usize) < options.len()).collect();
                p.sort_unstable();
                p.dedup();
                p.truncate(if *many { usize::MAX } else { 1 });
                m.votes.insert(who.clone(), p);
            }
        }
        _ => {}
    }
}

/// Chi è nominato nel testo: `@Nome` di una persona del team, o `@tutti`.
pub fn mentions(text: &str, contacts: &[Contact]) -> Vec<String> {
    if !text.contains('@') {
        return Vec::new();
    }
    let low = text.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    if low.contains("@tutti") {
        out.push(EVERYONE.into());
    }
    for c in contacts {
        let full = format!("@{}", c.name.to_lowercase());
        let first = full.split(' ').next().unwrap_or(&full).to_string();
        let alone = |n: &str| {
            low.match_indices(n).any(|(i, _)| !low[i + n.len()..].chars().next().is_some_and(char::is_alphanumeric))
        };
        // Il solo nome vale se è di una persona sola.
        let same = |o: &&Contact| o.name.to_lowercase().split(' ').next() == first.strip_prefix('@');
        let lone = contacts.iter().filter(same).count() == 1;
        if full.len() > 1 && (alone(&full) || lone && alone(&first)) {
            out.push(c.tag.clone());
        }
    }
    out.truncate(50);
    out
}

/// Nomi di chi ha reagito, raggruppati per emoji.
pub fn reactions(m: &Message, names: &HashMap<String, String>) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (tag, e) in &m.reactions {
        let name = names.get(tag).cloned().unwrap_or_else(|| "Qualcuno".into());
        match out.iter_mut().find(|o| o.0 == *e) {
            Some(o) => o.1.push(name),
            None => out.push((e.clone(), vec![name])),
        }
    }
    out
}

/// "120 byte", "3 KB", "1.2 MB".
pub fn size(n: u64) -> String {
    match n {
        0..1_000 => format!("{n} byte"),
        1_000..1_000_000 => format!("{} KB", n / 1000),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use video::chat::{Card, Office};

    fn who(tag: &str) -> Contact {
        Contact { tag: tag.into(), name: tag.to_uppercase() }
    }

    fn line(id: &str, from: &str, at: u64, body: Body) -> Line {
        Line::Said { said: Said { id: id.into(), from: who(from), to: "io".into(), at, body }, far: true }
    }

    #[test]
    fn in_qualsiasi_ordine() {
        let poll = Body::Poll { question: "Q".into(), options: vec!["a".into(), "b".into()], many: false };
        let to = |s: &str| s.to_string();
        let all = [
            line("1", "a", 1, Body::text("uno")),
            line("2", "a", 2, poll),
            line("3", "a", 3, Body::text("tre")),
            line("4", "a", 4, Body::Edit { to: to("1"), text: "vecchio".into() }),
            line("5", "a", 5, Body::Edit { to: to("1"), text: "nuovo".into() }),
            line("6", "b", 6, Body::Edit { to: to("1"), text: "non mio".into() }),
            line("7", "b", 7, Body::React { to: to("1"), emoji: "👍".into() }),
            line("8", "b", 8, Body::Vote { to: to("2"), picks: vec![0] }),
            line("9", "b", 9, Body::Vote { to: to("2"), picks: vec![1, 0, 9] }),
            line("10", "b", 10, Body::Delete { to: to("1") }),
            line("11", "a", 11, Body::Delete { to: to("3") }),
            line("12", "b", 12, Body::Pin { to: to("1"), on: true }),
            line("13", "a", 13, Body::Task { text: "fare".into(), who: Some(to("b")), due: None }),
            line("14", "b", 14, Body::Vote { to: to("13"), picks: vec![0] }),
            line("15", "a", 15, Body::Vote { to: to("13"), picks: vec![] }),
            line("16", "c", 16, Body::Vote { to: to("13"), picks: vec![0] }),
            line(
                "17",
                "b",
                17,
                Body::Text { text: "sotto".into(), reply: Some(to("1")), mentions: vec![], under: Some(to("1")) },
            ),
        ];
        let ring = Ring::new("io");
        let run = |all: Vec<Line>| {
            let mut t = Thread::default();
            all.into_iter().for_each(|l| t.apply("io", &ring, l));
            t
        };
        let mut back = all.to_vec();
        back.reverse();
        for t in [run(all.to_vec()), run(back)] {
            let m = &t.messages;
            assert_eq!(m.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["1", "2", "3", "13", "17"]);
            assert_eq!((&m[0].content, m[0].edited, m[0].pinned), (&Content::Text("nuovo".into()), true, true));
            assert_eq!(m[0].reactions["b"], "👍");
            assert_eq!((m[1].count(0), m[1].count(1)), (1, 0), "una risposta sola: la prima delle due");
            assert_eq!(m[2].content, Content::Gone);
            assert_eq!(m[3].done.as_deref(), Some("c"), "vale l'ultimo che la segna");
            let ids = |v: View| t.view(&v).iter().map(|m| m.id.clone()).collect::<Vec<_>>().concat();
            assert_eq!(
                (t.below()["1"].0, ids(View::All), ids(View::Under(to("1")))),
                (1, "1231317".into(), "117".into())
            );
            assert_eq!((ids(View::Tasks), ids(View::Files)), ("13".into(), "".into()));
            assert_eq!(t.place("17", &View::All), View::Under(to("1")));
            assert_eq!(t.place("1", &View::Under(to("1"))), View::Under(to("1")));
            assert_eq!(t.place("2", &View::Under(to("1"))), View::All);
            assert_eq!(t.unread(), 4, "un messaggio eliminato non è da leggere");
        }
    }

    #[test]
    fn chi_e_nominato() {
        let c = |tag: &str, name: &str| Contact { tag: tag.into(), name: name.into() };
        let all = [c("1", "Anna Prova"), c("2", "Bruno Prova"), c("3", "Bruno Rossi")];
        assert_eq!(mentions("ciao @anna, tutto bene?", &all), ["1"]);
        assert_eq!(mentions("@Bruno Rossi guarda", &all), ["3"]);
        assert!(mentions("@bruno quale?", &all).is_empty() && mentions("a@annabella.it", &all).is_empty());
        assert_eq!(mentions("@Tutti!", &all), [EVERYONE]);
    }

    #[test]
    fn cifrato_senza_chiave() {
        let ring = Ring::new("io");
        let s = video::chat::Sealed { letter: true, ..Default::default() };
        let mut t = Thread::default();
        t.apply("io", &ring, line("1", "a", 1, Body::Sealed(s.clone())));
        t.apply("io", &ring, line("2", "a", 1, Body::Sealed(video::chat::Sealed { letter: false, ..s })));
        assert!(matches!(&t.messages[..], [Message { content: Content::Locked(_), sealed: true, .. }]));
        assert_eq!(t.unread(), 1);
    }

    #[test]
    fn in_chiaro_non_si_tocca_un_messaggio_cifrato() {
        let key = |tag: &str| {
            let mut r = Ring::new(tag);
            r.unlock(&crate::new_code());
            r
        };
        let (mut a, mut b) = (key("a"), key("io"));
        let card = |r: &Ring, tag: &str| Card { tag: tag.into(), key: r.public().unwrap(), ..Card::default() };
        let o = Office { cards: vec![card(&a, "a"), card(&b, "io")], ..Office::default() };
        a.learn(&o);
        b.learn(&o);
        let mut t = Thread::default();
        let wrap = |id: &str, b: Body| a.wrap(&o, "io", id, &b).unwrap();
        t.apply("io", &b, line("1", "a", 1, wrap("1", Body::text("vero"))));
        let edit = |s: &str| Body::Edit { to: "1".into(), text: s.into() };
        t.apply("io", &b, line("2", "a", 2, edit("falso")));
        t.apply("io", &b, line("3", "a", 3, Body::React { to: "1".into(), emoji: "👍".into() }));
        assert_eq!((&t.messages[0].content, t.messages[0].reactions.len()), (&Content::Text("vero".into()), 0));
        t.apply("io", &b, line("4", "a", 4, wrap("4", edit("corretto"))));
        assert_eq!(t.messages[0].content, Content::Text("corretto".into()));
        // Anche con la cifratura spenta la risposta a un messaggio cifrato resta cifrata.
        let r = Body::React { to: "1".into(), emoji: "👍".into() };
        assert!(matches!(b.dress(&o, Some(&t), "a", "5", &r), Ok(Body::Sealed(_))));
        assert_eq!(b.dress(&o, None, "a", "5", &r), Ok(r));
    }
}
