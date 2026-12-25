//! Il team: chi è collegato, chi trasmette, e i messaggi piccoli e urgenti tra loro.
//! Il video non passa di qui: una trasmissione del team è una stanza con nome e PIN casuali,
//! che il server rivela solo a chi può vederla.

use crate::files::Files;
use crate::gate::Pass;
use crate::mail::{valid, Mail, News};
use crate::oidc::{Denied, User, Verifier};
use crate::post::{Inbox, Post};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{channel, Receiver, Sender};
use tokio::time::{interval, interval_at, timeout};
use video::chat::*;
use video::team::*;

/// Da fermi deve passare quasi nulla: basta a tenere aperti proxy e router.
const PING: Duration = Duration::from_secs(50);
const SILENCE: Duration = Duration::from_secs(120);
/// Quanto vale il permesso di trasmettere, prima di iniziare.
const GRANT: Duration = Duration::from_secs(180);
const QUEUE: usize = 256;
/// Oltre questi messaggi in coda la voce si butta: in ritardo non serve più.
const VOICE_QUEUE: usize = 25;
const MAX_SHARES: usize = 4;
const MESSAGES_PER_SECOND: u32 = 400;
/// Per i messaggi che costano a tutti gli altri: elenchi da rimandare, domande, disegni.
const COSTLY_PER_SECOND: f32 = 10.0;
const COSTLY_BURST: f32 = 30.0;
const MAX_SESSIONS: usize = 8;
/// Quanti possono comandare insieme lo stesso computer.
const MAX_HANDS: usize = 8;
/// Una chiamata vuota resta aperta un po': chi è caduto la ritrova.
const EMPTY: Duration = Duration::from_secs(60);
const DAY: u64 = 24 * 3600;
/// Chi entra dal link di una riunione. Quelli veri sono solo cifre e lettere fino alla f.
const GUEST: &str = "ospite-";
const MAX_GUESTS: usize = 200;
const MAX_MEETINGS: usize = 300;
const MAX_EMAILS: usize = 50;

#[derive(Clone, Copy, Default)]
struct Here {
    mic: bool,
    recording: bool,
}

struct Session {
    org: String,
    me: Person,
    device: String,
    kind: Kind,
    tx: Sender<Message>,
    /// Trasmissioni seguite, e cosa ci fa.
    joined: HashMap<u32, Here>,
    /// Ultimo elenco mandato, per non ripeterlo uguale.
    sent: String,
    ticket: String,
    budget: (f32, Instant),
    /// Ha aperto la posta; vero se salva i messaggi.
    chat: Option<bool>,
}

/// Dove arriva la posta di una persona, anche quando non è collegata.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Home {
    org: String,
    tag: String,
    name: String,
    /// Una casella per computer, e l'ultima volta che si è visto.
    boxes: HashMap<String, u64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Planned {
    org: String,
    meeting: Meeting,
}

/// Quello che resta dopo un riavvio, se c'è una cartella dove metterlo.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    homes: Vec<Home>,
    meetings: Vec<Planned>,
}

/// Il PIN personale per il video, uno per computer.
struct Ticket {
    org: String,
    me: Person,
    device: String,
    sessions: usize,
    left: Instant,
}

impl Ticket {
    fn valid(&self, linger: Duration) -> bool {
        self.sessions > 0 || self.left.elapsed() < linger
    }
}

struct Live {
    org: String,
    device: String,
    key: String,
    /// Quello di chi trasmette: se scade, finisce anche la trasmissione.
    ticket: String,
    only: Vec<String>,
    /// PIN del link aperto a tutti, se chi trasmette lo ha acceso. Ogni volta è nuovo.
    link: Option<String>,
    /// È una chiamata: voce e basta, senza video suo.
    call: bool,
    /// Riunione a cui appartiene.
    meeting: Option<String>,
    /// Schermo mostrato dentro una chiamata: compare solo a chi c'è.
    within: Option<u32>,
    /// Da quando in chiamata non c'è nessuno.
    empty: Option<Instant>,
    /// Chi riceve il video, con quanti collegamenti.
    watching: HashMap<u32, usize>,
    live: bool,
    since: Instant,
    share: Share,
}

#[derive(Default)]
struct Inner {
    next: u64,
    ids: HashMap<(String, String), u32>,
    sessions: HashMap<u64, Session>,
    shares: HashMap<u32, Live>,
    tickets: HashMap<String, Ticket>,
    homes: Vec<Home>,
    meetings: Vec<Planned>,
}

pub struct Team {
    pub verifier: Option<Arc<Verifier>>,
    recheck: Duration,
    linger: Duration,
    pub post: Post,
    pub files: Files,
    mail: Option<Arc<Mail>>,
    data: Option<PathBuf>,
    saving: Mutex<()>,
    /// Diverso a ogni avvio.
    boot: String,
    inner: Mutex<Inner>,
}

fn text(m: &Tell) -> Message {
    Message::text(json(m))
}

fn secret() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Nome della casella: non dice di chi è. Senza computer è quella di chi usa solo il browser.
fn mailbox(org: &str, tag: &str, device: &str) -> String {
    let all = format!("{org}\n{tag}\n{device}");
    format!("posta.{}", hex(&ring::digest::digest(&ring::digest::SHA256, all.as_bytes()).as_ref()[..16]))
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().into()
}

/// La riunione in cui è ospite.
fn guest_of(tag: &str) -> Option<&str> {
    tag.strip_prefix(GUEST)?.split('-').next()
}

fn sane(at: [f32; 2]) -> bool {
    at.iter().all(|v| (0.0..=1.0).contains(v))
}

impl Live {
    fn visible(&self, org: &str, me: &Person) -> bool {
        let chosen = match guest_of(&me.tag) {
            Some(m) => self.meeting.as_deref() == Some(m),
            None => self.only.is_empty() || self.only.contains(&me.tag) || self.share.by.id == me.id,
        };
        self.live && self.org == org && chosen
    }

    fn owned(&self, s: &Session) -> bool {
        self.org == s.org && self.share.by.id == s.me.id && self.device == s.device && s.kind == Kind::Window
    }
}

impl Planned {
    fn visible(&self, org: &str, tag: &str) -> bool {
        let m = &self.meeting;
        self.org == org
            && guest_of(tag).is_none()
            && (m.invited.is_empty() || m.by.tag == tag || m.invited.iter().any(|t| t == tag))
    }
}

impl Inner {
    fn present(&self, share: u32, org: &str, person: u32) -> bool {
        self.sessions.values().any(|s| s.org == org && s.me.id == person && s.joined.contains_key(&share))
    }

