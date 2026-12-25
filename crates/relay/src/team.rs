//! Il team: chi è collegato, chi trasmette, e i messaggi piccoli e urgenti tra loro.
//! Il video non passa di qui: una trasmissione del team è una stanza con nome e PIN casuali,
//! che il server rivela solo a chi può vederla.

use crate::gate::Pass;
use crate::oidc::{Denied, User, Verifier};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{channel, Sender};
use tokio::time::{interval, interval_at, timeout};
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
}

pub struct Team {
    pub verifier: Option<Arc<Verifier>>,
    recheck: Duration,
    linger: Duration,
    inner: Mutex<Inner>,
}

fn text(m: &Tell) -> Message {
    Message::text(json(m))
}

fn secret() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn sane(at: [f32; 2]) -> bool {
    at.iter().all(|v| (0.0..=1.0).contains(v))
}

impl Live {
    fn visible(&self, org: &str, me: &Person) -> bool {
        let chosen = self.only.is_empty() || self.only.contains(&me.tag) || self.share.by.id == me.id;
        self.live && self.org == org && chosen
    }

    fn owned(&self, s: &Session) -> bool {
        self.org == s.org && self.share.by.id == s.me.id && self.device == s.device && s.kind == Kind::Window
    }
}

impl Inner {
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
        for s in self.sessions.values() {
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
            l.share.control = l.share.control.filter(|c| here && g.iter().any(|g| g.person == *c));
            // Anche chi guarda senza dirlo deve comparire.
            for p in l.watching.keys() {
                if !g.iter().any(|g| g.person == *p) {
                    g.push(Guest { person: *p, mic: false, recording: false });
                }
            }
            g.sort_by_key(|g| g.person);
            l.share.guests = g;
        }
        let mut dead = Vec::new();
        let mut people: HashMap<&str, String> = HashMap::new();
        for s in self.sessions.values() {
            people.entry(&s.org).or_insert_with(|| {
                let mut p: Vec<Person> =
                    self.sessions.values().filter(|o| o.org == s.org).map(|o| o.me.clone()).collect();
                p.sort_by_key(|p| (p.name.to_lowercase(), p.id));
                p.dedup_by_key(|p| p.id);
                json(&Tell::People { people: p })
            });
        }
        let mut updates = Vec::new();
        for (id, s) in &self.sessions {
            let mut shares: Vec<Share> =
                self.shares.values().filter(|l| l.visible(&s.org, &s.me)).map(|l| l.share.clone()).collect();
            shares.iter_mut().for_each(|x| x.pin.clone_from(&s.ticket));
            shares.sort_by_key(|s| s.id);
            let mut out = Vec::new();
            if s.kind == Kind::Agent {
                shares.iter_mut().for_each(|s| (s.guests, s.control) = (Vec::new(), None));
                let open = self
                    .sessions
                    .values()
                    .any(|o| o.kind == Kind::Window && o.me.id == s.me.id && o.org == s.org && o.device == s.device);
                out.push(json(&Tell::Window { open }));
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
        let free = matches!(
            ask,
            Ask::Leave { .. }
                | Ask::Mic { on: false, .. }
                | Ask::Recording { .. }
                | Ask::OpenLink { on: false, .. }
                | Ask::LetControl { person: None, .. }
                | Ask::Point { .. }
                | Ask::Input { .. }
        );
        if !free && !self.afford(id) {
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
                let mine = self.shares.values().filter(|l| l.org == s.org && l.share.by.id == me.id).count();
                if mine >= MAX_SHARES {
                    let message = "stai già trasmettendo troppi schermi".into();
                    return self.send(id, &Tell::Refused { message });
                }
                let (org, device, ticket) = (s.org.clone(), s.device.clone(), s.ticket.clone());
                // Casuale: dopo un riavvio del server un vecchio numero non deve indicare un altro schermo.
                let fresh = |n: &u32| *n != 0 && !self.shares.contains_key(n);
                let number = std::iter::repeat_with(rand::random).find(fresh).unwrap();
                let share = Share {
                    id: number,
                    by: me,
                    title: title.chars().filter(|c| !c.is_control()).take(120).collect(),
                    room: format!("team-{}", secret()),
                    pin: secret(),
                    guests: Vec::new(),
                    control: None,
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
                self.sessions.get_mut(&id).unwrap().joined.insert(share, Here::default());
                self.refresh();
            }
            Ask::Leave { share } if joined(&share) => {
                self.sessions.get_mut(&id).unwrap().joined.remove(&share);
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
            Ask::LetControl { share, person }
                if owner(&share) && self.shares.get(&share).is_some_and(|l| l.share.control != person) =>
            {
                self.shares.get_mut(&share).unwrap().share.control = person;
                self.refresh();
            }
            // Chi guarda può sempre restituire il controllo.
            Ask::LetControl { share, person: None }
                if self
                    .shares
                    .get(&share)
                    .is_some_and(|l| l.visible(&s.org, &s.me) && l.share.control == Some(me.id)) =>
            {
                self.shares.get_mut(&share).unwrap().share.control = None;
                self.refresh();
            }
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
                if joined(&share) && self.shares.get(&share).is_some_and(|l| l.share.control == Some(me.id)) =>
            {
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
        Self { verifier, recheck: cfg.recheck, linger: cfg.linger, inner: Mutex::default() }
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
        i.shares.retain(|_, l| l.org != org || l.share.by.id != person);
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
        let tag = hash.as_ref()[..12].iter().map(|b| format!("{b:02x}")).collect();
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
        let s = Session { org: u.org, me, device, kind, tx, joined, sent: String::new(), ticket, budget };
        i.sessions.insert(id, s);
        i.refresh();
        id
    }

    fn leave(&self, id: u64) {
        let mut i = self.inner.lock().unwrap();
        i.forget(id);
        i.refresh();
    }
}

async fn refuse(mut ws: WebSocket, message: String, again: bool) {
    let _ = ws.send(text(&Tell::Error { message, again })).await;
    let _ = ws.send(Message::Close(None)).await;
}

pub async fn run(team: Arc<Team>, verifier: Arc<Verifier>, mut ws: WebSocket, pass: Pass) {
    let hello = match timeout(Duration::from_secs(5), ws.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => parse(&t),
        _ => return,
    };
    let Ok(Ask::Hello { version, id_token, access_token, device, kind }) = hello else {
        return refuse(ws, "primo messaggio non valido".into(), false).await;
    };
    if version != TEAM_VERSION || device.len() > 64 {
        return refuse(ws, "versione diversa: aggiorna l'app".into(), false).await;
    }
    let user = match verifier.check(&id_token, &access_token).await {
        Ok(u) => u,
        Err(Denied::Login(m)) => return refuse(ws, m, true).await,
        Err(Denied::Role(m)) => return refuse(ws, m, false).await,
        Err(Denied::Unavailable(_)) => return, // chi chiama riprova da solo
    };
    drop(pass);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let expiry = tokio::time::sleep(Duration::from_secs(user.expires.saturating_sub(now).min(7 * 24 * 3600)));
    tokio::pin!(expiry);
    let (sub, expires) = (user.sub.clone(), user.expires);
    let (tx, mut out) = channel(QUEUE);
    let id = team.enter(user, device, kind, tx);
    let (mut sink, mut stream) = ws.split();
    let mut ping = interval(PING);
    let mut recheck = interval_at(tokio::time::Instant::now() + team.recheck, team.recheck);
    let (mut heard, mut second, mut count) = (Instant::now(), Instant::now(), 0);
    loop {
        let m = tokio::select! {
            m = stream.next() => {
                heard = Instant::now();
                if second.elapsed() > Duration::from_secs(1) {
                    (second, count) = (Instant::now(), 0);
                }
                count += 1;
                match m {
                    Some(Ok(_)) if count > MESSAGES_PER_SECOND => {}
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(a) = parse(&t) {
                            team.inner.lock().unwrap().handle(id, a);
                        }
                    }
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
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE { break }
                Message::Ping(Bytes::new())
            }
            _ = &mut expiry => {
                let _ = sink.send(text(&Tell::Error { message: "accesso scaduto".into(), again: true })).await;
                break;
            }
            _ = recheck.tick() => {
                let error = match verifier.user(&sub, expires, &access_token).await {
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
    team.leave(id);
}
