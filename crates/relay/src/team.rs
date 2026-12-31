//! Il team: chi è collegato, chi trasmette, e i messaggi piccoli e urgenti tra loro.
//! Il video non passa di qui: una trasmissione del team è una stanza con nome e PIN casuali,
//! che il server rivela solo a chi può vederla.

pub(crate) mod away;
pub(crate) mod fed;
mod shared;

use crate::admin::{Admin, Change};
use crate::apps::Apps;
use crate::files::Files;
use crate::gate::Pass;
use crate::mail::{valid, Mail, News};
use crate::oidc::{Denied, Rank, User, Verifier};
use crate::past::{Marks, Past};
use crate::post::{Inbox, Post};
use crate::push::{Bell, Pusher};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{channel, Receiver, Sender};
use tokio::sync::oneshot;
use tokio::time::{interval, interval_at, timeout};
use video::admin::Act;
use video::board::{Board, Op};
use video::chat::*;
use video::look::{About, Note};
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
/// Indirizzi di fuori che una persona può invitare in un giorno.
const MAX_INVITES: usize = 200;
const COSTLY_PER_SECOND: f32 = 10.0;
const COSTLY_BURST: f32 = 30.0;
const MAX_SESSIONS: usize = 8;
/// Quanti dispositivi si ricordano per persona, e quanti scollegati.
const MAX_DEVICES: usize = 30;
const MAX_CUT: usize = 200;
/// Quanti possono comandare insieme lo stesso computer.
const MAX_HANDS: usize = 8;
/// Una chiamata vuota resta aperta un po': chi è caduto la ritrova.
const EMPTY: Duration = Duration::from_secs(60);
const WRONG: &str = "questo link non vale più";
const DAY: u64 = 24 * 3600;
/// Chi entra dal link di una riunione. Quelli veri sono solo cifre e lettere fino alla f.
const GUEST: &str = "ospite-";
const MAX_GUESTS: usize = 200;
/// Quanti aspettano di entrare nella stessa room, e per quanto.
const MAX_KNOCKS: usize = 30;
const PATIENCE: Duration = Duration::from_secs(30 * 60);
/// Una chiamata aperta da un ospite fuori orario, se nessuno del team arriva.
const LONELY: Duration = Duration::from_secs(15 * 60);
const MAX_MEETINGS: usize = 300;
const MAX_EMAILS: usize = 50;
const MAX_GROUPS: usize = 500;
const MAX_ROOMS: usize = 20;
const MAX_LATER: usize = 100;
/// Oltre questi messaggi in coda si saltano le immagini delle webcam: la voce deve passare.
const CAMERA_QUEUE: usize = 10;
const MAX_MEMBERS: usize = 300;
const MAX_BELLS: usize = 5000;
/// Quanto possono dirsi due che si cercano.
const MAX_NEWS: usize = 64 * 1024;

#[derive(Clone, Copy, Default)]
struct Here {
    mic: bool,
    recording: bool,
    hand: bool,
    cam: bool,
    captions: bool,
    /// Il suo posto, per distinguere due dispositivi della stessa persona.
    seat: u32,
}

struct Session {
    org: String,
    me: Person,
    device: String,
    kind: Kind,
    tx: Sender<Message>,
    /// Trasmissioni seguite, e cosa ci fa.
    joined: HashMap<u32, Here>,
    /// Ultimi elenchi mandati, per non ripeterli uguali.
    sent: Vec<String>,
    ticket: String,
    budget: (f32, Instant),
    /// Ha aperto la posta; vero se salva i messaggi.
    chat: Option<bool>,
    email: Option<String>,
    rank: Rank,
    /// Qualcuno la sta guardando.
    front: bool,
    /// Cosa sa fare. Dal 5 si collega da solo a chi è in chiamata con lui; da un browser solo con WebRTC.
    level: u32,
    web: bool,
    /// L'ultima immagine della webcam: più di una trentina al secondo non passano.
    shot: Instant,
    /// Il `tag` di chi è entrato da un'altra azienda.
    outer: Option<String>,
}

/// Dove arriva la posta di una persona, anche quando non è collegata.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Home {
    org: String,
    tag: String,
    name: String,
    /// Una casella per computer, e l'ultima volta che si è visto.
    boxes: HashMap<String, u64>,
    /// Quando è arrivato nel team (millisecondi): la cronologia di prima non la vede.
    #[serde(default)]
    since: u64,
    #[serde(default)]
    wishes: Wishes,
    #[serde(default)]
    status: Status,
    #[serde(default)]
    note: String,
    #[serde(default)]
    key: String,
    /// Solo se ha chiesto gli avvisi per posta.
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    read: Marks,
    #[serde(default)]
    devices: Vec<Plugged>,
    #[serde(default)]
    cut: Vec<Cut>,
    /// La prima metà del suo indirizzo per le altre aziende.
    #[serde(default)]
    handle: String,
}

/// Un computer o un browser di una persona. `id` è il nome della sua casella.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Plugged {
    id: String,
    name: String,
    web: bool,
    seen: u64,
    /// L'accesso con cui è entrato.
    since: u64,
    /// Dove avvisarlo a pagina chiusa.
    #[serde(default)]
    push: Option<Push>,
}

/// Un dispositivo scollegato: non rientra, né lui né chi usa quell'accesso con un altro nome.
#[derive(Clone, Serialize, Deserialize)]
struct Cut {
    id: String,
    since: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Circle {
    org: String,
    group: Group,
    /// Da quando ognuno è dentro.
    since: HashMap<String, u64>,
    /// È di un'altra azienda: questa è la copia.
    #[serde(default)]
    host: Option<String>,
    /// L'altra azienda la vuole cifrata.
    #[serde(default)]
    seal: bool,
    /// L'ultima uscita di una persona dell'altra azienda.
    #[serde(default)]
    heard: u64,
}

/// Un avviso per posta da mandare se intanto non torna.
struct Due {
    at: Instant,
    from: BTreeSet<String>,
    sent: bool,
}

/// Un messaggio programmato; `said.at` è quando parte.
#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    org: String,
    said: Said,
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
    #[serde(default)]
    circles: Vec<Circle>,
    #[serde(default)]
    later: Vec<Pending>,
    #[serde(default)]
    fed: fed::Fed,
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
    /// Ci entrano anche persone di altre aziende, che la conoscono con questo nome.
    away: Option<String>,
    asked: Vec<away::Asked>,
    /// Schermo mostrato dentro una chiamata: compare solo a chi c'è.
    within: Option<u32>,
    /// È una stanza di questa chiamata.
    of: Option<u32>,
    board: Board,
    /// In una chiamata senza room: ci si può collegare direttamente.
    direct: bool,
    pair: Option<Pair>,
    /// Da quando in chiamata non c'è nessuno.
    empty: Option<Instant>,
    /// Chi riceve il video, con quanti collegamenti.
    watching: HashMap<u32, usize>,
    live: bool,
    since: Instant,
    share: Share,
}

/// I due di una chiamata, mentre si cercano e poi collegati.
struct Pair {
    token: String,
    two: [u64; 2],
    since: Instant,
    /// Quanto si sono già detti attraverso il server.
    said: usize,
}

/// Un ospite fermo alla porta. Non ha ancora una sessione: non riceve e non può chiedere nulla.
struct Waiter {
    org: String,
    knock: Knock,
    open: oneshot::Sender<bool>,
}

/// Cosa succede a chi si presenta come ospite.
enum Way {
    In(u64),
    Wait(u32, (String, String), oneshot::Receiver<bool>),
}

#[derive(Default)]
struct Inner {
    /// Inviti per posta mandati oggi da ognuno.
    invited: HashMap<(String, String), (u64, usize)>,
    /// Dove si scopre il proprio indirizzo; `None` se il collegamento diretto è spento.
    stun: Option<Vec<String>>,
    next: u64,
    ids: HashMap<(String, String), u32>,
    sessions: HashMap<u64, Session>,
    shares: HashMap<u32, Live>,
    tickets: HashMap<String, Ticket>,
    homes: Vec<Home>,
    meetings: Vec<Planned>,
    circles: Vec<Circle>,
    later: Vec<Pending>,
    /// Altre aziende.
    fed: fed::Fed,
    rules: Rules,
    due: HashMap<(String, String), Due>,
    knocks: Vec<Waiter>,
    /// Avvisi a pagina chiusa da mandare.
    bells: Vec<Bell>,
    /// Room e dispositivi degli ospiti accettati (vero) o mandati via, finché dura la chiamata.
    met: HashMap<(String, String), bool>,
    minute: Duration,
    /// Il server sa gestire le persone.
    desk: bool,
    /// C'è qualcosa da salvare.
    dirty: bool,
}

pub struct Team {
    pub verifier: Option<Arc<Verifier>>,
    recheck: Duration,
    linger: Duration,
    pub post: Post,
    pub files: Files,
    mail: Option<Arc<Mail>>,
    pusher: Option<Pusher>,
    admin: Option<Admin>,
    mind: Option<fed::Mind>,
    past: Option<Arc<Past>>,
    data: Option<PathBuf>,
    pub(crate) apps: Apps,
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

/// Come si riconosce una persona senza dire chi è in Zitadel.
fn tag(org: &str, sub: &str) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, format!("{org}\n{sub}").as_bytes());
    hex(&hash.as_ref()[..12])
}

pub fn now() -> u64 {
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

fn short_hash(s: &str) -> String {
    hex(&ring::digest::digest(&ring::digest::SHA256, s.as_bytes()).as_ref()[..16])
}

/// Il nome con cui si conserva una conversazione, uguale visto da tutti e due.
fn conversation(org: &str, me: &str, to: &str) -> String {
    let who = match to {
        EVERYONE => String::new(),
        g if is_group(g) => g.into(),
        p => format!("{}\n{}", me.min(p), me.max(p)),
    };
    short_hash(&format!("{org}\n{who}"))
}

/// `mario-portatile`: il primo nome della persona e quello del computer.
fn device_name(person: &str, computer: &str) -> String {
    let plain = |s: &str| {
        let s: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
        s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
    };
    let first = plain(person.split_whitespace().next().unwrap_or(""));
    let computer: String = plain(computer).chars().take(40).collect();
    let computer = if computer.is_empty() { "dispositivo".into() } else { computer };
    format!("{first}-{computer}").trim_matches('-').into()
}

fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().into()
}

/// Le caselle delle altre aziende cominciano così.
pub const OUTSIDE: &str = "fuori.";

/// Dieci lettere: indovinarlo a caso non è pratico, e i tentativi sono contati.
fn new_code() -> String {
    let c: String = (0..10).map(|_| rand::random_range(b'a'..=b'z') as char).collect();
    room_code(&c).unwrap()
}

/// La riunione o la room in cui è ospite.
fn guest_of(tag: &str) -> Option<&str> {
    tag.strip_prefix(GUEST)?.split('-').next()
}

/// Un messaggio scritto come si deve.
fn proper(said: &String, body: &Body) -> Result<(), String> {
    let id_ok = |i: &String| !i.is_empty() && i.len() <= 64;
    let long = |t: &String| !t.trim().is_empty() && t.chars().count() <= MAX_MESSAGE_CHARS;
    let fine = match body {
        Body::Text { text, reply, mentions, under } => {
            long(text)
                && reply.iter().chain(under).all(id_ok)
                && mentions.len() <= 50
                && mentions.iter().all(|m| m.len() <= 64)
        }
        Body::File { name, file, key, .. } => {
            !name.is_empty() && name.len() <= 255 && (file.len() == 32 || file.is_empty()) && key.is_none()
        }
        Body::React { to, emoji } => id_ok(to) && emoji.len() <= 32,
        Body::Seen { ids, .. } => ids.len() <= 200 && ids.iter().all(id_ok),
        Body::Edit { to, text } => id_ok(to) && long(text),
        Body::Delete { to } | Body::Pin { to, .. } => id_ok(to),
        Body::Poll { question, options, .. } => {
            let short = |o: &String| !o.trim().is_empty() && o.chars().count() <= 200;
            short(question) && (2..=10).contains(&options.len()) && options.iter().all(short)
        }
        Body::Task { text, who, due } => {
            let day = |d: &String| d.len() == 10 && d.parse::<jiff::civil::Date>().is_ok();
            long(text) && who.iter().all(id_ok) && due.iter().all(day)
        }
        Body::New => false,
        Body::Vote { to, picks } => id_ok(to) && picks.len() <= 10,
        Body::Sealed(s) => {
            let long: usize = s.to.iter().map(|(t, k)| t.len() + k.len()).sum();
            s.data.len() + s.key.len() + s.sign.len() + long <= video::team::MAX_TEXT
                && !s.to.is_empty()
                && s.to.len() <= 2000
                && s.about.iter().all(id_ok)
                && s.file.iter().all(|f| f.len() == 32)
        }
    };
    if !fine || !id_ok(said) {
        return Err("messaggio non valido".into());
    }
    Ok(())
}

fn sane(at: [f32; 2]) -> bool {
    at.iter().all(|v| (0.0..=1.0).contains(v))
}

impl Live {
    fn call(
        org: String,
        device: String,
        ticket: String,
        only: Vec<String>,
        meeting: Option<String>,
        share: Share,
    ) -> Live {
        Live {
            org,
            device,
            key: secret(),
            ticket,
            only,
            link: None,
            call: true,
            meeting,
            away: None,
            asked: Vec::new(),
            within: None,
            of: None,
            board: Board::default(),
            direct: false,
            pair: None,
            empty: None,
            watching: HashMap::new(),
            live: true,
            since: Instant::now(),
            share,
        }
    }

    fn admits(&self, org: &str, me: &Person) -> bool {
        let chosen = match guest_of(&me.tag) {
            Some(m) => self.meeting.as_deref() == Some(m) || self.away.as_deref() == Some(m),
            // In una room o in una riunione conta solo chi ne fa parte adesso, anche se ha cominciato lui.
            None => {
                self.only.is_empty()
                    || self.only.contains(&me.tag)
                    || self.meeting.is_none() && self.share.by.id == me.id
            }
        };
        self.org == org && chosen
    }