    /// Chiude le chiamate rimaste vuote, e con loro escono gli ospiti.
    fn sweep(&mut self) {
        let over: Vec<u32> = self
            .shares
            .iter()
            .filter(|(_, l)| l.call && l.empty.is_some_and(|t| t.elapsed() > EMPTY))
            .map(|(id, _)| *id)
            .collect();
        for id in over {
            self.hang_up(id);
        }
    }

    fn hang_up(&mut self, id: u32) {
        let Some(l) = self.shares.remove(&id) else { return };
        self.sessions.values_mut().for_each(|s| _ = s.joined.remove(&id));
        if let Some(m) = l.meeting {
            self.dismiss(&m);
        }
    }

    /// Manda via gli ospiti di una riunione, video compreso.
    fn dismiss(&mut self, meeting: &str) {
        self.sessions.retain(|_, s| guest_of(&s.me.tag) != Some(meeting));
        self.tickets.retain(|_, t| guest_of(&t.me.tag) != Some(meeting));
    }

    /// Entra in una chiamata, uscendo da quella di prima.
    fn enter_call(&mut self, id: u64, call: u32) {
        let old: Vec<u32> = match self.sessions.get(&id) {
            Some(s) => {
                s.joined.keys().filter(|j| **j != call && self.shares.get(j).is_some_and(|l| l.call)).copied().collect()
            }
            None => return,
        };
        let s = self.sessions.get_mut(&id).unwrap();
        old.iter().for_each(|o| _ = s.joined.remove(o));
        s.joined.entry(call).or_default();
        old.into_iter().for_each(|o| self.if_empty(o));
    }

    /// Chi esce per ultimo chiude.
    fn if_empty(&mut self, call: u32) {
        let inside = self.sessions.values().any(|s| s.joined.contains_key(&call) && guest_of(&s.me.tag).is_none());
        if !inside && self.shares.get(&call).is_some_and(|l| l.call) {
            self.hang_up(call);
        }
    }

    fn call(&mut self, id: u64, title: String, only: Vec<String>, meeting: Option<String>) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (org, me, device, ticket) = (s.org.clone(), s.me.clone(), s.device.clone(), s.ticket.clone());
        let (title, only) = match &meeting {
            None => (clean(&title, 120), only),
            Some(m) => {
                let Some(p) = self.meetings.iter().find(|p| p.meeting.id == *m && p.visible(&org, &me.tag)) else {
                    return self.send(id, &Tell::Refused { message: "questa riunione non c'è più".into() });
                };
                let mut only = p.meeting.invited.clone();
                if !only.is_empty() {
                    only.push(p.meeting.by.tag.clone());
                }
                (p.meeting.title.clone(), only)
            }
        };
        let open = self.shares.values().find(|l| l.call && l.org == org && meeting.is_some() && l.meeting == meeting);
        let call = match open {
            Some(l) => l.share.id,
            None => {
                let number = self.number();
                let share = Share {
                    id: number,
                    by: me,
                    title,
                    // Nessuno trasmette qui: nome e PIN servono solo a non combaciare con nulla.
                    room: format!("call-{}", secret()),
                    pin: secret(),
                    guests: Vec::new(),
                    control: Vec::new(),
                };
                let live = Live {
                    org,
                    device,
                    key: secret(),
                    ticket,
                    only,
                    link: None,
                    call: true,
                    meeting,
                    within: None,
                    empty: None,
                    watching: HashMap::new(),
                    live: true,
                    since: Instant::now(),
                    share,
                };
                self.shares.insert(number, live);
                number
            }
        };
        self.enter_call(id, call);
        self.send(id, &Tell::Called { share: call });
        self.refresh();
    }

    /// Casuale: dopo un riavvio del server un vecchio numero non deve indicare un altro schermo.
    fn number(&self) -> u32 {
        let fresh = |n: &u32| *n != 0 && !self.shares.contains_key(n);
        std::iter::repeat_with(rand::random).find(fresh).unwrap()
    }

    fn home(&mut self, org: &str, tag: &str) -> &mut Home {
        let at = self.homes.iter().position(|h| h.org == org && h.tag == tag).unwrap_or_else(|| {
            self.homes.push(Home { org: org.into(), tag: tag.into(), ..Home::default() });
            self.homes.len() - 1
        });
        &mut self.homes[at]
    }

    fn saved(&self) -> Saved {
        Saved { homes: self.homes.clone(), meetings: self.meetings.clone() }
    }

    /// Un client che non legge più viene scollegato: rientrerà con lo stato aggiornato.
    fn send(&mut self, id: u64, m: &Tell) {
        if self.sessions.get(&id).is_some_and(|s| s.tx.try_send(text(m)).is_err()) {
            self.forget(id);
        }
    }

    fn forget(&mut self, id: u64) {
        let Some(s) = self.sessions.remove(&id) else { return };
        if let Some(t) = self.tickets.get_mut(&s.ticket) {
            t.sessions -= 1;
            t.left = Instant::now();
        }
    }

    /// Vero se il messaggio sta nel limite di chi lo manda.
    fn afford(&mut self, id: u64) -> bool {
        let Some(s) = self.sessions.get_mut(&id) else { return false };
        let (left, at) = s.budget;
        let left = (left + at.elapsed().as_secs_f32() * COSTLY_PER_SECOND).min(COSTLY_BURST);
        s.budget = (if left >= 1.0 { left - 1.0 } else { left }, Instant::now());
        left >= 1.0
    }

    fn refresh(&mut self) {
        // Il controllo decade se chi lo aveva se n'è andato.
        let mut guests: HashMap<u32, Vec<Guest>> = HashMap::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        for s in self.sessions.values() {
            names.insert(s.me.id, s.me.name.clone());
            for (share, here) in &s.joined {
                let list = guests.entry(*share).or_default();
                match list.iter_mut().find(|g| g.person == s.me.id) {
                    Some(g) => (g.mic, g.recording) = (g.mic | here.mic, g.recording | here.recording),
                    None => list.push(Guest { person: s.me.id, mic: here.mic, recording: here.recording }),
                }
            }
        }
        for (id, l) in &mut self.shares {
            let mut g = guests.remove(id).unwrap_or_default();
            let here = self.sessions.values().any(|s| l.owned(s));
            l.share.control.retain(|c| here && g.iter().any(|g| g.person == *c));
            // Anche chi guarda senza dirlo deve comparire.
            for p in l.watching.keys() {
                if !g.iter().any(|g| g.person == *p) {
                    g.push(Guest { person: *p, mic: false, recording: false });
                }
            }
            g.sort_by_key(|g| g.person);
            l.empty = if g.is_empty() { l.empty.or(Some(Instant::now())) } else { None };
            l.share.guests = g;
        }
        let mut dead = Vec::new();
        let mut people: HashMap<&str, String> = HashMap::new();
        for s in self.sessions.values() {
            people.entry(&s.org).or_insert_with(|| {
                let mut p: Vec<Person> = self
                    .sessions
                    .values()
                    .filter(|o| o.org == s.org && guest_of(&o.me.tag).is_none())
                    .map(|o| o.me.clone())
                    .collect();
                p.sort_by_key(|p| (p.name.to_lowercase(), p.id));
                p.dedup_by_key(|p| p.id);
                json(&Tell::People { people: p })
            });
        }
        let mut contacts: HashMap<&str, Vec<Contact>> = HashMap::new();
        for h in &self.homes {
            contacts.entry(&h.org).or_default().push(Contact { tag: h.tag.clone(), name: h.name.clone() });
        }
        contacts.values_mut().for_each(|c| c.sort_by_key(|c| (c.name.to_lowercase(), c.tag.clone())));
        let mut updates = Vec::new();
        for (id, s) in &self.sessions {
            let mut shares: Vec<Share> = self
                .shares
                .values()
                .filter(|l| !l.call && l.visible(&s.org, &s.me))
                .filter(|l| {
                    let inside = |c| l.share.by.id == s.me.id || self.present(c, &s.org, s.me.id);
                    l.within.is_none_or(inside)
                })
                .map(|l| l.share.clone())
                .collect();
            shares.iter_mut().for_each(|x| x.pin.clone_from(&s.ticket));
            shares.sort_by_key(|s| s.id);
            let mut out = Vec::new();
            let guest = guest_of(&s.me.tag).is_some();
            if guest || s.chat.is_some() {
                let mut calls: Vec<Call> = self
                    .shares
                    .values()
                    .filter(|l| l.call && l.visible(&s.org, &s.me))
                    .map(|l| {
                        let name = |p: u32| names.get(&p).cloned().unwrap_or_default();
                        let people = l.share.guests.iter().map(|g| Caller {
                            person: g.person,
                            name: name(g.person),
                            mic: g.mic,
                            recording: g.recording,
                        });
                        Call {
                            id: l.share.id,
                            title: l.share.title.clone(),
                            by: l.share.by.clone(),
                            meeting: l.meeting.clone(),
                            ring: l.meeting.is_none() && !l.only.is_empty(),
                            people: people.collect(),
                        }
                    })
                    .collect();
                calls.sort_by_key(|c| c.id);
                out.push(json(&Tell::Calls { calls }));
            }
            if s.chat.is_some() {
                let mine = self.meetings.iter().filter(|p| p.visible(&s.org, &s.me.tag));
                let mut meetings: Vec<Meeting> = mine.map(|p| p.meeting.clone()).collect();
                meetings.sort_by_key(|m| (m.start, m.id.clone()));
                meetings.iter_mut().filter(|m| m.by.tag != s.me.tag).for_each(|m| m.emails.clear());
                out.push(json(&Tell::Meetings { meetings }));
                if s.kind == Kind::Window {
                    let contacts = contacts.get(s.org.as_str()).cloned().unwrap_or_default();
                    out.push(json(&Tell::Contacts { contacts }));
                }
            }
            if s.kind == Kind::Agent {
                shares.iter_mut().for_each(|s| (s.guests, s.control) = (Vec::new(), Vec::new()));
                let open = self
                    .sessions
                    .values()
                    .any(|o| o.kind == Kind::Window && o.me.id == s.me.id && o.org == s.org && o.device == s.device);
                out.push(json(&Tell::Window { open }));
            } else if guest {
                out.push(json(&Tell::People { people: Vec::new() }));
            } else {
                out.push(people[s.org.as_str()].clone());
            }
            out.push(json(&Tell::Shares { shares }));
            let now = out.concat();
            if now != s.sent {
                if out.into_iter().any(|m| s.tx.try_send(Message::text(m)).is_err()) {
                    dead.push(*id);
                }
                updates.push((*id, now));
            }
        }
        for (id, now) in updates {
            self.sessions.get_mut(&id).unwrap().sent = now;
        }
        if !dead.is_empty() {
            dead.into_iter().for_each(|d| self.forget(d));
            self.refresh();
        }
    }

    /// Le finestre di chi trasmette, sul computer da cui trasmette.
    fn owners(&self, share: u32) -> Vec<u64> {
        let Some(l) = self.shares.get(&share) else { return Vec::new() };
        self.sessions.iter().filter(|(_, s)| l.owned(s)).map(|(id, _)| *id).collect()
    }

    fn members(&self, share: u32) -> Vec<u64> {
        self.sessions.iter().filter(|(_, s)| s.joined.contains_key(&share)).map(|(id, _)| *id).collect()
    }

    fn handle(&mut self, id: u64, ask: Ask) {
        // Chiudere, uscire e togliere il controllo valgono sempre; se non cambiano nulla non costano.
        let mut free = matches!(
            ask,
            Ask::Leave { .. }
                | Ask::Mic { on: false, .. }
                | Ask::Recording { .. }
                | Ask::OpenLink { on: false, .. }
                | Ask::Point { .. }
                | Ask::Input { .. }
        );
        free |= matches!(&ask, Ask::LetControl { people, .. } if people.is_empty());
        if !free && !self.afford(id) {
            return;
        }
        // Un ospite ascolta, guarda, parla e indica.
        let allowed = matches!(
            ask,
            Ask::Join { .. } | Ask::Leave { .. } | Ask::Mic { .. } | Ask::Point { .. } | Ask::Draw { .. }
        );
        if !allowed && self.sessions.get(&id).is_some_and(|s| guest_of(&s.me.tag).is_some()) {
            return;
        }
        let Some(s) = self.sessions.get(&id) else { return };
        let (me, joined) = (s.me.clone(), |share: &u32| s.joined.contains_key(share));
        let visible = |share: &u32| self.shares.get(share).is_some_and(|l| l.visible(&s.org, &s.me));
        let owner = |share: &u32| self.shares.get(share).is_some_and(|l| l.owned(s));
        match ask {
            Ask::Hello { .. } => {}
            Ask::Share { title, only } => {
                self.shares.retain(|_, l| l.live || l.since.elapsed() < GRANT);
                let mine = self.shares.values().filter(|l| !l.call && l.org == s.org && l.share.by.id == me.id).count();
                if mine >= MAX_SHARES {
                    let message = "stai già trasmettendo troppi schermi".into();
                    return self.send(id, &Tell::Refused { message });
                }
                let (org, device, ticket) = (s.org.clone(), s.device.clone(), s.ticket.clone());
                let number = self.number();
                // Chi è in chiamata mostra lo schermo a chi è in chiamata.
                let within = s.joined.keys().find_map(|j| self.shares.get(j).filter(|l| l.call));
                let (within, meeting, only) = match within {
                    Some(l) => (Some(l.share.id), l.meeting.clone(), l.only.clone()),
                    None => (None, None, only),
                };
                let share = Share {
                    id: number,
                    by: me,
                    title: clean(&title, 120),
                    room: format!("team-{}", secret()),
                    pin: secret(),
                    guests: Vec::new(),
                    control: Vec::new(),
                };
                let key = secret();
                let reply = Tell::Granted {
                    share: share.id,
                    room: share.room.clone(),
                    pin: share.pin.clone(),
                    key: key.clone(),
                };
                let since = Instant::now();
                let live = Live {
                    org,
                    device,
                    key,
                    ticket,
                    only,
                    link: None,
                    call: false,
                    meeting,
                    within,
                    empty: None,
                    watching: HashMap::new(),
                    live: false,
                    since,
                    share,
                };
                self.shares.insert(live.share.id, live);
                self.send(id, &reply);
            }
            Ask::OpenLink { share, on } if owner(&share) => {
                let l = self.shares.get_mut(&share).unwrap();
                l.link = on.then(|| l.link.take().unwrap_or_else(secret));
                let pin = l.link.clone();
                for to in self.owners(share) {
                    self.send(to, &Tell::Link { share, pin: pin.clone() });
                }
            }
            Ask::Join { share } if visible(&share) && !joined(&share) => {
                if self.shares.get(&share).is_some_and(|l| l.call) {
                    self.enter_call(id, share);
                } else {
                    self.sessions.get_mut(&id).unwrap().joined.insert(share, Here::default());
                }
                self.refresh();
            }
            Ask::Leave { share } if joined(&share) => {
                self.sessions.get_mut(&id).unwrap().joined.remove(&share);
                self.if_empty(share);
                self.refresh();
            }
            Ask::Mic { share, on } if s.joined.get(&share).is_some_and(|h| h.mic != on) => {
                self.sessions.get_mut(&id).unwrap().joined.get_mut(&share).unwrap().mic = on;
                self.refresh();
            }
            Ask::Recording { share, on } if s.joined.get(&share).is_some_and(|h| h.recording != on) => {
                self.sessions.get_mut(&id).unwrap().joined.get_mut(&share).unwrap().recording = on;
                self.refresh();
            }
            Ask::AskVoice { share, person } if joined(&share) => {
                for to in self.members(share) {
                    if self.sessions.get(&to).is_some_and(|s| s.me.id == person) {
                        self.send(to, &Tell::VoiceAsked { share, by: me.clone() });
                    }
                }
            }
            Ask::AskControl { share } if joined(&share) => {
                for to in self.owners(share) {
                    self.send(to, &Tell::ControlAsked { share, by: me.clone() });
                }
            }
            Ask::LetControl { share, people }
                if owner(&share)
                    && people.len() <= MAX_HANDS
                    && self.shares.get(&share).is_some_and(|l| l.share.control != people) =>
            {
                self.shares.get_mut(&share).unwrap().share.control = people;
                self.refresh();
            }
            // Chi guarda può sempre restituire il controllo.
            Ask::LetControl { share, .. }
                if self
                    .shares
                    .get(&share)
                    .is_some_and(|l| !l.owned(s) && l.visible(&s.org, &s.me) && l.share.control.contains(&me.id)) =>
            {
                self.shares.get_mut(&share).unwrap().share.control.retain(|p| *p != me.id);
                self.refresh();
            }
            Ask::Call { title, only, meeting } => self.call(id, title, only, meeting),
            Ask::Point { share, at } if joined(&share) && sane(at) => {
                for to in self.members(share).into_iter().filter(|t| *t != id) {
                    self.send(to, &Tell::Pointed { share, by: me.id, at });
                }
            }
            Ask::Draw { share, shape } if joined(&share) && sane(shape.from) && sane(shape.to) => {
                if shape.text.chars().count() <= 200 {
                    for to in self.owners(share) {
                        self.send(to, &Tell::Drawn { share, by: me.id, shape: shape.clone() });
                    }
                }
            }
            Ask::Input { share, input }
                if joined(&share) && self.shares.get(&share).is_some_and(|l| l.share.control.contains(&me.id)) =>
            {
                // Comandando in più di uno, ognuno vede dov'è l'altro.
                if let Input::Move { at } = input {
                    if sane(at) {
                        for to in self.members(share).into_iter().filter(|t| *t != id) {
                            self.send(to, &Tell::Pointed { share, by: me.id, at });
                        }
                    }
                }
                for to in self.owners(share) {
                    self.send(to, &Tell::Did { share, by: me.id, input: input.clone() });
                }
            }
            _ => {}
        }
    }

    fn voice(&self, id: u64, data: &[u8]) {
        let Ok((v, opus)) = unpack_voice(data) else { return };
        let Some(s) = self.sessions.get(&id).filter(|s| s.joined.get(&v.share).is_some_and(|h| h.mic)) else { return };
        let out = Bytes::from(pack_voice(Voice { by: s.me.id, ..v }, opus));
        for (to, o) in &self.sessions {
            if *to != id && o.joined.contains_key(&v.share) && o.tx.capacity() > QUEUE - VOICE_QUEUE {
                let _ = o.tx.try_send(Message::Binary(out.clone()));
            }
        }
    }
}