    fn visible(&self, org: &str, me: &Person) -> bool {
        self.live && self.admits(org, me)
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
            .filter(|(id, l)| {
                l.call && l.of.is_none() && self.family(**id).all(|l| l.empty.is_some_and(|t| t.elapsed() > EMPTY))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in over {
            self.hang_up(id);
        }
    }

    /// Una chiamata e le sue stanze.
    fn family(&self, main: u32) -> impl Iterator<Item = &Live> {
        self.shares.iter().filter(move |(id, l)| **id == main || l.of == Some(main)).map(|(_, l)| l)
    }

    fn hang_up(&mut self, id: u32) {
        let rooms: Vec<u32> = self.shares.iter().filter(|(_, l)| l.of == Some(id)).map(|(id, _)| *id).collect();
        for r in rooms {
            self.shares.remove(&r);
            self.sessions.values_mut().for_each(|s| _ = s.joined.remove(&r));
        }
        let Some(l) = self.shares.remove(&id) else { return };
        self.sessions.values_mut().for_each(|s| _ = s.joined.remove(&id));
        l.meeting.into_iter().chain(l.away).for_each(|m| self.dismiss(&m));
        self.fed.nudge.notify_waiters();
    }

    /// Manda via gli ospiti di una riunione, video compreso.
    fn dismiss(&mut self, meeting: &str) {
        self.sessions.retain(|_, s| guest_of(&s.me.tag) != Some(meeting));
        self.tickets.retain(|_, t| guest_of(&t.me.tag) != Some(meeting));
        self.met.retain(|(m, _), _| m != meeting);
    }

    /// La room con questo codice.
    fn door(&self, code: &str) -> Option<&Circle> {
        let code = room_code(code)?;
        let right = |d: &Door| crate::room::same(&d.code, &code);
        self.circles.iter().find(|c| c.group.door.as_ref().is_some_and(right))
    }

    /// La room serve ancora. Dice di no se è archiviata.
    fn touch(&mut self, org: &str, id: &str) -> Result<(), String> {
        let c = self.circles.iter_mut().find(|c| c.org == org && c.group.id == id);
        let Some(d) = c.and_then(|c| c.group.door.as_mut()) else { return Ok(()) };
        if d.closed {
            return Err("questa room è archiviata: può riaprirla chi la gestisce".into());
        }
        let today = now() / 1000;
        if d.used + DAY < today {
            d.used = today;
            self.dirty = true;
        }
        Ok(())
    }

    /// Gli ospiti possono restare anche da soli: è l'ora dell'evento.
    fn hosted(&self, l: &Live) -> bool {
        let Some(m) = l.meeting.as_deref().filter(|m| is_group(m)) else { return false };
        let c = self.circles.iter().find(|c| c.group.id == m);
        c.and_then(|c| c.group.door.as_ref()).is_some_and(|d| d.on(now() / 1000))
    }

    fn staffed(&self, main: u32) -> bool {
        let all: Vec<u32> = self.family(main).map(|l| l.share.id).collect();
        let staff = self.sessions.values().filter(|s| guest_of(&s.me.tag).is_none());
        staff.into_iter().any(|s| all.iter().any(|c| s.joined.contains_key(c)))
    }

    fn call_of(&self, meeting: &str) -> Option<&Live> {
        self.shares.values().find(|l| l.call && l.of.is_none() && l.meeting.as_deref() == Some(meeting))
    }

    /// Entra tra i membri di una room col suo codice.
    fn enter_room(&mut self, id: u64, code: &str) {
        let Some(s) = self.sessions.get(&id).filter(|s| s.chat.is_some()) else { return };
        let (org, me) = (s.org.clone(), s.me.tag.clone());
        let Some(group) = self.door(code).filter(|c| c.org == org).map(|c| c.group.id.clone()) else {
            return self.notice(id, "questo codice non vale più");
        };
        if let Err(e) = self.touch(&org, &group) {
            return self.notice(id, &e);
        }
        let c = self.circles.iter_mut().find(|c| c.group.id == group).unwrap();
        if !c.group.has(&me) {
            if c.group.members.len() >= MAX_MEMBERS {
                return self.notice(id, "questa room è piena");
            }
            c.group.members.push(me.clone());
            c.group.members.sort();
            c.since.insert(me, now());
            self.align(&group);
            self.dirty = true;
            self.refresh();
        }
        self.send(id, &Tell::Room { group });
    }

    /// Chiamata e trasmissioni di una room le vede chi c'è adesso.
    fn align(&mut self, group: &str) {
        let members = self.circles.iter().find(|c| c.group.id == group).map(|c| c.group.members.clone());
        match members {
            Some(m) => {
                let all = self.shares.values_mut().filter(|l| l.meeting.as_deref() == Some(group));
                all.for_each(|l| l.only.clone_from(&m));
            }
            None => self.close_room(group),
        }
    }

    fn close_room(&mut self, group: &str) {
        self.call_of(group).map(|l| l.share.id).into_iter().for_each(|c| self.hang_up(c));
        self.shares.retain(|_, l| l.meeting.as_deref() != Some(group));
        self.dismiss(group);
        self.knocks.retain(|w| w.knock.group != group);
    }

    fn hosts(&self, id: u64, group: &str) -> bool {
        let Some(s) = self.sessions.get(&id) else { return false };
        self.circle(&s.org, &s.me.tag, group).is_some_and(|c| c.group.hosts(&s.me.tag))
    }

    fn admit(&mut self, id: u64, knock: u32, yes: bool) {
        let Some(at) = self.knocks.iter().position(|w| w.knock.id == knock) else { return };
        if self.hosts(id, &self.knocks[at].knock.group) {
            let _ = self.knocks.remove(at).open.send(yes);
            self.refresh();
        }
    }

    fn oust(&mut self, id: u64, person: u32) {
        let Some(org) = self.sessions.get(&id).map(|s| s.org.clone()) else { return };
        let all = self.sessions.iter().filter(|(_, s)| s.org == org && s.me.id == person);
        let found = all.filter_map(|(n, s)| Some((*n, guest_of(&s.me.tag)?.to_string(), s.device.clone())));
        for (n, room, device) in found.collect::<Vec<_>>() {
            if self.hosts(id, &room) {
                self.met.insert((room.clone(), device), false);
                // Cambiando browser sarebbe di nuovo uno qualunque: da adesso si bussa.
                let door = self.circles.iter_mut().find(|c| c.group.id == room).and_then(|c| c.group.door.as_mut());
                door.into_iter().for_each(|d| d.ask = true);
                self.dirty = true;
                self.tickets.retain(|_, t| t.org != org || t.me.id != person);
                self.forget(n);
                self.refresh();
            }
        }
    }

    /// Archivia le room finite o dimenticate, e chiude le chiamate dove sono rimasti solo ospiti.
    fn tidy(&mut self, now: u64) {
        let left = |l: &&Live| {
            l.call && l.of.is_none() && l.meeting.as_deref().is_some_and(is_group) && l.since.elapsed() > LONELY
        };
        let alone = self.shares.values().filter(left).filter(|l| !self.hosted(l) && !self.staffed(l.share.id));
        for c in alone.map(|l| l.share.id).collect::<Vec<_>>() {
            self.hang_up(c);
        }
        let busy: HashSet<String> = self.shares.values().filter_map(|l| l.meeting.clone()).collect();
        let mut over = Vec::new();
        for g in self.circles.iter_mut().map(|c| &mut c.group).filter(|g| !busy.contains(&g.id)) {
            let Some(d) = g.door.as_mut().filter(|d| !d.closed) else { continue };
            let year = now.max(d.used) - d.used > 365 * DAY && (d.start == 0 || d.end() < now);
            if year || d.once && d.start != 0 && d.end() + 600 < now {
                d.closed = true;
                over.push(g.id.clone());
            }
        }
        if !over.is_empty() {
            over.iter().for_each(|g| self.close_room(g));
            self.dirty = true;
            self.refresh();
        }
    }

    /// Dà un posto a un dispositivo. Il primo di una persona usa il numero della persona: così lo capiscono anche le
    /// app che non conoscono i posti.
    fn sit(&mut self, id: u64, share: u32) {
        let Some(s) = self.sessions.get(&id).filter(|s| !s.joined.contains_key(&share)) else { return };
        let (org, person, device) = (s.org.clone(), s.me.id, s.device.clone());
        let mut taken = false;
        for (_, o) in self.sessions.iter_mut().filter(|(_, o)| o.org == org && o.me.id == person) {
            if o.device == device {
                // È lo stesso computer che rientra dopo una caduta.
                o.joined.remove(&share);
            }
            taken |= o.joined.get(&share).is_some_and(|h| h.seat == person);
        }
        let seat = if taken { 1 << 31 | id as u32 } else { person };
        self.sessions.get_mut(&id).unwrap().joined.insert(share, Here { seat, ..Here::default() });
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
        self.sit(id, call);
        old.into_iter().for_each(|o| self.if_empty(o));
        // Anche vuota: chi rientra dopo una caduta può averne una vecchia.
        if let Some(l) = self.shares.get(&call) {
            let strokes = l.board.strokes.clone();
            self.send(id, &Tell::Board { share: call, op: Op::All { strokes } });
        }
    }

    /// Chi può dividere in stanze: chi ha aperto la chiamata o, se non c'è, chiunque del team.
    fn leads(&self, id: u64, call: u32) -> bool {
        let (Some(s), Some(l)) = (self.sessions.get(&id), self.shares.get(&call)) else { return false };
        let inside = self.shares.iter().any(|(n, l)| (*n == call || l.of == Some(call)) && s.joined.contains_key(n));
        let by = |s: &Session| s.me.id == l.share.by.id;
        let here = self.sessions.values().any(|s| {
            s.org == l.org
                && by(s)
                && s.joined.keys().any(|j| *j == call || self.shares.get(j).is_some_and(|r| r.of == Some(call)))
        });
        l.call && l.of.is_none() && l.org == s.org && inside && (by(s) || !here)
    }

    fn rooms(&mut self, id: u64, call: u32, rooms: Vec<Vec<u32>>) {
        if !self.leads(id, call) || self.family(call).count() > 1 {
            return self.notice(id, "le stanze le apre chi ha cominciato la chiamata, una volta sola");
        }
        if !(1..=MAX_ROOMS).contains(&rooms.len()) {
            return self.notice(id, "le stanze possono essere da 1 a 20");
        }
        let main = &self.shares[&call];
        let (org, by, device) = (main.org.clone(), main.share.by.clone(), main.device.clone());
        let (ticket, only, meeting) = (main.ticket.clone(), main.only.clone(), main.meeting.clone());
        let mut moves = Vec::new();
        for (n, people) in rooms.into_iter().enumerate() {
            let number = self.number();
            let group = self.shares[&call].share.group.clone();
            let l = Live {
                of: Some(call),
                away: self.shares[&call].away.clone(),
                ..Live::call(
                    org.clone(),
                    device.clone(),
                    ticket.clone(),
                    only.clone(),
                    meeting.clone(),
                    Share {
                        id: number,
                        by: by.clone(),
                        title: format!("Stanza {}", n + 1),
                        room: format!("call-{}", secret()),
                        pin: secret(),
                        guests: Vec::new(),
                        control: Vec::new(),
                        group,
                    },
                )
            };
            self.shares.insert(number, l);
            let inside =
                self.sessions.iter().filter(|(_, s)| s.joined.contains_key(&call) && people.contains(&s.me.id));
            moves.extend(inside.map(|(id, _)| (*id, number)));
        }
        self.relocate(moves);
    }

    fn reunite(&mut self, id: u64, call: u32) {
        if !self.leads(id, call) {
            return self.notice(id, "le stanze le chiude chi ha cominciato la chiamata");
        }
        let rooms: Vec<u32> = self.shares.iter().filter(|(_, l)| l.of == Some(call)).map(|(id, _)| *id).collect();
        let away = self.sessions.iter().filter(|(_, s)| rooms.iter().any(|r| s.joined.contains_key(r)));
        let moves = away.map(|(id, _)| (*id, call)).collect();
        self.relocate(moves);
        rooms.iter().for_each(|r| _ = self.shares.remove(r));
        self.refresh();
    }

    /// Sposta le persone. Microfono e webcam si richiudono: li riapre ognuno, sapendo chi ascolta.
    fn relocate(&mut self, moves: Vec<(u64, u32)>) {
        for (id, to) in &moves {
            self.enter_call(*id, *to);
        }
        // Prima l'elenco, perché chi si sposta trovi la stanza nuova.
        self.refresh();
        for (id, share) in moves {
            self.send(id, &Tell::Called { share });
        }
    }

    /// Chi esce per ultimo chiude.
    fn if_empty(&mut self, call: u32) {
        let Some(l) = self.shares.get(&call).filter(|l| l.call) else { return };
        let main = l.of.unwrap_or(call);
        if !self.staffed(main) && !self.hosted(l) {
            self.hang_up(main);
        }
    }

    fn call(&mut self, id: u64, title: String, only: Vec<String>, meeting: Option<String>) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (org, me, device, ticket) = (s.org.clone(), s.me.clone(), s.device.clone(), s.ticket.clone());
        let (title, only) = match &meeting {
            None => (clean(&title, 120), only),
            Some(m) if is_group(m) => {
                let inside = |c: &&Circle| guest_of(&me.tag) == Some(m) || c.group.has(&me.tag);
                let c = self.circles.iter().find(|c| c.org == org && c.group.id == *m).filter(inside);
                let Some((name, members)) = c.map(|c| (c.group.name.clone(), c.group.members.clone())) else {
                    return self.send(id, &Tell::Refused { message: "questa room non c'è più".into() });
                };
                if let Err(message) = self.touch(&org, m) {
                    return self.send(id, &Tell::Refused { message });
                }
                (name, members)
            }
            Some(m) => {
                let inside = |p: &&Planned| guest_of(&me.tag) == Some(m) || p.visible(&org, &me.tag);
                let Some(p) = self.meetings.iter().filter(|p| p.meeting.id == *m).find(inside) else {
                    return self.send(id, &Tell::Refused { message: "questa riunione non c'è più".into() });
                };
                (p.meeting.title.clone(), p.meeting.only())
            }
        };
        let open = self
            .shares
            .values()
            .find(|l| l.call && l.of.is_none() && l.org == org && meeting.is_some() && l.meeting == meeting);
        let call = match open {
            Some(l) => l.share.id,
            None => {
                let asked = match meeting {
                    None => self.asked(&org, &me.tag, &only),
                    Some(_) => Ok(Vec::new()),
                };
                let asked = match asked {
                    Ok(a) => a,
                    Err(message) => return self.send(id, &Tell::Refused { message }),
                };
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
                    group: meeting.clone().filter(|m| is_group(m)),
                };
                if meeting.is_none() && !only.is_empty() {
                    let note = Note::new(share.by.name.clone(), "Ti sta chiamando", About::Call);
                    let others: Vec<String> = only.iter().filter(|t| **t != share.by.tag).cloned().collect();
                    let with = share.by.tag.clone();
                    self.ring(&org, &others, &note, &with);
                }
                let away = (!asked.is_empty()).then(secret);
                let live = Live { away, asked, ..Live::call(org, device, ticket, only, meeting, share) };
                self.fed.nudge.notify_waiters();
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
            self.homes.push(Home { org: org.into(), tag: tag.into(), since: now(), ..Home::default() });
            self.homes.len() - 1
        });
        &mut self.homes[at]
    }

    fn saved(&self) -> Saved {
        Saved {
            homes: self.homes.clone(),
            meetings: self.meetings.clone(),
            circles: self.circles.clone(),
            later: self.later.clone(),
            fed: self.fed.clone(),
        }
    }

    fn circle(&self, org: &str, tag: &str, id: &str) -> Option<&Circle> {
        self.circles.iter().find(|c| c.org == org && c.group.id == id && c.group.has(tag))
    }