impl Team {
    pub fn new(cfg: &crate::Config) -> Self {
        let verifier = cfg.oidc.clone().map(|o| Arc::new(Verifier::new(o)));
        let mail = cfg.smtp.as_ref().and_then(|s| {
            Mail::new(&s.url.0, &s.from, &s.server).map_err(|e| eprintln!("inviti per posta spenti: {e}")).ok()
        });
        let read = cfg.data.as_ref().and_then(|d| std::fs::read(d.join("team.json")).ok());
        let saved: Saved = match read.map(|b| serde_json::from_slice(&b)) {
            Some(Ok(s)) => s,
            None => Saved::default(),
            Some(Err(e)) => {
                // Meglio tenerne una copia che scriverci sopra.
                eprintln!("team.json non si legge ({e}): ne faccio una copia e riparto da vuoto");
                let d = cfg.data.as_ref().unwrap();
                let _ = std::fs::rename(d.join("team.json"), d.join("team.json.rovinato"));
                Saved::default()
            }
        };
        Self {
            verifier,
            recheck: cfg.recheck,
            linger: cfg.linger,
            post: Post::new(cfg.amqp.as_ref().map(|a| a.0.as_str())),
            files: Files::new(cfg.data.as_ref(), cfg.max_file),
            mail: mail.map(Arc::new),
            data: cfg.data.clone(),
            saving: Mutex::default(),
            boot: secret(),
            inner: Mutex::new(Inner { homes: saved.homes, meetings: saved.meetings, ..Inner::default() }),
        }
    }