    /// Chi legge quello che `me` scrive a `to`, compreso lui. None se non può scrivere lì.
    fn readers(&self, org: &str, me: &str, to: &str) -> Option<Vec<&Home>> {
        let all = self.homes.iter().filter(|h| h.org == org);
        Some(match to {
            EVERYONE => all.collect(),
            g if is_group(g) => {
                let c = self.circle(org, me, g)?;
                all.filter(|h| c.group.has(&h.tag)).collect()
            }
            p => {
                let two: Vec<_> = all.filter(|h| h.tag == p || h.tag == me).collect();
                // Di chi è fuori qui non c'è una casella: resta l'altro dei due.
                (two.iter().any(|h| h.tag == p) && two.iter().any(|h| h.tag == me) || self.fed.knows(org, me, p))
                    .then_some(two)?
            }
        })
    }

    /// Basta che lo voglia uno di quelli che ci sono dentro.
    fn wanted(rule: Rule, wants: fn(&Wishes, &str) -> bool, me: &str, to: &str, readers: &[&Home]) -> bool {
        let person = to != EVERYONE && !is_group(to);
        rule == Rule::On
            || rule == Rule::Choice
                && readers.iter().any(|h| wants(&h.wishes, if person && h.tag != me { me } else { to }))
    }

    fn kept(&self, me: &str, to: &str, readers: &[&Home]) -> bool {
        Self::wanted(self.rules.history, Wishes::keeps, me, to, readers)
    }

    /// Quello che è di tutti resta leggibile da chi arriva dopo, salvo regola del server.
    fn sealed(&self, org: &str, me: &str, to: &str, readers: &[&Home]) -> bool {
        let open = to == EVERYONE || self.circle(org, me, to).is_some_and(|c| c.group.members.is_empty());
        let rule = if open && self.rules.seal == Rule::Choice { Rule::Off } else { self.rules.seal };
        Self::wanted(rule, Wishes::seals, me, to, readers) || self.fed.sealed(me, to) || self.sealed_room(org, me, to)
    }

    fn sealed_room(&self, org: &str, me: &str, to: &str) -> bool {
        let c = self.circle(org, me, to);
        c.is_some_and(|c| c.seal || c.partner(&self.fed).is_some_and(|h| self.fed.strict(h)))
    }

    fn office(&self, s: &Session, homes: &HashMap<(&str, &str), &Home>) -> Office {
        let Some(mine) = homes.get(&(s.org.as_str(), s.me.tag.as_str())) else { return Office::default() };
        let me = s.me.tag.as_str();
        let circles = self.circles.iter().filter(|c| c.org == s.org && c.group.has(me));
        let mut groups: Vec<Group> = circles.map(|c| c.group.clone()).collect();
        for g in groups.iter_mut().filter(|g| !g.hosts(me)) {
            g.door.iter_mut().for_each(|d| d.code.clear());
        }
        let (mut kept, mut sealed) = (Vec::new(), Vec::new());
        let mut look = |to: &str, readers: &[&Home]| {
            if self.kept(me, to, readers) {
                kept.push(to.to_string());
            }
            if self.sealed(&s.org, me, to, readers) {
                sealed.push(to.to_string());
            }
        };
        let team: Vec<&Home> = self.homes.iter().filter(|h| h.org == s.org).collect();
        look(EVERYONE, &team);
        for g in &groups {
            let inside: Vec<&Home> = team.iter().filter(|h| g.has(&h.tag)).copied().collect();
            look(&g.id, &inside);
        }
        team.iter().filter(|h| h.tag != me).for_each(|h| look(&h.tag, &[mine, h]));
        let mut outside = self.fed.outside(&s.org, me);
        outside.extend(self.neighbours(&s.org, me));
        outside.iter().for_each(|o| look(&o.card.tag, &[mine]));
        Office {
            rules: self.rules,
            mine: mine.wishes.clone(),
            cards: Vec::new(),
            groups,
            kept,
            sealed,
            read: mine.read.clone(),
            email: s.email.is_some(),
            admin: self.desk && s.rank > Rank::Member,
            devices: self.devices(s, mine),
            address: self.fed.address(mine),
            outside,
            links: (s.rank > Rank::Member).then(|| self.fed.links(&s.org)).flatten(),
        }
    }

    fn devices(&self, s: &Session, mine: &Home) -> Vec<Device> {
        let here = mailbox(&s.org, &s.me.tag, &s.device);
        let on: HashSet<String> = self
            .sessions
            .values()
            .filter(|o| o.org == s.org && o.me.id == s.me.id)
            .map(|o| mailbox(&o.org, &o.me.tag, &o.device))
            .collect();
        let look = |d: &Plugged| Device {
            id: d.id.clone(),
            name: d.name.clone(),
            web: d.web,
            seen: d.seen,
            online: on.contains(&d.id),
            here: d.id == here,
        };
        let mut all: Vec<Device> = mine.devices.iter().map(look).collect();
        all.sort_by_key(|d| (!d.here, !d.online, std::cmp::Reverse(d.seen)));
        all
    }

    fn device(&self, s: &Session) -> String {
        let id = mailbox(&s.org, &s.me.tag, &s.device);
        let home = self.homes.iter().find(|h| h.org == s.org && h.tag == s.me.tag);
        home.and_then(|h| h.devices.iter().find(|d| d.id == id)).map(|d| d.name.clone()).unwrap_or_default()
    }

    /// Segna che un dispositivo è entrato, e dimentica quelli che non si vedono da tanto.
    fn plug(&mut self, u: &User, tag: &str, d: &Gadget) {
        let (id, today) = (mailbox(&u.org, tag, &d.code), now() / 1000);
        let h = self.home(&u.org, tag);
        if h.name.is_empty() {
            h.name.clone_from(&u.name);
        }
        let mut new = false;
        match h.devices.iter_mut().find(|p| p.id == id) {
            Some(p) => {
                new |= today.saturating_sub(p.seen) > DAY || p.since != u.since;
                (p.seen, p.since) = (today, u.since);
            }
            None => {
                let mut name = device_name(&u.name, &d.name);
                let taken = |n: &str| h.devices.iter().any(|p| p.name == n);
                if let Some(n) = (2..).map(|i| format!("{name}-{i}")).find(|n| !taken(n)).filter(|_| taken(&name)) {
                    name = n;
                }
                h.devices.push(Plugged { id, name, web: d.web, seen: today, since: u.since, push: None });
                new = true;
            }
        }
        // Un browser cambia codice a ogni accesso: si tiene meno di un computer.
        h.devices.retain(|p| today.saturating_sub(p.seen) < if p.web { 30 } else { 365 } * DAY);
        if h.devices.len() > MAX_DEVICES {
            h.devices.sort_by_key(|p| std::cmp::Reverse(p.seen));
            h.devices.truncate(MAX_DEVICES);
        }
        self.dirty |= new;
    }