    /// Scrive caselle e riunioni. Tutto o niente, uno alla volta e sempre l'ultima versione.
    fn save(self: &Arc<Self>) {
        let Some(dir) = self.data.clone() else { return };
        let team = self.clone();
        tokio::task::spawn_blocking(move || {
            let _one = team.saving.lock().unwrap();
            let all = serde_json::to_vec(&team.inner.lock().unwrap().saved()).unwrap();
            let tmp = dir.join("team.json.nuovo");
            let write = || {
                std::fs::create_dir_all(&dir)?;
                let mut o = std::fs::File::options();
                o.write(true).create(true).truncate(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
                std::io::Write::write_all(&mut o.open(&tmp)?, &all)?;
                std::fs::rename(&tmp, dir.join("team.json"))
            };
            if let Err(e) = write() {
                eprintln!("team.json non si salva: {e}");
            }
        });
    }

    /// Apre la posta di una sessione e restituisce la sua casella.
    fn inbox(self: &Arc<Self>, id: u64, keeps: bool) -> Option<(String, Tell)> {
        let mut i = self.inner.lock().unwrap();
        let s = i.sessions.get_mut(&id).filter(|s| guest_of(&s.me.tag).is_none())?;
        s.chat = Some(keeps);
        let (org, me) = (s.org.clone(), s.me.clone());
        let name = mailbox(&org, &me.tag, if keeps { &s.device } else { "" });
        let pass = s.ticket.clone();
        let today = now() / 1000;
        let h = i.home(&org, &me.tag);
        let mut new = h.name != me.name;
        h.name = me.name;
        // Un computer sparito da un mese non ha più una casella.
        h.boxes.retain(|b, seen| *b == name || today.saturating_sub(*seen) < 30 * DAY);
        if keeps {
            new |= h.boxes.insert(name.clone(), today).is_none_or(|old| today - old.min(today) > DAY);
        }
        let ready = Tell::Ready { boot: self.boot.clone(), pass, max_file: self.files.max, mail: self.mail.is_some() };
        i.refresh();
        drop(i);
        if new {
            self.save();
        }
        Some((name, ready))
    }

    /// L'agente riceve la posta solo se su quel computer non c'è una finestra aperta.
    fn listens(&self, id: u64) -> bool {
        let i = self.inner.lock().unwrap();
        let Some(s) = i.sessions.get(&id) else { return false };
        let window = |o: &Session| {
            o.kind == Kind::Window
                && o.chat == Some(true)
                && o.org == s.org
                && o.me.id == s.me.id
                && o.device == s.device
        };
        s.kind == Kind::Window || !i.sessions.values().any(window)
    }

    /// Prepara un messaggio, e dice in quali caselle va messo.
    fn say(&self, id: u64, said: String, to: String, body: Body) -> Result<(Said, Vec<String>), String> {
        let fine = match &body {
            Body::Text { text } => !text.trim().is_empty() && text.chars().count() <= MAX_MESSAGE_CHARS,
            Body::File { name, file, .. } => !name.is_empty() && name.len() <= 255 && file.len() == 32,
            Body::React { to, emoji } => to.len() <= 64 && emoji.len() <= 32,
            Body::Seen { ids, .. } => ids.len() <= 200 && ids.iter().all(|i| i.len() <= 64),
        };
        if !fine || said.is_empty() || said.len() > 64 {
            return Err("messaggio non valido".into());
        }
        let mut i = self.inner.lock().unwrap();
        if !i.afford(id) {
            return Err("troppi messaggi insieme: aspetta un momento".into());
        }
        let s = i.sessions.get(&id).filter(|s| s.chat.is_some()).ok_or("la posta non è aperta")?;
        let own = mailbox(&s.org, &s.me.tag, if s.chat == Some(true) { &s.device } else { "" });
        let known = i.homes.iter().any(|h| h.org == s.org && h.tag == to);
        if to != EVERYONE && !known {
            return Err("questa persona non è nel team".into());
        }
        let mut boxes = HashSet::new();
        for h in i.homes.iter().filter(|h| h.org == s.org && (to == EVERYONE || h.tag == to || h.tag == s.me.tag)) {
            boxes.extend(h.boxes.keys().cloned());
            let browser = i.sessions.values().any(|o| o.chat == Some(false) && o.org == h.org && o.me.tag == h.tag);
            if browser || h.boxes.is_empty() {
                boxes.insert(mailbox(&h.org, &h.tag, ""));
            }
        }
        boxes.remove(&own);
        let boxes: Vec<String> = boxes.into_iter().collect();
        if let Body::File { file, .. } = &body {
            if !self.files.hold(file, &own, &boxes) {
                return Err("il file non è arrivato al server".into());
            }
        }
        let from = Contact { tag: s.me.tag.clone(), name: s.me.name.clone() };
        Ok((Said { id: said, from, to, at: now(), body }, boxes))
    }

    /// La casella di chi ha questo PIN personale, per i file.
    pub fn owner(&self, pass: &str) -> Vec<String> {
        let i = self.inner.lock().unwrap();
        let Some(t) = i.tickets.get(pass).filter(|t| t.valid(self.linger) && guest_of(&t.me.tag).is_none()) else {
            return Vec::new();
        };
        let of = |s: &&Session| s.ticket == pass && s.chat == Some(true);
        let keeps = i.sessions.values().find(of).is_some();
        let (own, browser) = (mailbox(&t.org, &t.me.tag, &t.device), mailbox(&t.org, &t.me.tag, ""));
        if keeps {
            vec![own]
        } else {
            vec![browser]
        }
    }

    /// Crea, cambia o annulla una riunione. Restituisce la posta da spedire.
    fn plan(self: &Arc<Self>, id: u64, m: Meeting, cancel: bool) -> Result<Vec<(Meeting, Vec<String>, News)>, String> {
        let mut i = self.inner.lock().unwrap();
        if !i.afford(id) {
            return Err("troppe richieste insieme".into());
        }
        let s = i.sessions.get(&id).filter(|s| s.chat.is_some()).ok_or("la posta non è aperta")?;
        let (org, by) = (s.org.clone(), Contact { tag: s.me.tag.clone(), name: s.me.name.clone() });
        let today = now() / 1000;
        i.meetings.retain(|p| p.meeting.end() + 30 * DAY > today);
        let old = i.meetings.iter().position(|p| p.org == org && p.meeting.id == m.id && p.meeting.by.tag == by.tag);
        if (cancel || !m.id.is_empty()) && old.is_none() {
            return Err("può cambiarla solo chi l'ha creata".into());
        }
        let news = |m: &Meeting, to: Vec<String>, n| (!to.is_empty()).then(|| (m.clone(), to, n));
        if cancel {
            let mut m = i.meetings.remove(old.unwrap()).meeting;
            m.version += 1;
            let call = i.shares.values().find(|l| l.call && l.meeting.as_ref() == Some(&m.id)).map(|l| l.share.id);
            call.into_iter().for_each(|c| i.hang_up(c));
            i.refresh();
            drop(i);
            self.save();
            let to = m.emails.clone();
            return Ok(news(&m, to, News::Cancelled).into_iter().collect());
        }
        if i.meetings.iter().filter(|p| p.org == org && p.meeting.by.tag == by.tag).count() >= MAX_MEETINGS {
            return Err("hai già troppe riunioni".into());
        }
        let title = clean(&m.title, 120);
        if title.is_empty()
            || !(5..=24 * 60).contains(&m.minutes)
            || m.start > today + 3 * 366 * DAY
            || m.start + DAY < today
        {
            return Err("titolo, giorno o durata non vanno bene".into());
        }
        let mut emails: Vec<String> = m.emails.iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect();
        emails.sort();
        emails.dedup();
        if emails.len() > MAX_EMAILS || !emails.iter().all(|e| valid(e)) {
            return Err(format!("indirizzi non validi, o più di {MAX_EMAILS}"));
        }
        if !emails.is_empty() && self.mail.is_none() {
            return Err("questo server non manda posta: usa il link".into());
        }
        let before = old.map(|o| i.meetings[o].meeting.clone());
        // Chi è invitato per posta entra dal link: senza, l'invito non servirebbe.
        let link = m.link.is_some() || !emails.is_empty();
        let link = link.then(|| before.as_ref().and_then(|b| b.link.clone()).unwrap_or_else(secret));
        let new = Meeting {
            id: before.as_ref().map_or_else(secret, |b| b.id.clone()),
            title,
            note: m.note.chars().filter(|c| *c == '\n' || !c.is_control()).take(2000).collect(),
            by,
            start: m.start,
            minutes: m.minutes,
            invited: m.invited.into_iter().filter(|t| t.len() <= 64).take(500).collect(),
            emails,
            link,
            version: before.as_ref().map_or(0, |b| b.version + 1),
        };
        if new.link.is_none() {
            i.dismiss(&new.id);
        }
        match old {
            Some(o) => i.meetings[o].meeting = new.clone(),
            None => i.meetings.push(Planned { org, meeting: new.clone() }),
        }
        i.refresh();
        drop(i);
        self.save();
        let was = before.map(|b| b.emails).unwrap_or_default();
        let (known, fresh): (Vec<_>, Vec<_>) = new.emails.iter().cloned().partition(|e| was.contains(e));
        let gone = was.into_iter().filter(|e| !new.emails.contains(e)).collect();
        let all = [news(&new, fresh, News::New), news(&new, known, News::Changed), news(&new, gone, News::Cancelled)];
        Ok(all.into_iter().flatten().collect())
    }

    /// Fa entrare chi ha il link di una riunione già iniziata.
    fn guest(&self, name: &str, meeting: &str, pin: &str, tx: Sender<Message>) -> Result<u64, (String, bool)> {
        let name = clean(name, 40);
        if name.is_empty() {
            return Err(("scrivi il tuo nome".into(), false));
        }
        let (org, call) = {
            let i = self.inner.lock().unwrap();
            let right = |p: &&Planned| {
                p.meeting.id == meeting && p.meeting.link.as_ref().is_some_and(|k| crate::room::same(k, pin))
            };
            let Some(p) = i.meetings.iter().find(right) else {
                return Err(("questo link non vale più".into(), false));
            };
            let call = i.shares.values().find(|l| l.call && l.meeting.as_deref() == Some(meeting));
            let Some(l) = call.filter(|l| l.empty.is_none()) else {
                return Err(("la riunione non è ancora iniziata".into(), true));
            };
            if i.sessions.values().filter(|s| guest_of(&s.me.tag) == Some(meeting)).count() >= MAX_GUESTS {
                return Err(("la riunione è piena".into(), true));
            }
            (p.org.clone(), l.share.id)
        };
        let sub = format!("{GUEST}{meeting}-{:08x}", rand::random::<u32>());
        let u = User { sub, name: format!("{name} (ospite)"), org, org_name: String::new(), expires: 0 };
        let id = self.enter(u, secret(), Kind::Window, tx);
        let mut i = self.inner.lock().unwrap();
        i.enter_call(id, call);
        i.send(id, &Tell::Called { share: call });
        i.refresh();
        Ok(id)
    }

    pub fn online(&self) -> usize {
        self.inner.lock().unwrap().sessions.len()
    }

    /// Vero se il server ha dato a questa persona il permesso di aprire proprio questa stanza.
    pub fn granted(&self, room: &str, pin: &str, key: &str) -> bool {
        let same = crate::room::same;
        self.inner.lock().unwrap().shares.values().any(|l| {
            same(&l.share.room, room)
                && same(&l.share.pin, pin)
                && same(&l.key, key)
                && (l.live || l.since.elapsed() < GRANT)
        })
    }

    /// Vero finché chi trasmette ha ancora accesso.
    pub fn allowed(&self, room: &str) -> bool {
        let i = self.inner.lock().unwrap();
        let l = i.shares.values().find(|l| l.share.room == room);
        l.is_some_and(|l| i.tickets.get(&l.ticket).is_some_and(|t| t.valid(self.linger)))
    }

    pub fn owns(&self, room: &str) -> bool {
        self.inner.lock().unwrap().shares.values().any(|l| l.share.room == room)
    }

    /// Chi è, se con questo PIN personale può vedere la stanza.
    pub fn admits(&self, room: &str, ticket: &str) -> Option<u32> {
        let i = self.inner.lock().unwrap();
        let t = i.tickets.get(ticket).filter(|t| t.valid(self.linger))?;
        i.shares.values().find(|l| l.share.room == room && l.visible(&t.org, &t.me)).map(|_| t.me.id)
    }

    /// Vero finché questo è il PIN del link aperto a tutti.
    pub fn welcomes(&self, room: &str, pin: &str) -> bool {
        let i = self.inner.lock().unwrap();
        let l = i.shares.values().find(|l| l.live && l.share.room == room);
        l.and_then(|l| l.link.as_ref()).is_some_and(|k| crate::room::same(k, pin))
    }

    pub fn watching(&self, room: &str, person: u32, on: bool) {
        let mut i = self.inner.lock().unwrap();
        let Some(l) = i.shares.values_mut().find(|l| l.share.room == room) else { return };
        let n = l.watching.entry(person).or_default();
        *n = if on { *n + 1 } else { n.saturating_sub(1) };
        if *n == 0 {
            l.watching.remove(&person);
        }
        i.refresh();
    }

    /// Accesso tolto davvero, non linea caduta: finisce subito anche il video.
    fn expel(&self, id: u64) {
        let mut i = self.inner.lock().unwrap();
        let Some((org, person)) = i.sessions.get(&id).map(|s| (s.org.clone(), s.me.id)) else { return };
        i.tickets.retain(|_, t| t.org != org || t.me.id != person);
        i.shares.retain(|_, l| l.call || l.org != org || l.share.by.id != person);
        i.sessions.retain(|_, s| s.org != org || s.me.id != person);
        i.refresh();
    }

    pub fn started(&self, room: &str) {
        let mut i = self.inner.lock().unwrap();
        if let Some(l) = i.shares.values_mut().find(|l| l.share.room == room && !l.live) {
            l.live = true;
            i.refresh();
        }
    }

    pub fn ended(&self, room: &str) {
        let mut i = self.inner.lock().unwrap();
        let Some(id) = i.shares.iter().find(|(_, l)| l.share.room == room).map(|(id, _)| *id) else { return };
        i.shares.remove(&id);
        i.sessions.values_mut().for_each(|s| {
            s.joined.remove(&id);
        });
        i.refresh();
    }

    fn enter(&self, u: User, device: String, kind: Kind, tx: Sender<Message>) -> u64 {
        let mut i = self.inner.lock().unwrap();
        i.next += 1;
        let id = i.next;
        let n = i.ids.len() as u32 + 1;
        let hash = ring::digest::digest(&ring::digest::SHA256, format!("{}\n{}", u.org, u.sub).as_bytes());
        // `expires` a zero lo mette solo `guest`: un accesso vero non può fingersi ospite, né il contrario.
        let tag = if u.expires == 0 { u.sub.clone() } else { hex(&hash.as_ref()[..12]) };
        let person = *i.ids.entry((u.org.clone(), u.sub)).or_insert(n);
        let me = Person { id: person, tag, name: u.name };
        let mut same: Vec<u64> =
            i.sessions.iter().filter(|(_, s)| s.org == u.org && s.me.id == person).map(|(id, _)| *id).collect();
        same.sort_unstable();
        for old in same.iter().take((same.len() + 1).saturating_sub(MAX_SESSIONS)) {
            i.forget(*old);
        }
        // Chi torna dopo una pausa ritrova lo stesso PIN, e gli schermi aperti ripartono.
        i.tickets.retain(|_, t| t.valid(Duration::from_secs(24 * 3600)));
        let known = i.tickets.iter().find(|(_, t)| t.org == u.org && t.me.id == person && t.device == device);
        let ticket = known.map_or_else(secret, |(k, _)| k.clone());
        let (org, d, m) = (u.org.clone(), device.clone(), me.clone());
        let new = || Ticket { org, me: m, device: d, sessions: 0, left: Instant::now() };
        i.tickets.entry(ticket.clone()).or_insert_with(new).sessions += 1;
        let _ = tx.try_send(text(&Tell::Welcome { me: me.clone(), team: u.org_name }));
        let (joined, budget) = (HashMap::new(), (COSTLY_BURST, Instant::now()));
        let s = Session { org: u.org, me, device, kind, tx, joined, sent: String::new(), ticket, budget, chat: None };
        i.sessions.insert(id, s);
        i.refresh();
        id
    }

    fn leave(&self, id: u64) {
        let mut i = self.inner.lock().unwrap();
        i.forget(id);
        i.sweep();
        i.refresh();
    }
}

async fn refuse(mut ws: WebSocket, message: String, again: bool) {
    let _ = ws.send(text(&Tell::Error { message, again })).await;
    let _ = ws.send(Message::Close(None)).await;
}

/// Chi è entrato, e come si controlla che possa ancora restare.
struct Access {
    verifier: Arc<Verifier>,
    sub: String,
    expires: u64,
    token: String,
}

pub async fn run(team: Arc<Team>, verifier: Arc<Verifier>, mut ws: WebSocket, pass: Pass) {
    let hello = match timeout(Duration::from_secs(5), ws.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => parse(&t),
        _ => return,
    };
    let (tx, out) = channel(QUEUE);
    let old = "versione diversa: aggiorna l'app";
    let (id, access) = match hello {
        Ok(Ask::Hello { version, id_token, access_token, device, kind }) => {
            if version != TEAM_VERSION || device.len() > 64 {
                return refuse(ws, old.into(), false).await;
            }
            let user = match verifier.check(&id_token, &access_token).await {
                Ok(u) => u,
                Err(Denied::Login(m)) => return refuse(ws, m, true).await,
                Err(Denied::Role(m)) => return refuse(ws, m, false).await,
                Err(Denied::Unavailable(_)) => return, // chi chiama riprova da solo
            };
            let access = Access { verifier, sub: user.sub.clone(), expires: user.expires.max(1), token: access_token };
            (team.enter(User { expires: access.expires, ..user }, device, kind, tx), Some(access))
        }
        Ok(Ask::Guest { version, name, meeting, pin }) => {
            if version != TEAM_VERSION {
                return refuse(ws, old.into(), false).await;
            }
            match team.guest(&name, &meeting, &pin, tx) {
                Ok(id) => (id, None),
                Err((m, again)) => return refuse(ws, m, again).await,
            }
        }
        _ => return refuse(ws, "primo messaggio non valido".into(), false).await,
    };
    drop(pass);
    talk(&team, id, access, ws, out).await;
    team.leave(id);
}

async fn talk(team: &Arc<Team>, id: u64, access: Option<Access>, ws: WebSocket, mut out: Receiver<Message>) {
    let left = |a: &Access| a.expires.saturating_sub(now() / 1000).min(7 * DAY);
    let expiry = tokio::time::sleep(Duration::from_secs(access.as_ref().map_or(DAY / 2, left)));
    tokio::pin!(expiry);
    let (mut sink, mut stream) = ws.split();
    let mut ping = interval(PING);
    let mut recheck = interval_at(tokio::time::Instant::now() + team.recheck, team.recheck);
    let (mut heard, mut second, mut count) = (Instant::now(), Instant::now(), 0);
    // La posta: casella, collegamento se è aperta, e quali messaggi portano un file.
    let mut name: Option<String> = None;
    let mut inbox: Option<Inbox> = None;
    let mut retry = Instant::now();
    let mut files: HashMap<u64, String> = HashMap::new();
    loop {
        match &name {
            Some(n) if team.listens(id) => {
                if inbox.is_none() && retry <= Instant::now() {
                    retry = Instant::now() + Duration::from_secs(5);
                    files.clear();
                    inbox = team.post.open(n).await.map_err(|e| eprintln!("posta: {e}")).ok();
                }
            }
            _ => inbox = None,
        }
        let waiting = name.is_some() && inbox.is_none();
        let m = tokio::select! {
            m = stream.next() => {
                heard = Instant::now();
                if second.elapsed() > Duration::from_secs(1) {
                    (second, count) = (Instant::now(), 0);
                }
                count += 1;
                match m {
                    Some(Ok(_)) if count > MESSAGES_PER_SECOND => {}
                    Some(Ok(Message::Text(t))) => match parse(&t) {
                        Ok(Ask::Inbox { keeps }) => {
                            inbox = None;
                            name = None;
                            retry = Instant::now();
                            // Prima dei messaggi: per i file serve il PIN che c'è qui dentro.
                            if let Some((n, ready)) = team.inbox(id, keeps) {
                                name = Some(n);
                                if !matches!(timeout(Duration::from_secs(10), sink.send(text(&ready))).await, Ok(Ok(()))) { break }
                            }
                        }
                        Ok(Ask::Got { n }) => {
                            if let Some(i) = &mut inbox { i.got(n).await }
                            if let (Some(f), Some(b)) = (files.remove(&n), &name) { team.files.got(&f, b) }
                        }
                        Ok(Ask::Say { id: said, to, body }) => {
                            let r = deliver(team, id, &said, to, body).await;
                            if !matches!(timeout(Duration::from_secs(10), sink.send(text(&r))).await, Ok(Ok(()))) { break }
                        }
                        Ok(Ask::Plan { meeting }) => planned(team, id, meeting, false),
                        Ok(Ask::Cancel { meeting }) => planned(team, id, Meeting { id: meeting, ..Meeting::default() }, true),
                        Ok(a) => team.inner.lock().unwrap().handle(id, a),
                        Err(_) => {}
                    },
                    Some(Ok(Message::Binary(b))) => team.inner.lock().unwrap().voice(id, &b),
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => break,
                }
                continue;
            }
            m = out.recv() => match m {
                Some(m) => m,
                None => break,
            },
            m = next(&mut inbox) => {
                let Some((n, data)) = m else {
                    inbox = None;
                    continue;
                };
                let Ok(said) = parse::<Said>(&data) else {
                    if let Some(i) = &mut inbox { i.got(n).await }
                    continue;
                };
                if let Body::File { file, .. } = &said.body {
                    files.insert(n, file.clone());
                }
                text(&Tell::Said { n, said })
            }
            _ = tokio::time::sleep_until(retry.into()), if waiting => continue,
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE { break }
                let mut i = team.inner.lock().unwrap();
                let before = i.shares.len();
                i.sweep();
                if i.shares.len() != before { i.refresh() }
                Message::Ping(Bytes::new())
            }
            _ = &mut expiry => {
                let _ = sink.send(text(&Tell::Error { message: "accesso scaduto".into(), again: true })).await;
                break;
            }
            _ = recheck.tick(), if access.is_some() => {
                let a = access.as_ref().unwrap();
                let error = match a.verifier.user(&a.sub, a.expires, &a.token).await {
                    Err(Denied::Login(m)) => Tell::Error { message: m, again: true },
                    Err(Denied::Role(m)) => Tell::Error { message: m, again: false },
                    _ => continue,
                };
                // Un token solo vecchio si rinnova: chi non ci riesce perde anche il video dopo `linger`.
                if matches!(error, Tell::Error { again: false, .. }) {
                    team.expel(id);
                }
                let _ = sink.send(text(&error)).await;
                break;
            }
        };
        if !matches!(timeout(Duration::from_secs(10), sink.send(m)).await, Ok(Ok(()))) {
            break;
        }
    }
}

async fn next(inbox: &mut Option<Inbox>) -> Option<(u64, String)> {
    match inbox {
        Some(i) => i.next().await,
        None => std::future::pending().await,
    }
}

/// "Spedito" si dice solo quando il messaggio è in tutte le caselle.
async fn deliver(team: &Team, id: u64, said: &str, to: String, body: Body) -> Tell {
    let fail = |message| Tell::Unsent { id: said.into(), message };
    let (s, boxes) = match team.say(id, said.into(), to, body) {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let data = json(&s);
    for b in boxes {
        if let Err(e) = team.post.put(&b, &data).await {
            return fail(e);
        }
    }
    Tell::Sent { id: s.id, at: s.at }
}

fn planned(team: &Arc<Team>, id: u64, m: Meeting, cancel: bool) {
    let tell = move |team: &Team, message: String, ok| {
        team.inner.lock().unwrap().send(id, &Tell::Planned { message, ok });
    };
    let mail = match team.plan(id, m, cancel) {
        Ok(m) => m,
        Err(e) => return tell(team, e, false),
    };
    let done = if cancel { "Riunione annullata." } else { "Riunione salvata." };
    let Some(post) = team.mail.clone().filter(|_| !mail.is_empty()) else { return tell(team, done.into(), true) };
    let team = team.clone();
    tokio::spawn(async move {
        let mut failed = 0;
        for (m, to, news) in mail {
            failed += post.invite(&m, &to, news).await;
        }
        let ok = failed == 0;
        tell(
            &team,
            if ok { format!("{done} Inviti spediti.") } else { format!("{done} Inviti non partiti: {failed}.") },
            ok,
        );
    });
}