    fn rename(&mut self, id: u64, device: &str, name: &str) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (org, tag, name) = (s.org.clone(), s.me.tag.clone(), clean(name, 60));
        let h = self.home(&org, &tag);
        let Some(d) = h.devices.iter_mut().find(|d| d.id == device && !name.is_empty()) else { return };
        d.name = name;
        self.dirty = true;
        self.refresh();
    }

    /// Scollega un dispositivo perso: fuori subito, con la posta che lo aspettava e quello che trasmetteva.
    fn unplug(&mut self, id: u64, device: &str) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (org, tag) = (s.org.clone(), s.me.tag.clone());
        if mailbox(&org, &tag, &s.device) == device {
            return self.notice(id, "per questo dispositivo usa \"Esci\"");
        }
        let h = self.home(&org, &tag);
        let Some(at) = h.devices.iter().position(|d| d.id == device) else { return };
        let d = h.devices.remove(at);
        h.boxes.remove(device);
        h.cut.push(Cut { id: d.id, since: d.since });
        let many = h.cut.len().saturating_sub(MAX_CUT);
        h.cut.drain(..many);
        let hit = |o: &str, t: &str, code: &str| o == org && t == tag && mailbox(o, t, code) == device;
        let out: Vec<u64> =
            self.sessions.iter().filter(|(_, s)| hit(&s.org, &s.me.tag, &s.device)).map(|(i, _)| *i).collect();
        for o in out {
            let message = "hai scollegato questo dispositivo da un altro: accedi di nuovo per usarlo".into();
            self.send(o, &Tell::Error { message, again: false, cut: true });
            self.forget(o);
        }
        self.tickets.retain(|_, t| !hit(&t.org, &t.me.tag, &t.device));
        self.shares.retain(|_, l| l.call || !hit(&l.org, &l.share.by.tag, &l.device));
        self.dirty = true;
        self.refresh();
    }

    fn notice(&mut self, id: u64, message: &str) {
        self.send(id, &Tell::Notice { message: message.into() });
    }

    /// Le riunioni che si ripetono, finite da un po', passano alla volta dopo.
    fn advance(&mut self, now: u64) {
        let busy: Vec<String> = self.shares.values().filter_map(|l| l.meeting.clone()).collect();
        let mut moved = false;
        for p in self.meetings.iter_mut().filter(|p| !busy.contains(&p.meeting.id)) {
            while p.meeting.end() + 600 < now && again(&mut p.meeting).is_some() {
                moved = true;
            }
        }
        if moved {
            self.dirty = true;
            self.refresh();
        }
    }

    /// Crea o cambia un gruppo.
    fn group(&mut self, id: u64, g: Group) {
        let Some(s) = self.sessions.get(&id).filter(|s| s.chat.is_some()) else { return };
        let (org, me) = (s.org.clone(), s.me.tag.clone());
        let name = clean(&g.name, 60);
        if name.is_empty() {
            return self.notice(id, "scrivi un nome per la room");
        }
        let mut members = match self.invited(&org, &me, &g) {
            Ok(m) => m,
            Err(e) => return self.notice(id, &e),
        };
        if g.door.is_some() && !self.rules.guests {
            return self.notice(id, "questo server non accetta ospiti senza account");
        }
        let year = 366 * DAY;
        if g.door.as_ref().is_some_and(|d| d.start > now() / 1000 + 3 * year || d.minutes > 31 * 24 * 60) {
            return self.notice(id, "giorno o durata non vanno bene");
        }
        if !members.is_empty() || g.door.is_some() {
            members.push(me.clone());
            members.sort();
            members.dedup();
        }
        if members.len() > MAX_MEMBERS {
            return self.notice(id, "troppe persone per una room: creane una aperta a tutti");
        }
        let at = now();
        if g.id.is_empty() {
            if self.circles.iter().filter(|c| c.org == org).count() >= MAX_GROUPS {
                return self.notice(id, "ci sono già troppe room");
            }
            let since = members.iter().map(|m| (m.clone(), at)).collect();
            let door = g.door.map(|d| Door { code: new_code(), closed: false, used: at / 1000, ..d });
            let group = Group { id: format!("g{}", secret()), name, by: me, members, door, direct: g.direct };
            let new = Tell::Room { group: group.id.clone() };
            self.circles.push(Circle { org, group, since, ..Circle::default() });
            self.fed.nudge.notify_waiters();
            self.dirty = true;
            self.refresh();
            return self.send(id, &new);
        } else {
            let mine = |c: &&mut Circle| c.org == org && c.group.id == g.id && c.group.by == me;
            let Some(c) = self.circles.iter_mut().find(mine) else {
                return self.notice(id, "può cambiarla solo chi l'ha creata");
            };
            // Un canale aperto non diventa segreto, né il contrario: chi ha già letto ha letto.
            if c.group.members.is_empty() != members.is_empty() {
                return self.notice(id, "una room aperta a tutti resta così, e una chiusa anche: creane una nuova");
            }
            if c.group.door.is_some() != g.door.is_some() {
                return self
                    .notice(id, "una room fissa resta fissa, e una temporanea resta temporanea: creane una nuova");
            }
            let mut out = false;
            c.group.door = c.group.door.take().zip(g.door).map(|(old, new)| {
                // Senza codice se ne chiede uno nuovo: quello di prima non vale più.
                let code = if new.code.is_empty() { new_code() } else { old.code.clone() };
                out = new.closed || code != old.code;
                let back = old.closed && !new.closed;
                let used = if back { at / 1000 } else { old.used };
                Door { code, used, once: new.once && !(back && new.end() < at / 1000), ..new }
            });
            let gone = c.group.members.iter().any(|m| !members.contains(m));
            if let Some(d) = c.group.door.as_mut().filter(|_| gone) {
                // Chi è stato tolto conosce il codice.
                d.code = new_code();
            }
            c.since.retain(|t, _| members.contains(t));
            members.iter().for_each(|m| _ = c.since.entry(m.clone()).or_insert(at));
            (c.group.name, c.group.members) = (name, members);
            c.group.direct = g.direct.or(c.group.direct);
            let moved = gone && c.group.door.is_some();
            if out {
                self.close_room(&g.id);
            }
            self.align(&g.id);
            self.evict();
            if moved {
                self.notice(id, "Chi hai tolto conosceva il link: ora ce n'è uno nuovo.");
            }
        }
        self.dirty = true;
        self.refresh();
    }

    /// Chi non c'è più esce dai gruppi; quelli che gestiva passano a chi amministra, o al primo entrato.
    fn inherit(&mut self, org: &str, gone: &str, admin: Option<&str>) {
        let at = now();
        for c in self.circles.iter_mut().filter(|c| c.org == org) {
            let g = &mut c.group;
            let open = g.members.is_empty();
            if let Some(h) = c.host.as_ref().filter(|_| g.members.iter().any(|m| m == gone)) {
                self.fed.leave(h, &g.id, gone);
            }
            if let Some(d) = g.door.as_mut().filter(|_| g.members.iter().any(|m| m == gone)) {
                d.code = new_code();
            }
            g.members.retain(|m| m != gone);
            c.since.remove(gone);
            if g.by == gone {
                let here = |t: &&String| self.fed.far(t).is_none();
                let first = || {
                    c.since
                        .iter()
                        .filter(|(t, _)| here(t))
                        .min_by_key(|(t, at)| (**at, (*t).clone()))
                        .map(|(t, _)| t.clone())
                };
                g.by = admin.map(String::from).or_else(first).unwrap_or_default();
                if !open && !g.by.is_empty() && !g.members.contains(&g.by) {
                    g.members.push(g.by.clone());
                    c.since.insert(g.by.clone(), at);
                }
            }
            if !open && g.members.is_empty() {
                // Vuoto diventerebbe aperto a tutti.
                g.id.clear();
            }
        }
        self.circles.retain(|c| !c.group.id.is_empty());
        self.evict();
    }

    fn room_for(&self, meeting: &str) -> Result<(), (String, bool)> {
        let n = self.sessions.values().filter(|s| guest_of(&s.me.tag) == Some(meeting)).count();
        if n < MAX_GUESTS {
            Ok(())
        } else {
            Err(("non c'è più posto per altri ospiti".into(), true))
        }
    }

    fn quit(&mut self, id: u64, group: &str) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (org, me) = (s.org.clone(), s.me.tag.clone());
        let Some(at) = self.circles.iter().position(|c| c.org == org && c.group.id == group && c.group.has(&me)) else {
            return;
        };
        if let Some(h) = self.circles[at].host.clone() {
            self.fed.leave(&h, group, &me);
        }
        let g = &mut self.circles[at];
        if g.group.by == me {
            self.circles.remove(at);
        } else if !g.group.members.is_empty() {
            g.group.members.retain(|m| *m != me);
            g.since.remove(&me);
        }
        self.align(group);
        self.evict();
        self.dirty = true;
        self.refresh();
    }

    /// Le mie preferenze, la mia chiave, il mio stato, fin dove ho letto.
    fn mine(&mut self, id: u64, a: Ask) {
        let Some(s) = self.sessions.get(&id).filter(|s| s.chat.is_some()) else { return };
        let (org, me, email, level) = (s.org.clone(), s.me.tag.clone(), s.email.clone(), s.level);
        let mail = self.rules.mail;
        let short = |v: &[String]| v.len() <= 1000 && v.iter().all(|k| k.len() <= 64);
        let h = self.home(&org, &me);
        match a {
            Ask::Prefer { mut wishes } if [&wishes.keep, &wishes.seal, &wishes.mute].into_iter().all(|v| short(v)) => {
                if level < 6 {
                    // Chi non le conosce non le deve cancellare.
                    (wishes.folders, wishes.saved) = (h.wishes.folders.clone(), h.wishes.saved.clone());
                }
                let tidy = |f: &Folder| short(&f.chats) && !f.name.trim().is_empty() && f.name.chars().count() <= 40;
                let known = |m: &Mark| m.with.len() <= 64 && m.id.len() <= 64;
                if wishes.folders.len() > MAX_FOLDERS
                    || wishes.saved.len() > MAX_SAVED
                    || !wishes.folders.iter().all(tidy)
                    || !wishes.saved.iter().all(known)
                {
                    return;
                }
                wishes.mail = wishes.mail.filter(|_| mail && email.is_some()).map(|m| m.clamp(1, 24 * 60));
                h.email = email.filter(|_| wishes.mail.is_some());
                h.wishes = wishes;
            }
            Ask::Key { key, replace } => {
                let fine = key.len() == 86 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                if !fine || h.key == key || !(replace || h.key.is_empty()) {
                    return;
                }
                h.key = key;
            }
            Ask::Status { status, note } => (h.status, h.note) = (status, clean(&note, 80)),
            Ask::Read { with, at } if with.len() <= 64 && at <= now() + DAY * 1000 => {
                let old = h.read.entry(with).or_default();
                if *old >= at {
                    return;
                }
                *old = at;
                if h.read.len() > 5000 {
                    h.read.clear();
                }
                self.due.remove(&(org, me));
            }
            _ => return,
        }
        self.dirty = true;
        self.refresh();
    }

    fn typing(&mut self, id: u64, to: &str) {
        let Some(s) = self.sessions.get(&id).filter(|s| s.chat.is_some()) else { return };
        let me = s.me.tag.clone();
        let org = s.org.clone();
        let Some(readers) = self.readers(&s.org, &me, to) else { return };
        let tags: HashSet<&str> = readers.iter().map(|h| h.tag.as_str()).filter(|t| *t != me).collect();
        let with = if to == EVERYONE || is_group(to) { to.to_string() } else { me.clone() };
        let m = text(&Tell::Typing { with, by: Contact { tag: me.clone(), name: s.me.name.clone() } });
        for o in self.sessions.values().filter(|o| o.org == s.org && o.kind == Kind::Window && o.chat.is_some()) {
            // Se la coda è piena non importa: non è un messaggio.
            if tags.contains(o.me.tag.as_str()) && o.tx.capacity() > QUEUE / 2 {
                let _ = o.tx.try_send(m.clone());
            }
        }
        self.typing_out(&org, &me, to);
    }

    /// Chi ha chiesto un avviso per posta e adesso non c'è.
    fn remind(&mut self, org: &str, me: &Contact, to: &str, body: &Body) {
        if !body.letter() || !self.rules.mail {
            return;
        }
        let named = match body {
            Body::Text { mentions, .. } => mentions.clone(),
            _ => Vec::new(),
        };
        let open = to == EVERYONE || self.circle(org, &me.tag, to).is_some_and(|c| c.group.members.is_empty());
        let here: HashSet<&str> = self
            .sessions
            .values()
            .filter(|s| s.org == org && s.kind == Kind::Window)
            .map(|s| s.me.tag.as_str())
            .collect();
        let Some(readers) = self.readers(org, &me.tag, to) else { return };
        let away: Vec<(String, u32)> = readers
            .iter()
            .filter(|h| h.tag != me.tag && h.email.is_some() && !here.contains(h.tag.as_str()))
            // Dove scrivono tutti, solo se è nominato.
            .filter(|h| !open || named.iter().any(|n| *n == h.tag || n == EVERYONE))
            .filter_map(|h| Some((h.tag.clone(), h.wishes.mail?)))
            .collect();
        for (tag, minutes) in away {
            let at = Instant::now() + self.minute * minutes;
            let d = self.due.entry((org.into(), tag)).or_insert(Due { at, from: BTreeSet::new(), sent: false });
            if d.from.len() < 10 {
                d.from.insert(me.name.clone());
            }
        }
    }

    /// Avvisa i browser chiusi di queste persone. Se una è davanti a un altro dispositivo, no.
    fn ring(&mut self, org: &str, tags: &[String], note: &Note, with: &str) {
        let today = now() / 1000;
        for h in self.homes.iter().filter(|h| h.org == org && tags.contains(&h.tag) && h.status != Status::Quiet) {
            if self.sessions.values().any(|s| s.front && s.org == org && s.me.tag == h.tag) {
                continue;
            }
            // Chi non si vede da un mese potrebbe non essere più nel team.
            let on = h.devices.iter().filter(|d| today.saturating_sub(d.seen) < 30 * DAY);
            let bell = |d: &Plugged| {
                let p = d.push.as_ref()?;
                // Dopo un po' che non si vede, si dice solo che c'è qualcosa.
                let show = if today.saturating_sub(d.seen) < 3 * DAY { p.show } else { video::look::Show::Nothing };
                Some(Bell { to: p.clone(), note: show.dress(note.clone()), with: with.into() })
            };
            self.bells.extend(on.filter_map(bell));
        }
        let many = self.bells.len().saturating_sub(MAX_BELLS);
        self.bells.drain(..many);
    }

    fn bell(&mut self, org: &str, said: &Said) {
        let (me, to) = (&said.from, said.to.as_str());
        let about = if matches!(said.body, Body::Sealed(_)) { About::Sealed } else { About::Letter };
        let Some(text) = said.body.brief() else { return };
        if to == me.tag {
            if said.id.starts_with(REMINDER) {
                self.ring(org, &[to.into()], &Note::new("Promemoria", text, about), to);
            }
            return;
        }
        let named: &[String] = if let Body::Text { mentions, .. } = &said.body { mentions } else { &[] };
        let place = match self.circle(org, &me.tag, to) {
            _ if to == EVERYONE => " al team".into(),
            Some(c) => format!(" in {}", c.group.name),
            None => String::new(),
        };
        let with = if place.is_empty() { me.tag.as_str() } else { to };
        let Some(readers) = self.readers(org, &me.tag, to) else { return };
        let called = |h: &Home| named.iter().any(|n| *n == h.tag || n == EVERYONE);
        let wants = |h: &&&Home| h.tag != me.tag && (called(h) || !h.wishes.mute.iter().any(|m| m == with));
        let tags: Vec<String> = readers.iter().filter(wants).map(|h| h.tag.clone()).collect();
        self.ring(org, &tags, &Note::new(format!("{}{place}", me.name), text, about), with);
    }

    /// Un browser vuole gli avvisi a pagina chiusa, o non li vuole più.
    fn subscribe(&mut self, id: u64, push: Option<Push>) {
        let Some(s) = self.sessions.get(&id) else { return };
        let (org, tag, id) = (s.org.clone(), s.me.tag.clone(), mailbox(&s.org, &s.me.tag, &s.device));
        if let Some(p) = &push {
            // Lo stesso browser, prima con un altro accesso o un'altra persona.
            self.unsubscribe(&p.url);
        }
        if let Some(d) = self.home(&org, &tag).devices.iter_mut().find(|d| d.id == id) {
            d.push = push;
            self.dirty = true;
        }
    }

    /// Chi non fa più parte del team non riceve più avvisi, e non scrive più nemmeno in ritardo.
    fn silence(&mut self, org: &str, tag: &str) {
        for h in self.homes.iter_mut().filter(|h| h.org == org && h.tag == tag) {
            h.devices.iter_mut().for_each(|d| d.push = None);
            // Se torna, la dice di nuovo entrando.
            h.email = None;
        }
        self.later.retain(|p| p.org != org || p.said.from.tag != tag);
        self.dirty = true;
    }

    fn unsubscribe(&mut self, url: &str) {
        for d in self.homes.iter_mut().flat_map(|h| h.devices.iter_mut()) {
            if d.push.as_ref().is_some_and(|p| p.url == url) {
                d.push = None;
                self.dirty = true;
            }
        }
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

    /// Quanti indirizzi di fuori può ancora invitare oggi: il server non è fatto per spedire pubblicità.
    fn post_to(&mut self, org: &str, tag: &str, n: usize) -> bool {
        let today = now() / 1000 / DAY;
        self.invited.retain(|_, (day, _)| *day == today);
        let sum = &mut self.invited.entry((org.into(), tag.into())).or_insert((today, 0)).1;
        let fits = *sum + n <= MAX_INVITES;
        *sum += if fits { n } else { 0 };
        fits
    }

    /// Vero se il messaggio sta nel limite di chi lo manda.
    fn afford(&mut self, id: u64, cost: f32) -> bool {
        let Some(s) = self.sessions.get_mut(&id) else { return false };
        let (left, at) = s.budget;
        let left = (left + at.elapsed().as_secs_f32() * COSTLY_PER_SECOND).min(COSTLY_BURST);
        s.budget = (if left >= cost { left - cost } else { left }, Instant::now());
        left >= cost
    }

    fn refresh(&mut self) {
        // Chi è stato tolto esce anche dalla chiamata in corso.
        for s in self.sessions.values_mut() {
            let Session { org, me, joined, .. } = s;
            joined.retain(|j, _| self.shares.get(j).is_none_or(|l| l.admits(org, me)));
        }
        // Il controllo decade se chi lo aveva se n'è andato.
        let mut guests: HashMap<u32, Vec<Guest>> = HashMap::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        for s in self.sessions.values() {
            names.insert(s.me.id, s.me.name.clone());
            for (share, here) in &s.joined {
                let Here { mic, recording, hand, cam, captions, seat } = *here;
                let seat = Seat { id: seat, device: self.device(s), ..Seat::default() };
                let g = Guest { person: s.me.id, mic, recording, hand, cam, captions, seat };
                guests.entry(*share).or_default().push(g);
            }
        }
        for (id, l) in &mut self.shares {
            let mut g = guests.remove(id).unwrap_or_default();
            let here = self.sessions.values().any(|s| l.owned(s));
            l.share.control.retain(|c| here && g.iter().any(|g| g.person == *c));
            // Anche chi guarda senza dirlo deve comparire.
            for p in l.watching.keys() {
                if !g.iter().any(|g| g.person == *p) {
                    let seat = Seat { id: *p, ..Seat::default() };
                    g.push(Guest {
                        person: *p,
                        mic: false,
                        recording: false,
                        hand: false,
                        cam: false,
                        captions: false,
                        seat,
                    });
                }
            }
            g.sort_by_key(|g| (g.person, g.seat.id));
            // Il nome del dispositivo si dice solo se serve.
            let twice: Vec<u32> = g.windows(2).filter(|w| w[0].person == w[1].person).map(|w| w[0].person).collect();
            g.iter_mut().filter(|g| !twice.contains(&g.person)).for_each(|g| g.seat.device.clear());
            l.empty = if g.is_empty() { l.empty.or(Some(Instant::now())) } else { None };
            l.share.guests = g;
        }
        self.introduce();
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
        let homes: HashMap<_, _> = self.homes.iter().map(|h| ((h.org.as_str(), h.tag.as_str()), h)).collect();
        let mut cards: HashMap<&str, Vec<Card>> = HashMap::new();
        for h in &self.homes {
            let c = Card { tag: h.tag.clone(), status: h.status, note: h.note.clone(), key: h.key.clone() };
            cards.entry(&h.org).or_default().push(c);
        }
        let cards: HashMap<&str, String> =
            cards.into_iter().map(|(o, cards)| (o, json(&Tell::Cards { cards }))).collect();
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
            for x in &mut shares {
                x.pin.clone_from(&s.ticket);
                let seat = s.joined.get(&x.id).map(|h| h.seat);
                x.guests.iter_mut().for_each(|g| g.seat.mine = Some(g.seat.id) == seat);
            }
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
                        let seat = s.joined.get(&l.share.id).map(|h| h.seat);
                        let people = l.share.guests.iter().map(|g| Caller {
                            person: g.person,
                            name: name(g.person),
                            mic: g.mic,
                            recording: g.recording,
                            hand: g.hand,
                            cam: g.cam,
                            captions: g.captions,
                            seat: Seat { mine: Some(g.seat.id) == seat, ..g.seat.clone() },
                        });
                        Call {
                            id: l.share.id,
                            title: l.share.title.clone(),
                            by: l.share.by.clone(),
                            meeting: l.meeting.clone(),
                            ring: l.of.is_none() && l.meeting.is_none() && !l.only.is_empty(),
                            of: l.of,
                            people: people.collect(),
                            direct: self.direct(l),
                            rule: self.rules_direct(s, l),
                            away: None,
                        }
                    })
                    .chain(self.away(s))
                    .collect();
                calls.sort_by_key(|c| c.id);
                out.push(json(&Tell::Calls { calls }));
            }
            if s.chat.is_some() {
                let mine = |w: &&Waiter| w.org == s.org && self.hosts(*id, &w.knock.group);
                let list = self.knocks.iter().filter(mine).map(|w| w.knock.clone()).collect();
                out.push(json(&Tell::Knocks { list }));
                let mine = self.meetings.iter().filter(|p| p.visible(&s.org, &s.me.tag));
                let mut meetings: Vec<Meeting> = mine.map(|p| p.meeting.clone()).collect();
                meetings.sort_by_key(|m| (m.start, m.id.clone()));
                meetings.iter_mut().filter(|m| m.by.tag != s.me.tag).for_each(|m| m.emails.clear());
                out.push(json(&Tell::Meetings { meetings }));
                if s.kind == Kind::Window {
                    let contacts = contacts.get(s.org.as_str()).cloned().unwrap_or_default();
                    out.push(json(&Tell::Contacts { contacts }));
                    // Prima le chiavi, poi chi le deve usare.
                    out.extend(cards.get(s.org.as_str()).cloned());
                    out.push(json(&Tell::Office { office: Box::new(self.office(s, &homes)) }));
                    let mine = self.later.iter().filter(|p| p.org == s.org && p.said.from.tag == s.me.tag);
                    let mut list: Vec<Said> = mine.map(|p| p.said.clone()).collect();
                    list.sort_by_key(|s| s.at);
                    out.push(json(&Tell::Later { list }));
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
            if out != s.sent {
                let same = out.len() == s.sent.len();
                let new = |i: &usize| !same || out[*i] != s.sent[*i];
                // Chi c'è e chi trasmette vanno sempre insieme alle chiamate.
                let first = (0..out.len()).find(new).unwrap_or(0);
                let calls = out[first].starts_with("{\"t\":\"calls\"");
                let last = out.len() - 1;
                let all = (0..out.len()).filter(|i| new(i) || calls && *i == last);
                if all.into_iter().any(|i| s.tx.try_send(Message::text(out[i].clone())).is_err()) {
                    dead.push(*id);
                }
                updates.push((*id, out));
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
                | Ask::Hand { on: false, .. }
                | Ask::Camera { on: false, .. }
                | Ask::Captions { on: false, .. }
                | Ask::OpenLink { on: false, .. }
                | Ask::Point { .. }
                | Ask::Input { .. }
                | Ask::Peer { .. }
        );
        free |= matches!(&ask, Ask::LetControl { people, .. } if people.is_empty());
        if !free && !self.afford(id, 1.0) {
            return;
        }
        // Un ospite ascolta, guarda, parla e indica.
        let allowed = matches!(
            ask,
            Ask::Join { .. }
                | Ask::Leave { .. }
                | Ask::Mic { .. }
                | Ask::Hand { .. }
                | Ask::Cheer { .. }
                | Ask::Camera { .. }
                | Ask::Peer { .. }
                | Ask::Again { .. }
                | Ask::Board { op: Op::Add { .. } | Op::Undo { .. }, .. }
                | Ask::Point { .. }
                | Ask::Draw { .. }
        );
        // Chi viene da un'altra azienda può anche mostrare il suo schermo.
        let shows = matches!(
            ask,
            Ask::Share { group: None, .. }
                | Ask::End { .. }
                | Ask::AskControl { .. }
                | Ask::LetControl { .. }
                | Ask::Input { .. }
                | Ask::Recording { .. }
                | Ask::Captions { .. }
                | Ask::Caption { .. }
        );
        let guest = self.sessions.get(&id).filter(|s| guest_of(&s.me.tag).is_some());
        if !allowed && guest.is_some_and(|s| !shows || s.outer.is_none()) {
            return;
        }
        let Some(s) = self.sessions.get(&id) else { return };
        let (me, joined) = (s.me.clone(), |share: &u32| s.joined.contains_key(share));
        let visible = |share: &u32| self.shares.get(share).is_some_and(|l| l.visible(&s.org, &s.me));
        let owner = |share: &u32| self.shares.get(share).is_some_and(|l| l.owned(s));
        match ask {
            Ask::Hello { .. } => {}
            Ask::Bond { tag, yes } => self.bond(id, &tag, yes),
            Ask::Rename { device, name } => self.rename(id, &device, &name),
            Ask::Unplug { device } => self.unplug(id, &device),
            Ask::Push { push } => self.subscribe(id, push),
            Ask::Front { on } => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    s.front = on;
                }
            }
            Ask::Share { title, only, group } => {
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
                let room = group.as_ref().map(|g| self.circle(&org, &me.tag, g).map(|c| c.group.members.clone()));
                if let Some(None) = room {
                    return self.send(id, &Tell::Refused { message: "questa room non c'è più".into() });
                }
                let away = within.and_then(|l| l.away.clone());
                let (within, meeting, only) = match within {
                    _ if group.is_some() => (None, group, room.flatten().unwrap_or_default()),
                    Some(l) => {
                        let mut only = l.only.clone();
                        // Chi ha chiamato vede anche quello che mostrano gli altri.
                        if !only.is_empty() && !only.contains(&l.share.by.tag) {
                            only.push(l.share.by.tag.clone());
                        }
                        (Some(l.share.id), l.meeting.clone(), only)
                    }
                    None if s.outer.is_some() => return,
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
                    group: meeting.clone().filter(|m| is_group(m)),
                };
                if let Err(message) = meeting.as_ref().map_or(Ok(()), |m| self.touch(&org, m)) {
                    return self.send(id, &Tell::Refused { message });
                }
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
                    away,
                    asked: Vec::new(),
                    within,
                    of: None,
                    board: Board::default(),
                    direct: false,
                    pair: None,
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
                    self.sit(id, share);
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
            Ask::Hand { share, on } if s.joined.get(&share).is_some_and(|h| h.hand != on) => {
                self.sessions.get_mut(&id).unwrap().joined.get_mut(&share).unwrap().hand = on;
                self.refresh();
            }
            Ask::Camera { share, on } if s.joined.get(&share).is_some_and(|h| h.cam != on) => {
                let used = self.shares.get(&share).map_or(0, |l| l.share.guests.iter().filter(|g| g.cam).count());
                if on && used >= MAX_CAMERAS {
                    return self.notice(id, "ci sono già troppe webcam accese");
                }
                self.sessions.get_mut(&id).unwrap().joined.get_mut(&share).unwrap().cam = on;
                self.refresh();
            }
            Ask::Captions { share, on } if s.joined.get(&share).is_some_and(|h| h.captions != on) => {
                self.sessions.get_mut(&id).unwrap().joined.get_mut(&share).unwrap().captions = on;
                self.refresh();
            }
            Ask::Caption { share, who, text } if s.joined.get(&share).is_some_and(|h| h.captions) => {
                let who = if who == 0 { s.joined[&share].seat } else { who };
                let text = clean(&text, MAX_CAPTION);
                // In due senza server, qui non deve passare niente di quello che si dice.
                let fine = |l: &&Live| l.pair.is_none() && l.share.guests.iter().any(|g| g.seat.id == who);
                if text.is_empty() || self.shares.get(&share).filter(fine).is_none() {
                    return;
                }
                for to in self.members(share).into_iter().filter(|t| *t != id) {
                    self.send(to, &Tell::Caption { share, who, text: text.clone() });
                }
            }
            Ask::Cheer { share, emoji } if joined(&share) && CHEERS.contains(&&*emoji) => {
                let by = s.joined[&share].seat;
                for to in self.members(share) {
                    self.send(to, &Tell::Cheered { share, by, emoji: emoji.clone() });
                }
            }
            Ask::Busy { people, from, to, except }
                if people.len() <= 100 && to <= from.saturating_add(62 * DAY) && to < now() / 1000 + 400 * DAY =>
            {
                let busy = self.busy(&s.org, &people, from, to, &except);
                self.send(id, &Tell::Busy { busy });
            }
            Ask::Rooms { share, rooms } => self.rooms(id, share, rooms),
            Ask::Reunite { share } => self.reunite(id, share),
            Ask::Direct { share, on } => self.set_direct(id, share, on),
            Ask::Peer { share, token, news } => {
                let Some(p) = self.shares.get_mut(&share).and_then(|l| l.pair.as_mut()) else { return };
                if !p.two.contains(&id) || !crate::room::same(&p.token, &token) {
                    return;
                }
                p.said += news.len();
                if p.said <= MAX_NEWS {
                    let other = p.two[(p.two[0] == id) as usize];
                    self.send(other, &Tell::Peer { share, token, news });
                }
            }
            Ask::Again { share } => {
                let old = |p: &Pair| p.two.contains(&id) && p.since.elapsed() > Duration::from_secs(3);
                let Some(l) = self.shares.get_mut(&share).filter(|l| l.pair.as_ref().is_some_and(old)) else { return };
                l.pair = None;
                self.introduce();
            }
            Ask::Board { share, op } if joined(&share) => {
                let Some(l) = self.shares.get_mut(&share).filter(|l| l.call) else { return };
                match l.board.accept(op, me.id) {
                    Ok(Some(op)) => {
                        for to in self.members(share) {
                            self.send(to, &Tell::Board { share, op: op.clone() });
                        }
                    }
                    Ok(None) => {}
                    Err(e) => self.notice(id, &e),
                }
            }
            Ask::NotLater { id: said } => {
                let (org, before) = (s.org.clone(), self.later.len());
                self.later.retain(|p| p.org != org || p.said.from.tag != me.tag || p.said.id != said);
                if self.later.len() != before {
                    self.dirty = true;
                    self.refresh();
                }
            }
            Ask::Group { group } => self.group(id, group),
            Ask::Quit { group } => self.quit(id, &group),
            Ask::Room { code } => self.enter_room(id, &code),
            Ask::Admit { knock, yes } => self.admit(id, knock, yes),
            Ask::Oust { person } => self.oust(id, person),
            Ask::End { share }
                if self.shares.get(&share).is_some_and(|l| l.org == s.org && !l.call && l.share.by.id == me.id) =>
            {
                for to in self.owners(share) {
                    self.send(to, &Tell::Stop { share });
                }
            }
            Ask::Typing { to } => self.typing(id, &to),
            a @ (Ask::Prefer { .. } | Ask::Key { .. } | Ask::Status { .. } | Ask::Read { .. }) => self.mine(id, a),
            Ask::AskVoice { share, person } if joined(&share) => {
                for to in self.members(share) {
                    if self.sessions.get(&to).is_some_and(|s| s.me.id == person) {
                        self.send(to, &Tell::VoiceAsked { share, by: me.clone() });
                    }
                }
            }
            Ask::AskControl { share } if joined(&share) => {
                if self.hands_off(me.id) {
                    return self.notice(id, "l'altra azienda non permette il controllo da fuori");
                }
                for to in self.owners(share) {
                    self.send(to, &Tell::ControlAsked { share, by: me.clone() });
                }
            }
            Ask::LetControl { share, people }
                if owner(&share) && people.iter().any(|p| s.outer.is_none() && self.hands_off(*p)) =>
            {
                let _ = share;
                self.notice(id, "chi amministra non permette di dare il controllo ad altre aziende");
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
                if joined(&share)
                    && self.shares.get(&share).is_some_and(|l| l.share.control.contains(&me.id))
                    && !self.hands_off(me.id) =>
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

    /// In questa chiamata, o davanti a questo schermo, in due si può fare a meno del server.
    fn direct(&self, l: &Live) -> bool {
        let main = l.of.or(l.within).and_then(|m| self.shares.get(&m)).unwrap_or(l);
        self.stun.is_some() && self.room_of(main).map_or(main.direct, |c| c.group.direct == Some(true))
    }

    fn room_of(&self, l: &Live) -> Option<&Circle> {
        self.circles.iter().find(|c| c.org == l.org && Some(&c.group.id) == l.meeting.as_ref())
    }

    /// Lo decide chi gestisce la room, chi organizza la riunione o chi ha chiamato.
    fn busy(&self, org: &str, people: &[String], from: u64, to: u64, except: &str) -> Vec<(u64, u64)> {
        let inside = |b: &(u64, u64)| b.0 < to && from < b.1;
        let mut all = Vec::new();
        for p in self.meetings.iter().filter(|p| p.meeting.id != except && people.iter().any(|t| p.visible(org, t))) {
            let mut m = p.meeting.clone();
            if matches!(m.every, Every::Day | Every::Workday) && m.start + 7 * DAY < from {
                // Quelle passate da un pezzo non servono: si riparte da pochi giorni prima, alla stessa ora.
                m.start += (from - m.start) / DAY * DAY - 3 * DAY;
                let zone = if local(&m.zone, m.start).is_some() { &m.zone } else { "UTC" };
                let hour = local(zone, p.meeting.start).zip(local(zone, m.start));
                let exact = hour
                    .and_then(|(a, b)| b.date().to_datetime(a.time()).to_zoned_datetime(b.time_zone().clone()).ok());
                m.start = exact.map_or(m.start, |z| z.timestamp().as_second() as u64);
                if again(&mut m).is_none() {
                    continue;
                }
            }
            while m.start < to {
                all.push((m.start, m.end()));
                if again(&mut m).is_none() {
                    break;
                }
            }
        }
        let rooms = self.circles.iter().filter(|c| c.org == org && c.group.members.iter().any(|m| people.contains(m)));
        let events = rooms.filter_map(|c| c.group.door.as_ref()).filter(|d| !d.closed && d.start > 0);
        all.extend(events.map(|d| (d.start, d.end())));
        all.retain(inside);
        merge(all)
    }

    fn rules_direct(&self, s: &Session, l: &Live) -> bool {
        let main = l.of.and_then(|m| self.shares.get(&m)).unwrap_or(l);
        let planned = |m: &String| self.meetings.iter().find(|p| p.org == main.org && p.meeting.id == *m);
        let by = match (self.room_of(main), main.meeting.as_ref().and_then(planned)) {
            (Some(c), _) => &c.group.by,
            (_, Some(p)) => &p.meeting.by.tag,
            _ => &main.share.by.tag,
        };
        self.stun.is_some() && main.org == s.org && *by == s.me.tag
    }

    fn set_direct(&mut self, id: u64, share: u32, on: bool) {
        let (Some(s), Some(l)) = (self.sessions.get(&id), self.shares.get(&share).filter(|l| l.call)) else { return };
        if !self.rules_direct(s, l) {
            return self.notice(id, "lo decide chi gestisce la room o la chiamata");
        }
        let main = l.of.unwrap_or(share);
        match self.shares.get(&main).and_then(|l| self.room_of(l)).map(|c| c.group.id.clone()) {
            Some(g) => {
                self.circles.iter_mut().filter(|c| c.group.id == g).for_each(|c| c.group.direct = Some(on));
                self.dirty = true;
            }
            None => self.shares.get_mut(&main).unwrap().direct = on,
        }
        self.refresh();
    }

    /// Fa incontrare chi in una chiamata è rimasto in due, e separa chi non lo è più.
    fn introduce(&mut self) {
        let mut here: HashMap<u32, Vec<u64>> = HashMap::new();
        for (id, s) in &self.sessions {
            s.joined.keys().for_each(|j| here.entry(*j).or_default().push(*id));
        }
        let able = |id: &u64| self.sessions[id].level >= 5;
        let mut changed = Vec::new();
        for (share, l) in self.shares.iter().filter(|(_, l)| l.call) {
            let mut two = here.remove(share).unwrap_or_default();
            two.sort_unstable();
            let two = <[u64; 2]>::try_from(two).ok().filter(|t| t.iter().all(able) && self.direct(l));
            if two != l.pair.as_ref().map(|p| p.two) {
                changed.push((*share, two));
            }
        }
        for (share, two) in changed {
            let pair = two.map(|two| Pair { token: secret(), two, since: Instant::now(), said: 0 });
            let old = std::mem::replace(&mut self.shares.get_mut(&share).unwrap().pair, pair);
            for id in old.iter().flat_map(|p| p.two).filter(|_| two.is_none()) {
                self.send(id, &Tell::Apart { share });
            }
            let (Some([a, b]), Some(stun)) = (two, self.stun.clone()) else { continue };
            let token = self.shares[&share].pair.as_ref().unwrap().token.clone();
            // Mandando si può scoprire che uno se n'è andato: quello che serve si legge prima.
            let look = |id: &u64| self.sessions.get(id).and_then(|s| Some((s.web, s.joined.get(&share)?.seat)));
            let (Some((x, first)), Some((y, second))) = (look(&a), look(&b)) else { continue };
            let web = x || y;
            for (me, with, lead) in [(a, second, true), (b, first, false)] {
                self.send(me, &Tell::Meet { share, token: token.clone(), stun: stun.clone(), lead, with, web });
            }
        }
    }

    fn camera(&mut self, id: u64, v: Voice, jpeg: &[u8]) {
        let Some(s) = self.sessions.get_mut(&id) else { return };
        if s.shot.elapsed() < Duration::from_millis(25) || !s.joined.get(&v.share).is_some_and(|h| h.cam) {
            return;
        }
        s.shot = Instant::now();
        let out = Bytes::from(pack_camera(Voice { by: s.joined[&v.share].seat, ..v }, jpeg));
        for (to, o) in &self.sessions {
            if *to != id && o.joined.contains_key(&v.share) && o.tx.capacity() > QUEUE - CAMERA_QUEUE {
                let _ = o.tx.try_send(Message::Binary(out.clone()));
            }
        }
    }

    fn sound(&mut self, id: u64, data: &[u8]) {
        if let Ok((v, jpeg)) = unpack_camera(data) {
            return self.camera(id, v, jpeg);
        }
        let Ok((v, opus)) = unpack_voice(data) else { return };
        let Some(s) = self.sessions.get(&id).filter(|s| s.joined.get(&v.share).is_some_and(|h| h.mic)) else { return };
        let out = Bytes::from(pack_voice(Voice { by: s.joined[&v.share].seat, ..v }, opus));
        for (to, o) in &self.sessions {
            if *to != id && o.joined.contains_key(&v.share) && o.tx.capacity() > QUEUE - VOICE_QUEUE {
                let _ = o.tx.try_send(Message::Binary(out.clone()));
            }
        }
    }
}

impl Team {
    fn read(cfg: &crate::Config) -> Saved {
        let read = cfg.data.as_ref().and_then(|d| std::fs::read(d.join("team.json")).ok());
        match read.map(|b| serde_json::from_slice(&b)) {
            Some(Ok(s)) => s,
            None => Saved::default(),
            Some(Err(e)) => {
                // Meglio tenerne una copia che scriverci sopra.
                eprintln!("team.json non si legge ({e}): ne faccio una copia e riparto da vuoto");
                let d = cfg.data.as_ref().unwrap();
                let _ = std::fs::rename(d.join("team.json"), d.join("team.json.rovinato"));
                Saved::default()
            }
        }
    }

    pub fn new(cfg: &crate::Config) -> Self {
        let mut saved = Self::read(cfg);
        let mind = fed::Mind::new(cfg, &mut saved.fed);
        let verifier = cfg.oidc.clone().map(|o| Arc::new(Verifier::new(o)));
        let mail = cfg.smtp.as_ref().and_then(|s| {
            Mail::new(&s.url.0, &s.from, &s.server).map_err(|e| eprintln!("inviti per posta spenti: {e}")).ok()
        });
        let past = if cfg.oidc.is_some() && cfg.history != Rule::Off { Past::new(cfg) } else { None };
        let rules = Rules {
            history: if past.is_some() { cfg.history } else { Rule::Off },
            days: cfg.days,
            seal: cfg.encryption,
            guests: cfg.guests,
            mail: mail.is_some(),
        };
        if cfg.oidc.is_some() && cfg.history == Rule::On && past.is_none() {
            eprintln!("HISTORY=on richiede DATA o S3_ENDPOINT: la cronologia resta spenta");
        }
        let admin = cfg.oidc.as_ref().zip(cfg.zitadel.as_ref());
        Self {
            verifier,
            past: past.map(Arc::new),
            recheck: cfg.recheck,
            linger: cfg.linger,
            post: Post::new(cfg.amqp.as_ref().map(|a| a.0.as_str())),
            files: Files::new(cfg.data.as_ref(), cfg.max_file),
            mail: mail.map(Arc::new),
            pusher: cfg.oidc.as_ref().and_then(|_| Pusher::new(cfg.data.as_deref(), cfg.push.clone())),
            mind,
            admin: admin.map(|(o, z)| Admin::new(o, z.clone(), cfg.data.as_ref())),
            data: cfg.data.clone(),
            apps: Apps::new(cfg),
            saving: Mutex::default(),
            boot: secret(),
            inner: Mutex::new(Inner {
                homes: saved.homes,
                meetings: saved.meetings,
                circles: saved.circles,
                later: saved.later,
                fed: saved.fed,
                rules,
                stun: cfg.direct.then(|| cfg.stun.clone()),
                minute: cfg.minute,
                desk: admin.is_some(),
                ..Inner::default()
            }),
        }
    }

    /// Scrive caselle e riunioni. Tutto o niente, uno alla volta e sempre l'ultima versione.
    fn save(self: &Arc<Self>) {
        let team = self.clone();
        tokio::task::spawn_blocking(move || team.write());
    }

    fn write(&self) {
        let Some(dir) = &self.data else { return };
        {
            let _one = self.saving.lock().unwrap();
            let all = {
                let mut i = self.inner.lock().unwrap();
                i.dirty = false;
                serde_json::to_vec(&i.saved()).unwrap()
            };
            let tmp = dir.join("team.json.nuovo");
            let write = || {
                std::fs::create_dir_all(dir)?;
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
        }
    }

    /// Prima di spegnersi.
    pub async fn close(&self) {
        if self.inner.lock().unwrap().dirty {
            self.write();
        }
        if let Some(p) = &self.past {
            p.flush().await;
        }
    }

    /// Un allegato tenuto con la cronologia. Il suo nome lo sa solo chi ha ricevuto il messaggio.
    pub async fn kept_file(&self, pass: &str, id: &str) -> Option<(u64, axum::body::Body)> {
        let org = {
            let i = self.inner.lock().unwrap();
            let t = i.tickets.get(pass).filter(|t| t.valid(self.linger) && guest_of(&t.me.tag).is_none())?;
            short_hash(&t.org)
        };
        self.past.as_ref()?.file(&org, id).await
    }

    /// La conversazione conservata, e da quando questa persona può leggerla.
    fn story(&self, id: u64, with: &str) -> Result<(String, u64), String> {
        let mut i = self.inner.lock().unwrap();
        if !i.afford(id, 1.0) {
            return Err("troppe richieste insieme".into());
        }
        let s = i.sessions.get(&id).filter(|s| s.chat.is_some()).ok_or("la posta non è aperta")?;
        let (org, me) = (&s.org, &s.me.tag);
        i.readers(org, me, with).ok_or("questa conversazione non c'è")?;
        let home = i.homes.iter().find(|h| h.org == *org && h.tag == *me).map_or(0, |h| h.since);
        let since = match i.circle(org, me, with) {
            Some(c) if !c.group.members.is_empty() => c.since.get(me).copied().unwrap_or(home),
            _ => home,
        };
        Ok((conversation(org, me, with), since))
    }

    async fn past(&self, id: u64, with: String, before: u64) -> Tell {
        let get = async {
            let (conv, since) = self.story(id, &with)?;
            match &self.past {
                Some(p) => p.page(&conv, before, since).await,
                None => Ok((Vec::new(), false)),
            }
        };
        match get.await {
            Ok((said, more)) => Tell::Past { with, said, more },
            Err(message) => Tell::Notice { message },
        }
    }

    async fn purge(&self, id: u64, with: &str) -> Result<(), String> {
        let (conv, _) = self.story(id, with)?;
        let shared = {
            let i = self.inner.lock().unwrap();
            let me = i.sessions.get(&id).map(|s| s.me.tag.clone()).unwrap_or_default();
            with == EVERYONE || is_group(with) && !i.circles.iter().any(|c| c.group.id == with && c.group.by == me)
        };
        if shared {
            return Err("può cancellarla solo chi ha creato la room".into());
        }
        match &self.past {
            Some(p) => p.purge(&conv).await,
            None => Ok(()),
        }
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
        let (email, window) = (s.email.clone(), s.kind == Kind::Window);
        if window {
            i.due.remove(&(org.clone(), me.tag.clone()));
        }
        let h = i.home(&org, &me.tag);
        if h.wishes.mail.is_some() {
            h.email = email;
        }
        let mut new = h.name != me.name;
        h.name = me.name;
        // Un computer sparito da un mese non ha più una casella.
        h.boxes.retain(|b, seen| *b == name || today.saturating_sub(*seen) < 30 * DAY);
        if keeps {
            new |= h.boxes.insert(name.clone(), today).is_none_or(|old| today - old.min(today) > DAY);
        }
        let push = self.pusher.as_ref().map(|p| p.public.clone()).unwrap_or_default();
        let ready =
            Tell::Ready { boot: self.boot.clone(), pass, max_file: self.files.max, mail: self.mail.is_some(), push };
        i.baptize(&org, &me.tag);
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

    /// Prepara un messaggio, e dice in quali caselle va messo e se va conservato.
    fn say(&self, id: u64, said: String, to: String, body: Body) -> Result<Letter, String> {
        proper(&said, &body)?;
        // Chi torna in linea ne manda una per ogni messaggio trovato.
        let cost = if matches!(body, Body::Seen { .. }) { 0.1 } else { 1.0 };
        let mut i = self.inner.lock().unwrap();
        if !i.afford(id, cost) {
            return Err("troppi messaggi insieme: aspetta un momento".into());
        }
        let s = i.sessions.get(&id).filter(|s| s.chat.is_some()).ok_or("la posta non è aperta")?;
        let own = mailbox(&s.org, &s.me.tag, if s.chat == Some(true) { &s.device } else { "" });
        let (org, from) = (s.org.clone(), Contact { tag: s.me.tag.clone(), name: s.me.name.clone() });
        self.letter(&mut i, &org, &own, Said { id: said, from, to, at: now(), body })
    }

    /// Mette da parte un messaggio per dopo.
    fn later(&self, id: u64, said: String, to: String, body: Body, at: u64) -> Result<(), String> {
        proper(&said, &body)?;
        if !body.letter() || body.file().is_some() {
            return Err("si possono programmare solo messaggi scritti e sondaggi".into());
        }
        if at < now() || at > now() + 366 * DAY * 1000 {
            return Err("scegli un momento da adesso a un anno".into());
        }
        let mut i = self.inner.lock().unwrap();
        if !i.afford(id, 1.0) {
            return Err("troppi messaggi insieme: aspetta un momento".into());
        }
        let s = i.sessions.get(&id).filter(|s| s.chat.is_some()).ok_or("la posta non è aperta")?;
        let (org, from) = (s.org.clone(), Contact { tag: s.me.tag.clone(), name: s.me.name.clone() });
        i.readers(&org, &from.tag, &to).ok_or("questa conversazione non c'è")?;
        i.later.retain(|p| p.org != org || p.said.from.tag != from.tag || p.said.id != said);
        if i.later.iter().filter(|p| p.org == org && p.said.from.tag == from.tag).count() >= MAX_LATER {
            return Err("hai già troppi messaggi programmati".into());
        }
        i.later.push(Pending { org, said: Said { id: said, from, to, at, body } });
        i.dirty = true;
        i.refresh();
        Ok(())
    }

    /// I messaggi programmati da mandare adesso.
    fn ripe(&self) -> Vec<(String, Letter)> {
        let mut i = self.inner.lock().unwrap();
        let (ready, rest): (Vec<_>, Vec<_>) =
            std::mem::take(&mut i.later).into_iter().partition(|p| p.said.at <= now());
        i.later = rest;
        if ready.is_empty() {
            return Vec::new();
        }
        i.dirty = true;
        let mut out = Vec::new();
        for Pending { org, said } in ready {
            let said = Said { at: now(), ..said };
            // Nessuna casella esclusa: chi l'ha scritto lo ritrova anche qui.
            match self.letter(&mut i, &org, "", said.clone()) {
                Ok(l) => out.push((org, l)),
                Err(e) => {
                    let me = said.from.tag.clone();
                    let body = Body::text(format!("Un messaggio programmato non è partito: {e}."));
                    let note = Said { id: secret(), to: me, body, ..said };
                    out.extend(self.letter(&mut i, &org, "", note).ok().map(|l| (org, l)));
                }
            }
        }
        i.refresh();
        out
    }

    fn letter(&self, i: &mut Inner, org: &str, own: &str, said: Said) -> Result<Letter, String> {
        let (me, to, body) = (said.from.tag.as_str(), said.to.as_str(), &said.body);
        let gone = if is_group(to) { "questa room non c'è più" } else { "questa persona non è nel team" };
        // Una ricevuta direbbe che ci sono: a chi non è accettato non parte, senza farne un errore.
        if matches!(body, Body::Seen { .. }) && i.fed.shy(org, me, to) {
            return Ok(Letter { said, boxes: Vec::new(), kept: None, file: None, out: None });
        }
        let quiet = matches!(body, Body::Seen { .. } | Body::Delete { .. } | Body::Pin { .. });
        if !quiet {
            i.touch(org, to)?;
        }
        let out = i.exit(org, me, to, body)?;
        if let (Some(o), Some(f)) = (&out, body.file()) {
            if self.files.size(f).is_some_and(|s| s > o.max) {
                return Err(format!("l'altra azienda accetta file fino a {} MB", o.max >> 20));
            }
        }
        let readers = i.readers(org, me, to).ok_or(gone)?;
        let locked = matches!(body, Body::Sealed(_));
        if locked && i.rules.seal == Rule::Off {
            return Err("questo server non accetta messaggi cifrati".into());
        }
        // Le note a sé stessi non le deve proteggere nessun altro.
        if !quiet && !locked && to != me && i.sealed(org, me, to, &readers) {
            return Err("questa conversazione è cifrata: attiva la cifratura nelle impostazioni".into());
        }
        let kept = i.kept(me, to, &readers).then(|| conversation(org, me, to));
        let mut boxes = HashSet::new();
        for h in readers {
            boxes.extend(h.boxes.keys().cloned());
            let browser = i.sessions.values().any(|o| o.chat == Some(false) && o.org == h.org && o.me.tag == h.tag);
            if browser || h.boxes.is_empty() {
                boxes.insert(mailbox(&h.org, &h.tag, ""));
            }
        }
        boxes.remove(own);
        let boxes: Vec<String> = boxes.into_iter().collect();
        let mut hold = boxes.clone();
        hold.extend(out.iter().map(|o| o.queue.clone()));
        let file = match body.file() {
            Some(f) if !self.files.hold(f, own, &hold) => return Err("il file non è arrivato al server".into()),
            Some(f) => self.files.path(f).map(|p| (short_hash(org), f.to_string(), p)),
            None => None,
        };
        i.remind(org, &said.from, to, body);
        i.bell(org, &said);
        Ok(Letter { said, boxes, kept, file, out })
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

    /// Gli avvisi per posta da mandare adesso: indirizzo e chi ha scritto.
    fn overdue(&self) -> Vec<(String, Vec<String>)> {
        let mut i = self.inner.lock().unwrap();
        let mut out = Vec::new();
        let ready: Vec<_> = i
            .due
            .iter_mut()
            .filter(|(_, d)| !d.sent && d.at <= Instant::now())
            .map(|(k, d)| {
                // Uno solo, finché non torna.
                d.sent = true;
                (k.clone(), d.from.iter().cloned().collect::<Vec<_>>())
            })
            .collect();
        for ((org, tag), from) in ready {
            let h = i.homes.iter().find(|h| h.org == org && h.tag == tag && h.wishes.mail.is_some());
            out.extend(h.and_then(|h| h.email.clone()).map(|e| (e, from)));
        }
        out
    }

    /// Crea, cambia o annulla una riunione. Restituisce la posta da spedire.
    fn plan(self: &Arc<Self>, id: u64, m: Meeting, cancel: bool) -> Result<Vec<(Meeting, Vec<String>, News)>, String> {
        let mut i = self.inner.lock().unwrap();
        if !i.afford(id, 1.0) {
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
            let call = i
                .shares
                .values()
                .find(|l| l.call && l.of.is_none() && l.meeting.as_ref() == Some(&m.id))
                .map(|l| l.share.id);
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
        let guests = i.rules.guests;
        if m.link.is_some() && !guests {
            return Err("questo server non accetta ospiti senza account".into());
        }
        let fresh = before.as_ref().map_or(emails.len(), |b| emails.iter().filter(|e| !b.emails.contains(e)).count());
        if !i.post_to(&org, &by.tag, fresh) {
            return Err(format!("oggi hai già invitato troppe persone per posta: al massimo {MAX_INVITES} al giorno"));
        }
        // Chi è invitato per posta entra dal link, se gli ospiti sono ammessi. Chi è stato tolto lo conosce.
        let link = guests && (m.link.is_some() || !emails.is_empty());
        let less = |b: &&Meeting| {
            b.emails.iter().all(|e| emails.contains(e))
                && (m.invited.is_empty() || !b.invited.is_empty() && b.invited.iter().all(|t| m.invited.contains(t)))
        };
        let link = link.then(|| before.as_ref().filter(less).and_then(|b| b.link.clone()).unwrap_or_else(secret));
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
            every: m.every,
            offset: local(&m.zone, m.start).map_or(0, |z| z.offset().seconds()),
            zone: local(&m.zone, m.start).map_or(String::new(), |_| m.zone),
        };
        if new.link.is_none() {
            i.dismiss(&new.id);
        }
        let only = new.only();
        let running = i.shares.values_mut().filter(|l| l.meeting.as_ref() == Some(&new.id));
        running.for_each(|l| l.only.clone_from(&only));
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
    fn guest(
        &self,
        (name, device, level): (&str, &str, u32),
        meeting: &str,
        pin: &str,
        tx: Sender<Message>,
    ) -> Result<Way, (String, bool)> {
        let name = clean(name, 40);
        if name.is_empty() {
            return Err(("scrivi il tuo nome".into(), false));
        }
        let device = if device.is_empty() || device.len() > 64 { secret() } else { device.into() };
        let (org, meeting) = {
            let mut i = self.inner.lock().unwrap();
            if !i.rules.guests {
                return Err(("questo server non accetta ospiti: serve un account".into(), false));
            }
            if meeting.is_empty() {
                let Some(c) = i.door(pin) else { return Err((WRONG.into(), false)) };
                let (org, group) = (c.org.clone(), c.group.clone());
                let d = group.door.unwrap();
                let key = (group.id.clone(), device.clone());
                if d.closed {
                    return Err(("questa room è archiviata".into(), false));
                }
                let known = i.met.get(&key).copied();
                if known == Some(false) {
                    return Err(("ti hanno fatto uscire da questa room".into(), false));
                }
                i.room_for(&group.id)?;
                let there = i.call_of(&group.id).is_some_and(|l| i.staffed(l.share.id));
                let free = !d.ask && (d.on(now() / 1000) || d.start == 0 && there);
                if !free && known.is_none() {
                    if i.knocks.iter().filter(|w| w.knock.group == group.id).count() >= MAX_KNOCKS {
                        return Err(("stanno già aspettando in troppi: riprova tra poco".into(), true));
                    }
                    let (open, answer) = oneshot::channel();
                    let knock = Knock { id: rand::random(), group: group.id.clone(), name };
                    let (n, room) = (knock.id, (group.name, group.id));
                    i.knocks.push(Waiter { org, knock, open });
                    i.refresh();
                    return Ok(Way::Wait(n, room, answer));
                }
                (org, group.id)
            } else {
                let right = |p: &&Planned| {
                    p.meeting.id == meeting && p.meeting.link.as_ref().is_some_and(|k| crate::room::same(k, pin))
                };
                let Some(p) = i.meetings.iter().find(right) else {
                    return Err((WRONG.into(), false));
                };
                let call =
                    i.shares.values().find(|l| l.call && l.of.is_none() && l.meeting.as_deref() == Some(meeting));
                if !call.is_some_and(|l| i.family(l.share.id).any(|l| l.empty.is_none())) {
                    return Err(("la riunione non è ancora iniziata".into(), true));
                }
                i.room_for(meeting)?;
                (p.org.clone(), meeting.to_string())
            }
        };
        let sub = format!("{GUEST}{meeting}-{:08x}", rand::random::<u32>());
        let u = User {
            sub,
            name: format!("{name} (ospite)"),
            org,
            org_name: String::new(),
            email: None,
            expires: 0,
            since: 0,
            rank: Rank::Member,
        };
        let id = self.enter(u, Gadget { code: device, name: String::new(), web: true, level }, Kind::Window, tx);
        self.inner.lock().unwrap().call(id, String::new(), Vec::new(), Some(meeting));
        Ok(Way::In(id))
    }

    /// Aspetta che qualcuno faccia entrare l'ospite. None: se n'è andato, o la room si è chiusa.
    async fn wait(
        &self,
        ws: &mut WebSocket,
        n: u32,
        room: String,
        mut answer: oneshot::Receiver<bool>,
    ) -> Option<bool> {
        let _ = ws.send(text(&Tell::Waiting { room })).await;
        let mut ping = interval(PING);
        let end = tokio::time::sleep(PATIENCE);
        tokio::pin!(end);
        let yes = loop {
            tokio::select! {
                r = &mut answer => break r.ok(),
                m = ws.recv() => if !matches!(m, Some(Ok(_))) { break None },
                _ = ping.tick() => if ws.send(Message::Ping(Bytes::new())).await.is_err() { break None },
                _ = &mut end => break Some(false),
            }
        };
        let mut i = self.inner.lock().unwrap();
        i.knocks.retain(|w| w.knock.id != n);
        i.refresh();
        yes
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

    /// Se la room o la chiamata di questo schermo permette il collegamento diretto. `None`: lo sceglie chi trasmette.
    pub fn direct(&self, room: &str) -> Option<bool> {
        let i = self.inner.lock().unwrap();
        let l = i.shares.values().find(|l| l.share.room == room)?;
        (l.within.is_some() || i.room_of(l).is_some()).then(|| i.direct(l))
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

    /// Se qualcosa si è rotto mentre lo si cambiava, meglio farsi riavviare che rispondere a metà.
    pub fn well(&self) -> bool {
        !self.inner.is_poisoned()
    }

    /// Accesso tolto davvero, non linea caduta: finisce subito anche il video.
    fn expel(&self, id: u64) {
        let mut i = self.inner.lock().unwrap();
        let Some((org, person)) = i.sessions.get(&id).map(|s| (s.org.clone(), s.me.id)) else { return };
        i.tickets.retain(|_, t| t.org != org || t.me.id != person);
        i.shares.retain(|_, l| l.call || l.org != org || l.share.by.id != person);
        let out = i.sessions.get(&id).map(|s| s.me.tag.clone()).unwrap_or_default();
        i.silence(&org, &out);
        i.sessions.retain(|_, s| s.org != org || s.me.id != person);
        i.refresh();
    }

    /// Chi è stato disattivato o eliminato esce subito, senza aspettare il prossimo controllo.
    fn changed(&self, c: Change, by: (&str, &str)) {
        let mut i = self.inner.lock().unwrap();
        let gone = match &c {
            Change::Out { org, sub, .. } => (org, Some(tag(org, sub))),
            Change::Gone { org } => (org, None),
            Change::Rank { org, sub, admin } => {
                let t = tag(org, sub);
                for s in i.sessions.values_mut().filter(|s| s.org == *org && s.me.tag == t) {
                    s.rank = if *admin { Rank::Admin.max(s.rank) } else { Rank::Member };
                }
                return i.refresh();
            }
        };
        let hit = |org: &str, t: &str| org == gone.0 && gone.1.as_ref().is_none_or(|g| g == t);
        let out: Vec<u64> = i.sessions.iter().filter(|(_, s)| hit(&s.org, &s.me.tag)).map(|(id, _)| *id).collect();
        i.tickets.retain(|_, t| !hit(&t.org, &t.me.tag));
        i.shares.retain(|_, l| l.call && gone.1.is_some() || !hit(&l.org, &l.share.by.tag));
        out.into_iter().for_each(|id| i.forget(id));
        if let Some(t) = &gone.1 {
            i.silence(gone.0, t);
        }
        if !matches!(c, Change::Out { forever: false, .. }) {
            i.homes.retain(|h| !hit(&h.org, &h.tag));
            i.later.retain(|l| !hit(&l.org, &l.said.from.tag));
            if let Some(t) = &gone.1 {
                i.fed.forget(gone.0, t);
            }
            if let Some(t) = &gone.1 {
                i.inherit(gone.0, t, (by.0 == gone.0).then_some(by.1));
            }
        }
        if gone.1.is_none() {
            i.circles.retain(|c| c.org != *gone.0);
            i.meetings.retain(|m| m.org != *gone.0);
        }
        i.dirty = true;
        i.refresh();
    }

    /// Prima si richiede a Zitadel chi è e cosa può fare, a ogni richiesta.
    async fn admin(&self, a: &Access, act: Act) -> Tell {
        let sorry = |message: String| Tell::Desk { desk: None, message, ok: false };
        let Some(admin) = &self.admin else { return sorry("questo server non gestisce le persone".into()) };
        let me = match a.verifier.user(&a.sub, a.expires, &a.token).await {
            Ok(u) => u,
            Err(Denied::Login(m) | Denied::Role(m) | Denied::Unavailable(m)) => return sorry(m),
        };
        // Eliminata un'organizzazione, si torna alla propria.
        let org = if matches!(act, Act::RemoveCompany { .. }) { String::new() } else { act.org().to_string() };
        let asked = act.clone();
        let (message, ok) = match admin.act(&me, act).await {
            Ok((m, change)) => {
                if let Some(c) = change {
                    self.changed(c, (&me.org, &tag(&me.org, &me.sub)));
                }
                (m, true)
            }
            Err(e) => (e, false),
        };
        // Gli elenchi di Zitadel arrivano un attimo dopo: si aspetta che dicano quello che si è appena fatto.
        let mut desk = admin.desk(&me, &org).await;
        for _ in 0..15 {
            if !ok || desk.as_ref().is_ok_and(|d| crate::admin::shows(d, &asked)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            desk = admin.desk(&me, &org).await;
        }
        match desk {
            Ok(d) => Tell::Desk { desk: Some(Box::new(d)), message, ok },
            Err(e) => sorry(if message.is_empty() { e } else { message }),
        }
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

    /// Questo dispositivo, o l'accesso che usa, è stato scollegato.
    fn is_cut(&self, u: &User, device: &str) -> bool {
        let i = self.inner.lock().unwrap();
        let tag = tag(&u.org, &u.sub);
        let id = mailbox(&u.org, &tag, device);
        let home = i.homes.iter().find(|h| h.org == u.org && h.tag == tag);
        home.is_some_and(|h| {
            // Browser e app dello stesso computer possono avere lo stesso accesso: chi c'era già resta.
            let known = h.devices.iter().any(|d| d.id == id);
            h.cut.iter().any(|c| c.id == id || !known && c.since != 0 && c.since == u.since)
        })
    }

    fn enter(&self, u: User, gadget: Gadget, kind: Kind, tx: Sender<Message>) -> u64 {
        let mut i = self.inner.lock().unwrap();
        i.next += 1;
        let id = i.next;
        let n = i.ids.len() as u32 + 1;
        // `expires` a zero lo mette solo `guest`: un accesso vero non può fingersi ospite, né il contrario.
        let tag = if u.expires == 0 { u.sub.clone() } else { tag(&u.org, &u.sub) };
        if u.expires != 0 {
            i.plug(&u, &tag, &gadget);
        }
        let (device, level, web) = (gadget.code, gadget.level, gadget.web);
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
        let _ = tx.try_send(text(&Tell::Welcome {
            me: me.clone(),
            team: u.org_name,
            level: LEVEL,
            app: self.apps.version(),
        }));
        let (joined, budget) = (HashMap::new(), (COSTLY_BURST, Instant::now()));
        let s = Session {
            org: u.org,
            me,
            device,
            kind,
            tx,
            joined,
            sent: Vec::new(),
            ticket,
            budget,
            chat: None,
            email: u.email,
            rank: u.rank,
            front: false,
            level,
            web,
            shot: Instant::now(),
            outer: None,
        };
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
    let _ = ws.send(text(&Tell::Error { message, again, cut: false })).await;
    crate::session::farewell(ws).await;
}

/// Il dispositivo da cui si entra, come si presenta.
#[derive(Default)]
struct Gadget {
    code: String,
    name: String,
    web: bool,
    level: u32,
}

/// Chi è entrato, e come si controlla che possa ancora restare.
struct Access {
    verifier: Arc<Verifier>,
    sub: String,
    expires: u64,
    token: String,
}

pub async fn run(team: Arc<Team>, verifier: Arc<Verifier>, mut ws: WebSocket, pass: Pass) {
    let mut pass = Some(pass);
    let hello = match timeout(Duration::from_secs(5), ws.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => parse(&t),
        _ => return,
    };
    let (tx, out) = channel(QUEUE);
    let differs = |v: u32| match v {
        TEAM_VERSION => None,
        v if v < TEAM_VERSION => Some("la tua app è troppo vecchia per questo server: aggiornala"),
        _ => Some("questo server è troppo vecchio per la tua app: va aggiornato"),
    };
    let (id, access) = match hello {
        Ok(Ask::Hello { version, level, id_token, access_token, device, kind, name, web }) => {
            if let Some(m) = differs(version).or((device.len() > 64).then_some("primo messaggio non valido")) {
                return refuse(ws, m.into(), false).await;
            }
            let user = match verifier.check(&id_token, &access_token).await {
                Ok(u) => u,
                Err(Denied::Login(m)) => return refuse(ws, m, true).await,
                Err(Denied::Role(m)) => return refuse(ws, m, false).await,
                Err(Denied::Unavailable(_)) => return, // chi chiama riprova da solo
            };
            let access = Access { verifier, sub: user.sub.clone(), expires: user.expires.max(1), token: access_token };
            if team.is_cut(&user, &device) {
                let message = "questo dispositivo è stato scollegato: accedi di nuovo".into();
                let _ = ws.send(text(&Tell::Error { message, again: false, cut: true })).await;
                return;
            }
            let gadget = Gadget { code: device, name, web, level };
            (team.enter(User { expires: access.expires, ..user }, gadget, kind, tx), Some(access))
        }
        Ok(Ask::Guest { version, level, name, meeting, pin, device }) => {
            if let Some(m) = differs(version) {
                return refuse(ws, m.into(), false).await;
            }
            if pass.as_ref().is_some_and(Pass::locked) {
                return refuse(ws, "troppi tentativi: aspetta un minuto".into(), true).await;
            }
            let device = if device.is_empty() { secret() } else { device };
            let mut way = team.guest((&name, &device, level), &meeting, &pin, tx.clone());
            if let Ok(Way::Wait(n, room, answer)) = way {
                // Alla porta non conta più tra chi non si è presentato: ne aspettano pochi per room.
                drop(pass.take());
                let Some(yes) = team.wait(&mut ws, n, room.0, answer).await else { return };
                if !yes {
                    return refuse(ws, "non ti hanno fatto entrare".into(), false).await;
                }
                team.inner.lock().unwrap().met.insert((room.1, device.clone()), true);
                way = team.guest((&name, &device, level), &meeting, &pin, tx.clone());
            }
            // Ne resta una sola copia, nella sessione: chi viene mandato via si scollega subito.
            drop(tx);
            match way {
                Ok(Way::In(id)) => (id, None),
                Ok(Way::Wait(..)) => return,
                Err((m, again)) => {
                    if let Some(p) = pass.filter(|_| m == WRONG) {
                        p.failed();
                    }
                    return refuse(ws, m, again).await;
                }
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
                        Ok(Ask::Push { push: Some(p) }) if !team.pusher.as_ref().is_some_and(|x| x.valid(&p)) => {
                            let m = "questo browser usa un servizio di avvisi che il server non conosce";
                            team.inner.lock().unwrap().notice(id, m);
                        }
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
                        Ok(Ask::Later { id: said, to, body, at }) => {
                            if let Err(e) = team.later(id, said, to, body, at) {
                                team.inner.lock().unwrap().notice(id, &e);
                            }
                        }
                        Ok(Ask::Past { with, before }) => {
                            let r = team.past(id, with, before).await;
                            if !matches!(timeout(Duration::from_secs(20), sink.send(text(&r))).await, Ok(Ok(()))) { break }
                        }
                        Ok(Ask::Admin { act }) => {
                            let Some(a) = &access else { continue };
                            let r = team.admin(a, act).await;
                            if !matches!(timeout(Duration::from_secs(10), sink.send(text(&r))).await, Ok(Ok(()))) { break }
                        }
                        Ok(Ask::Find { address }) => {
                            let r = team.find(id, &address).await;
                            if !matches!(timeout(Duration::from_secs(10), sink.send(text(&r))).await, Ok(Ok(()))) { break }
                        }
                        Ok(Ask::Deal { deal }) => {
                            let Some(a) = &access else { continue };
                            let r = team.deal(id, a, deal).await;
                            let ok = r.is_ok();
                            let r = Tell::Desk { desk: None, message: r.unwrap_or_else(|e| e), ok };
                            if !matches!(timeout(Duration::from_secs(10), sink.send(text(&r))).await, Ok(Ok(()))) { break }
                        }
                        Ok(Ask::Purge { with }) => {
                            let message = match team.purge(id, &with).await {
                                Ok(()) => "Conversazione cancellata dal server.".into(),
                                Err(e) => e,
                            };
                            team.inner.lock().unwrap().notice(id, &message);
                        }
                        Ok(Ask::Plan { meeting }) => planned(team, id, meeting, false),
                        Ok(Ask::Cancel { meeting }) => planned(team, id, Meeting { id: meeting, ..Meeting::default() }, true),
                        Ok(a) => team.inner.lock().unwrap().handle(id, a),
                        Err(_) => {}
                    },
                    Some(Ok(Message::Binary(b))) => team.inner.lock().unwrap().sound(id, &b),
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
                if let Some(file) = said.body.file() {
                    files.insert(n, file.into());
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
                let _ = sink.send(text(&Tell::Error { message: "accesso scaduto".into(), again: true, cut: false })).await;
                break;
            }
            _ = recheck.tick(), if access.is_some() => {
                let a = access.as_ref().unwrap();
                let error = match a.verifier.user(&a.sub, a.expires, &a.token).await {
                    Err(Denied::Login(m)) => Tell::Error { message: m, again: true, cut: false },
                    Err(Denied::Role(m)) => Tell::Error { message: m, again: false, cut: false },
                    Ok(u) => {
                        let mut i = team.inner.lock().unwrap();
                        if let Some(s) = i.sessions.get_mut(&id).filter(|s| s.rank != u.rank) {
                            s.rank = u.rank;
                            i.refresh();
                        }
                        continue;
                    }
                    Err(Denied::Unavailable(_)) => continue,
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

/// Un messaggio pronto da consegnare.
struct Letter {
    said: Said,
    boxes: Vec<String>,
    /// Con che nome si conserva, se si conserva.
    kept: Option<String>,
    file: Option<(String, String, PathBuf)>,
    /// Va anche a un'altra azienda.
    out: Option<fed::Exit>,
}

/// L'ora in quel fuso. None se il fuso non esiste.
fn local(zone: &str, secs: u64) -> Option<jiff::ZonedDateTime> {
    let fine = !zone.is_empty() && zone.len() <= 64;
    let tz = fine.then(|| jiff::tz::TimeZone::get(zone).ok()).flatten()?;
    Some(jiff::Timestamp::from_second(secs as i64).ok()?.to_zoned_datetime(tz))
}

/// Porta una riunione che si ripete alla prossima volta, alla stessa ora di chi l'ha creata.
fn again(m: &mut Meeting) -> Option<()> {
    let z = local(&m.zone, m.start).or_else(|| local("UTC", m.start))?;
    let zero = jiff::civil::date(1970, 1, 1);
    let day = m.every.after((z.date() - zero).get_days().into())?;
    let (year, month, d) = video::chat::date(day);
    let date = jiff::civil::Date::new(year as i16, month as i8, d as i8).ok()?;
    let next = date.to_datetime(z.time()).to_zoned_datetime(z.time_zone().clone()).ok()?;
    (m.start, m.offset) = (next.timestamp().as_second() as u64, next.offset().seconds());
    Some(())
}

/// I lavori da fare ogni tanto: salvare, mandare gli avvisi, buttare il vecchio.
pub async fn chores(team: Arc<Team>) {
    let mut tick = interval(Duration::from_secs(1));
    let mut n = 0u64;
    loop {
        tick.tick().await;
        if team.inner.lock().unwrap().dirty {
            team.save();
        }
        if let Some(p) = &team.past {
            p.flush().await;
            if n.is_multiple_of(6 * 3600) {
                p.sweep().await;
            }
        }
        n += 1;
        if n.is_multiple_of(30) {
            let mut i = team.inner.lock().unwrap();
            i.advance(now() / 1000);
            i.tidy(now() / 1000);
        }
        for (org, l) in team.ripe() {
            let said = l.said.clone();
            if let Err(e) = post(&team, l).await {
                // Si riprova tra un minuto: chi l'ha scritto non deve accorgersene.
                eprintln!("messaggio programmato non consegnato: {e}");
                let mut i = team.inner.lock().unwrap();
                i.later.push(Pending { org, said: Said { at: now() + 60_000, ..said } });
                i.dirty = true;
            }
        }
        let bells = std::mem::take(&mut team.inner.lock().unwrap().bells);
        if !bells.is_empty() {
            let team = team.clone();
            tokio::spawn(async move {
                let Some(p) = &team.pusher else { return };
                for url in p.ring(bells).await {
                    team.inner.lock().unwrap().unsubscribe(&url);
                }
            });
        }
        if let Some(mail) = &team.mail {
            for (to, from) in team.overdue() {
                if let Err(e) = mail.unread(&to, &from).await {
                    eprintln!("avviso non spedito: {e}");
                }
            }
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
async fn deliver(team: &Arc<Team>, id: u64, said: &str, to: String, body: Body) -> Tell {
    let fail = |message| Tell::Unsent { id: said.into(), message };
    match team.say(id, said.into(), to, body) {
        Ok(l) => post(team, l).await.unwrap_or_else(fail),
        Err(e) => fail(e),
    }
}

async fn post(team: &Arc<Team>, l: Letter) -> Result<Tell, String> {
    let Letter { said: s, boxes, kept, file, out } = l;
    let keep = kept.zip(team.past.clone());
    if let (Some((_, past)), Some((org, id, path))) = (&keep, &file) {
        // Prima di consegnarlo: appena lo hanno tutti, l'originale sparisce.
        let _ = past.keep_file(org, id, path).await;
    }
    let data = json(&s);
    for b in boxes {
        team.post.put(&b, &data).await?;
    }
    if let Some(o) = &out {
        team.dispatch(o, &s).await?;
    }
    let sent = Tell::Sent { id: s.id.clone(), at: s.at };
    if let Some((conv, past)) = keep {
        // Un S3 lento non deve far aspettare chi scrive.
        tokio::spawn(async move { past.add(&conv, &s).await });
    }
    Ok(sent)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn room(id: &str, by: &str, members: &[&str], door: Option<Door>) -> Circle {
        let members: Vec<String> = members.iter().map(|m| m.to_string()).collect();
        let since = members.iter().zip(1..).map(|(m, n)| (m.clone(), n)).collect();
        let group = Group { id: id.into(), name: id.into(), by: by.into(), members, door, direct: None };
        Circle { org: "o".into(), group, since, ..Circle::default() }
    }

    #[test]
    fn le_room_si_archiviano_da_sole() {
        let door = |start, minutes, once, used| Some(Door { start, minutes, once, used, ..Door::default() });
        let circles = vec![
            room("fissa", "a", &["a"], None),
            room("usata", "a", &["a"], door(0, 0, false, 100 * DAY)),
            room("dimenticata", "a", &["a"], door(0, 0, false, 0)),
            room("futura", "a", &["a"], door(500 * DAY, 60, false, 0)),
            room("finita", "a", &["a"], door(300 * DAY, 60, true, 299 * DAY)),
            room("riapribile", "a", &["a"], door(300 * DAY, 60, false, 299 * DAY)),
        ];
        let mut i = Inner { circles, ..Inner::default() };
        i.tidy(400 * DAY);
        let closed = i.circles.iter().filter(|c| c.group.door.as_ref().is_some_and(|d| d.closed));
        let closed: Vec<&str> = closed.map(|c| c.group.id.as_str()).collect();
        assert_eq!(closed, ["dimenticata", "finita"]);
        assert!(i.dirty && i.touch("o", "finita").is_err() && i.touch("o", "usata").is_ok());
    }

    #[test]
    fn i_gruppi_di_chi_non_c_e_piu_passano_a_un_altro() {
        let circles = vec![
            room("suo", "via", &["via", "b", "c"], None),
            room("solo suo", "via", &["via"], None),
            room("aperto", "via", &[], None),
            room("di altri", "b", &["b", "via"], None),
        ];
        let mut i = Inner { circles, ..Inner::default() };
        let mut other = Inner { circles: i.circles.clone(), ..Inner::default() };
        i.inherit("o", "via", Some("capo"));
        let see = |i: &Inner| -> Vec<String> {
            i.circles.iter().map(|c| format!("{} {} {}", c.group.id, c.group.by, c.group.members.join("+"))).collect()
        };
        assert_eq!(see(&i), ["suo capo b+c+capo", "solo suo capo capo", "aperto capo ", "di altri b b"]);
        other.inherit("o", "via", None);
        assert_eq!(see(&other), ["suo b b+c", "aperto  ", "di altri b b"], "vuoto non diventa aperto a tutti");
    }

    #[test]
    fn le_nove_restano_le_nove() {
        let at = |t: &str| t.parse::<jiff::Timestamp>().unwrap().as_second() as u64;
        // La domenica in mezzo comincia l'ora legale.
        let start = at("2027-03-26T09:00:00+01:00");
        let mut m = Meeting { start, every: Every::Workday, zone: "Europe/Rome".into(), ..Meeting::default() };
        again(&mut m).unwrap();
        assert_eq!((m.start, m.offset), (at("2027-03-29T09:00:00+02:00"), 7200));
        m.every = Every::Never;
        assert!(again(&mut m).is_none());
        assert!(local("Marte/Olimpo", 0).is_none() && local("../../etc/passwd", 0).is_none());
    }

    fn team(cfg: crate::Config) -> Team {
        Team::new(&crate::Config { oidc: Some(crate::oidc::Oidc::default()), ..cfg })
    }

    fn enter(t: &Team, who: &str, device: &str) -> (u64, tokio::sync::mpsc::Receiver<Message>) {
        let (tx, rx) = channel(QUEUE);
        let u = User {
            sub: who.into(),
            name: who.into(),
            org: "o".into(),
            org_name: String::new(),
            email: None,
            expires: 0,
            since: 0,
            rank: Rank::Member,
        };
        let g = Gadget { code: device.into(), name: String::new(), web: false, level: 7 };
        (t.enter(u, g, Kind::Window, tx), rx)
    }

    #[test]
    fn chi_cade_mentre_ci_si_incontra_non_ferma_il_server() {
        let t = team(crate::Config { direct: true, ..crate::Config::default() });
        let ((a, gone), (b, _b), (c, _c)) = (enter(&t, "a", "1"), enter(&t, "b", "2"), enter(&t, "c", "3"));
        {
            let mut i = t.inner.lock().unwrap();
            i.handle(a, Ask::Call { title: "x".into(), only: vec![], meeting: None });
            let share = *i.shares.keys().next().unwrap();
            i.handle(a, Ask::Direct { share, on: true });
            i.handle(b, Ask::Join { share });
            i.handle(c, Ask::Join { share });
            assert_eq!(i.members(share).len(), 3);
        }
        // Il primo è caduto ma il server non lo sa ancora: esce il terzo, e lui va avvisato.
        drop(gone);
        t.leave(c);
        assert!(t.well());
        let i = t.inner.lock().unwrap();
        assert!(!i.sessions.contains_key(&a) && i.sessions.contains_key(&b));
    }

    #[test]
    fn una_riunione_vecchia_si_ritrova_lo_stesso() {
        let at = |t: &str| t.parse::<jiff::Timestamp>().unwrap().as_second() as u64;
        for every in [Every::Day, Every::Workday] {
            let zone = "Europe/Rome".to_string();
            let id = "m".to_string();
            let m =
                Meeting { id, start: at("2025-01-07T09:00:00+01:00"), minutes: 30, every, zone, ..Meeting::default() };
            let i = Inner { meetings: vec![Planned { org: "o".into(), meeting: m }], ..Inner::default() };
            let (from, to) = (at("2027-03-25T00:00:00+01:00"), at("2027-03-30T00:00:00+02:00"));
            let all = i.busy("o", &["x".into()], from, to, "");
            assert_eq!(all.len(), if every == Every::Day { 5 } else { 3 });
            assert_eq!(all[0].0, at("2027-03-25T09:00:00+01:00"));
            assert_eq!(all.last().unwrap().0, at("2027-03-29T09:00:00+02:00"));
        }
    }

    #[test]
    fn gli_inviti_di_un_giorno_hanno_un_limite() {
        let mut i = Inner::default();
        assert!(i.post_to("o", "a", MAX_INVITES) && !i.post_to("o", "a", 1) && i.post_to("o", "b", 1));
    }
}
