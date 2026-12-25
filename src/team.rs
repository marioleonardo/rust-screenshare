//! Collegamento al team: presenza, avvisi, voce, richieste. Uno per processo.

use crate::login::{self, Failure, Tokens};
use crate::recording::{Names, Packet, Source, Tap};
use crate::voice::{self, Voice};
use crate::Notify;
use futures_util::{SinkExt, StreamExt};
use relay::tokio_tungstenite::tungstenite::Message;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;
use video::proto::Shape;
use video::team::*;

/// Il server si fa sentire ogni 50 secondi.
const SILENCE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Connecting,
    Online,
    Offline(String),
    /// L'accesso è scaduto o revocato.
    Login,
    Denied(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wants {
    /// Vogliono che parli io.
    Voice,
    /// Vogliono usare il mio mouse e la mia tastiera.
    Control,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub share: u32,
    pub by: Person,
    pub wants: Wants,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Granted {
    pub share: u32,
    pub room: String,
    pub pin: String,
    pub key: String,
}

#[derive(Clone, Default)]
pub struct State {
    pub phase: Phase,
    pub me: Option<Person>,
    pub team: String,
    pub people: Vec<Person>,
    pub shares: Vec<Share>,
    /// Vero dopo il primo elenco: prima, "nessuno trasmette" non vuol dire nulla.
    pub listed: bool,
    pub requests: Vec<Request>,
    pub pointers: HashMap<(u32, u32), ([f32; 2], Instant)>,
    /// Chi si è sentito da poco.
    pub talking: HashMap<(u32, u32), Instant>,
    pub granted: Option<Granted>,
    pub refused: Option<String>,
    /// PIN dei link aperti a tutti, per trasmissione.
    pub links: HashMap<u32, String>,
    /// Un'altra finestra è aperta su questo computer (solo per l'agente).
    pub window: bool,
    /// Trasmissione per cui il microfono è aperto.
    pub mic: Option<u32>,
}

impl State {
    pub fn name(&self, person: u32) -> &str {
        let known = self.people.iter().chain(self.shares.iter().map(|s| &s.by)).find(|p| p.id == person);
        known.map_or("Qualcuno", |p| &p.name)
    }

    pub fn share(&self, id: u32) -> Option<&Share> {
        self.shares.iter().find(|s| s.id == id)
    }
}

enum Cmd {
    Ask(Ask),
    Voice(Vec<u8>),
}

/// Quello che gli altri fanno sulla mia trasmissione. Arriva dal thread di rete, così funziona
/// anche con la finestra ridotta a icona.
pub enum Remote {
    Shape(Shape),
    Input(Input),
}

type Handler = Box<dyn FnMut(Remote) + Send>;

struct Shared {
    handler: Mutex<Option<(u32, Handler)>>,
    /// A chi ho concesso io il controllo, e su quale trasmissione: non basta che lo dica il server.
    allowed: Mutex<Option<(u32, u32)>>,
    state: Mutex<State>,
    /// Trasmissioni seguite: dopo una caduta ci si rientra.
    joined: Mutex<HashSet<u32>>,
    /// Quelle di cui si vuole sentire la voce.
    muted: Mutex<HashSet<u32>>,
    voice: Mutex<Option<Voice>>,
    tap: Tap,
    recording: Mutex<Option<u32>>,
    stop: AtomicBool,
    notify: Notify,
}

impl Shared {
    fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        (self.notify)();
    }
}

pub struct Lobby {
    shared: Arc<Shared>,
    tx: UnboundedSender<Cmd>,
    thread: Option<JoinHandle<()>>,
    pub server: String,
}

impl Lobby {
    pub fn start(server: String, device: String, kind: Kind, notify: Notify) -> Lobby {
        let shared = Arc::new(Shared {
            handler: Mutex::default(),
            allowed: Mutex::default(),
            state: Mutex::default(),
            joined: Mutex::default(),
            muted: Mutex::default(),
            voice: Mutex::default(),
            tap: Tap::default(),
            recording: Mutex::default(),
            stop: AtomicBool::new(false),
            notify,
        });
        let (tx, rx) = unbounded_channel();
        let (s, address) = (shared.clone(), server.clone());
        let thread = std::thread::spawn(move || {
            match tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(2).build() {
                Ok(rt) => rt.block_on(network(&s, &address, &device, kind, rx)),
                Err(e) => s.update(|s| s.phase = Phase::Offline(e.to_string())),
            }
        });
        Lobby { shared, tx, thread: Some(thread), server }
    }

    pub fn state(&self) -> State {
        self.shared.state.lock().unwrap().clone()
    }

    pub fn ask(&self, a: Ask) {
        let _ = self.tx.send(Cmd::Ask(a));
    }

    /// Per chiedere da un altro thread.
    pub fn asker(&self) -> impl Fn(Ask) + Send + 'static {
        let tx = self.tx.clone();
        move |a| drop(tx.send(Cmd::Ask(a)))
    }

    pub fn join(&self, share: u32, listen: bool) {
        self.shared.joined.lock().unwrap().insert(share);
        self.listen(share, listen);
        self.ask(Ask::Join { share });
    }

    pub fn leave(&self, share: u32) {
        self.shared.joined.lock().unwrap().remove(&share);
        self.shared.tap.close(share);
        if self.state().mic == Some(share) {
            self.mic(None);
        }
        if let Some(v) = &*self.shared.voice.lock().unwrap() {
            v.forget(share);
        }
        self.ask(Ask::Leave { share });
    }

    pub fn listen(&self, share: u32, on: bool) {
        let mut m = self.shared.muted.lock().unwrap();
        if on {
            m.remove(&share);
        } else {
            m.insert(share);
        }
    }

    /// Le voci di una trasmissione, anche quelle che non si stanno ascoltando, più la mia.
    pub fn tap(&self, share: u32, to: std::sync::mpsc::Sender<Packet>) {
        self.shared.tap.open(share, to);
    }

    /// Dice a tutti che si sta registrando, o che si è smesso.
    pub fn recording(&self, share: Option<u32>) {
        let old = std::mem::replace(&mut *self.shared.recording.lock().unwrap(), share);
        if let Some(share) = old.filter(|o| Some(*o) != share) {
            self.shared.tap.close(share);
            self.ask(Ask::Recording { share, on: false });
        }
        if let Some(share) = share {
            self.ask(Ask::Recording { share, on: true });
        }
    }

    /// Per dare un nome a chi parla, da un altro thread.
    pub fn names(&self) -> Names {
        let shared = Arc::downgrade(&self.shared);
        Box::new(move |p| shared.upgrade().map_or("Qualcuno".into(), |s| s.state.lock().unwrap().name(p).to_string()))
    }

    pub fn listening(&self, share: u32) -> bool {
        !self.shared.muted.lock().unwrap().contains(&share)
    }

    /// Apre il microfono verso una trasmissione, o lo chiude. Va chiamata solo su un gesto
    /// di chi usa il computer: nessun messaggio dalla rete arriva fin qui.
    pub fn mic(&self, share: Option<u32>) {
        let old = std::mem::replace(&mut self.shared.state.lock().unwrap().mic, share);
        if old == share {
            return;
        }
        if let Some(o) = old {
            self.voice(|v| v.mic(false));
            self.ask(Ask::Mic { share: o, on: false });
        }
        if let Some(s) = share {
            self.ask(Ask::Mic { share: s, on: true });
            self.voice(|v| v.mic(true));
        }
        (self.shared.notify)();
    }

    /// Lascia usare mouse e tastiera a una persona, o riprende il controllo.
    pub fn let_control(&self, share: u32, person: Option<u32>) {
        *self.shared.allowed.lock().unwrap() = person.map(|p| (share, p));
        self.ask(Ask::LetControl { share, person });
    }

    /// Vero finché qualcuno può comandare questa trasmissione. Si controlla prima di ogni gesto.
    pub fn control_open(&self, share: u32) -> impl Fn() -> bool + Send + Clone + 'static {
        let shared = Arc::downgrade(&self.shared);
        move || {
            shared.upgrade().is_some_and(|s| {
                let given = s.allowed.lock().unwrap().is_some_and(|a| a.0 == share);
                given && s.state.lock().unwrap().phase == Phase::Online
            })
        }
    }

    /// Chi riceve disegni e comandi per la mia trasmissione.
    pub fn handle(&self, share: Option<(u32, Handler)>) {
        *self.shared.allowed.lock().unwrap() = None;
        *self.shared.handler.lock().unwrap() = share;
    }

    pub fn voice_status(&self) -> voice::Status {
        self.shared.voice.lock().unwrap().as_ref().map(Voice::status).unwrap_or_default()
    }

    fn voice(&self, f: impl FnOnce(&Voice)) {
        with_voice(&self.shared, &self.tx, f)
    }

    /// Toglie una richiesta dopo la risposta.
    pub fn answered(&self, r: &Request) {
        self.shared.update(|s| s.requests.retain(|x| x != r));
    }

    /// Permessi e rifiuti si leggono una volta sola.
    pub fn take<T: Default>(&self, f: impl FnOnce(&mut State) -> &mut T) -> T {
        std::mem::take(f(&mut self.shared.state.lock().unwrap()))
    }
}

impl Drop for Lobby {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // Sveglia il thread, che altrimenti dorme.
        let _ = self.tx.send(Cmd::Voice(Vec::new()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Il motore audio nasce alla prima voce: chi non ascolta non paga nulla.
fn with_voice(shared: &Arc<Shared>, tx: &UnboundedSender<Cmd>, f: impl FnOnce(&Voice)) {
    let mut v = shared.voice.lock().unwrap();
    let v = v.get_or_insert_with(|| {
        let (tx, weak) = (tx.clone(), Arc::downgrade(shared));
        let mut seq = 0u16;
        Voice::start(move |opus| {
            let share = weak.upgrade().and_then(|s| s.state.lock().unwrap().mic);
            if let (Some(share), Some(s)) = (share, weak.upgrade()) {
                s.tap.push(share, Source::Me, seq.into(), &opus);
                let _ = tx.send(Cmd::Voice(pack_voice(video::team::Voice { seq, share, by: 0 }, &opus)));
                seq = seq.wrapping_add(1);
            }
        })
    });
    f(v);
}

async fn network(shared: &Arc<Shared>, server: &str, device: &str, kind: Kind, mut rx: UnboundedReceiver<Cmd>) {
    let mut tokens: Option<Tokens> = None;
    let mut wait = 1.0;
    // Per i pacchetti in arrivo, che possono far nascere il motore audio.
    let (back, mut own) = unbounded_channel();
    while !shared.stop.load(Relaxed) {
        let since = Instant::now();
        let end = connected(shared, server, device, kind, &mut tokens, &mut rx, &back, &mut own).await;
        if shared.stop.load(Relaxed) {
            return;
        }
        shared.update(|s| {
            let ended = matches!(end, Phase::Login | Phase::Denied(_));
            if ended && s.mic.is_some() {
                if let Some(v) = &*shared.voice.lock().unwrap() {
                    v.mic(false);
                }
            }
            let mic = s.mic.filter(|_| !ended);
            *s = State { phase: end.clone(), mic, me: s.me.clone(), team: s.team.clone(), ..State::default() };
        });
        if matches!(end, Phase::Login | Phase::Denied(_)) {
            return;
        }
        // Un collegamento durato un po' azzera l'attesa; il caso evita che rientrino tutti insieme.
        wait = if since.elapsed() > Duration::from_secs(60) { 1.0 } else { f64::min(wait * 2.0, 60.0) };
        let until = tokio::time::Instant::now() + Duration::from_secs_f64(wait * rand::random_range(0.5..1.0));
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                c = rx.recv() => if c.is_none() || shared.stop.load(Relaxed) { return },
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connected(
    shared: &Arc<Shared>,
    server: &str,
    device: &str,
    kind: Kind,
    tokens: &mut Option<Tokens>,
    rx: &mut UnboundedReceiver<Cmd>,
    back: &UnboundedSender<Cmd>,
    own: &mut UnboundedReceiver<Cmd>,
) -> Phase {
    let offline = Phase::Offline;
    if !tokens.as_ref().is_some_and(Tokens::fresh) {
        *tokens = match login::refresh(server).await {
            Ok(t) => Some(t),
            Err(Failure::Login) => return Phase::Login,
            Err(Failure::Retry(e)) => return offline(e),
        };
    }
    let t = tokens.clone().unwrap();
    let url = match login::base(server) {
        Ok(b) => format!("ws{}/team", b.trim_start_matches("http")),
        Err(e) => return offline(e),
    };
    let mut ws = match relay::client::dial(&url, 1 << 20).await {
        Ok(ws) => ws,
        Err(e) => return offline(e),
    };
    let hello =
        Ask::Hello { version: TEAM_VERSION, id_token: t.id, access_token: t.access, device: device.into(), kind };
    let mut joined: Vec<Message> = vec![Message::text(json(&hello))];
    let (all, mic) = (shared.joined.lock().unwrap().clone(), shared.state.lock().unwrap().mic);
    joined.extend(all.iter().map(|s| Message::text(json(&Ask::Join { share: *s }))));
    joined.extend(mic.map(|share| Message::text(json(&Ask::Mic { share, on: true }))));
    let recording = *shared.recording.lock().unwrap();
    joined.extend(recording.map(|share| Message::text(json(&Ask::Recording { share, on: true }))));
    // Quello che ho deciso a linea caduta vale più di quello che ricorda il server.
    let mine = shared.handler.lock().unwrap().as_ref().map(|h| h.0);
    let person = shared.allowed.lock().unwrap().map(|a| a.1);
    joined.extend(mine.map(|share| Message::text(json(&Ask::LetControl { share, person }))));
    for m in joined {
        if ws.send(m).await.is_err() {
            return offline("connessione persa".into());
        }
    }
    let mut heard = Instant::now();
    loop {
        let cmd = tokio::select! {
            m = ws.next() => {
                heard = Instant::now();
                match m {
                    Some(Ok(Message::Text(t))) => {
                        let Ok(m) = parse::<Tell>(&t) else { continue };
                        if let Tell::Error { message, again } = m {
                            *tokens = None;
                            return if again { offline(message) } else { Phase::Denied(message) };
                        }
                        tell(shared, m);
                    }
                    Some(Ok(Message::Binary(b))) => if let Ok((v, opus)) = unpack_voice(&b) {
                        shared.tap.push(v.share, Source::Person(v.by), v.seq.into(), opus);
                        let listen = shared.joined.lock().unwrap().contains(&v.share)
                            && !shared.muted.lock().unwrap().contains(&v.share);
                        if listen {
                            with_voice(shared, back, |s| s.play(v.share, v.by, v.seq, opus));
                        }
                        let new = {
                            let mut s = shared.state.lock().unwrap();
                            let old = s.talking.insert((v.share, v.by), Instant::now());
                            old.is_none_or(|t| t.elapsed() > Duration::from_millis(400))
                        };
                        if new {
                            (shared.notify)();
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return offline("connessione persa".into()),
                    Some(Ok(_)) => {}
                }
                continue;
            }
            _ = tokio::time::sleep_until((heard + SILENCE).into()) => return offline("il server non risponde".into()),
            c = rx.recv() => c,
            c = own.recv() => c,
        };
        if shared.stop.load(Relaxed) {
            let _ = timeout(Duration::from_millis(300), ws.close(None)).await;
            return Phase::Connecting;
        }
        let m = match cmd {
            Some(Cmd::Ask(a)) => Message::text(json(&a)),
            Some(Cmd::Voice(v)) => Message::binary(v),
            None => return Phase::Connecting,
        };
        if !matches!(timeout(Duration::from_secs(5), ws.send(m)).await, Ok(Ok(()))) {
            return offline("connessione persa".into());
        }
    }
}

fn tell(shared: &Shared, m: Tell) {
    let (share, event) = match m {
        Tell::Drawn { share, shape, .. } => (share, Remote::Shape(shape)),
        Tell::Did { share, by, input } if *shared.allowed.lock().unwrap() == Some((share, by)) => {
            (share, Remote::Input(input))
        }
        m => return news(shared, m),
    };
    if let Some((_, f)) = shared.handler.lock().unwrap().as_mut().filter(|h| h.0 == share) {
        f(event);
    }
}

fn news(shared: &Shared, m: Tell) {
    shared.update(|s| match m {
        Tell::Welcome { me, team } => (s.phase, s.me, s.team) = (Phase::Online, Some(me), team),
        Tell::People { people } => s.people = people,
        Tell::Shares { shares } => {
            // Quello che riguarda schermi finiti non serve più.
            let live = |id: u32| shares.iter().any(|x| x.id == id);
            s.requests.retain(|r| live(r.share));
            s.pointers.retain(|k, _| live(k.0));
            s.talking.retain(|k, _| live(k.0));
            s.links.retain(|k, _| live(*k));
            shared.joined.lock().unwrap().retain(|j| live(*j));
            // Chi aveva il controllo e se n'è andato deve richiederlo.
            let had = |list: &[Share], a: (u32, u32)| list.iter().any(|x| x.id == a.0 && x.control == Some(a.1));
            let mut allowed = shared.allowed.lock().unwrap();
            *allowed = allowed.filter(|a| !had(&s.shares, *a) || had(&shares, *a));
            drop(allowed);
            if s.mic.is_some_and(|m| !live(m)) {
                s.mic = None;
                if let Some(v) = &*shared.voice.lock().unwrap() {
                    v.mic(false);
                }
            }
            (s.shares, s.listed) = (shares, true);
        }
        Tell::Granted { share, room, pin, key } => s.granted = Some(Granted { share, room, pin, key }),
        Tell::Link { share, pin: Some(pin) } => {
            s.links.insert(share, pin);
        }
        Tell::Link { share, pin: None } => {
            s.links.remove(&share);
        }
        Tell::Refused { message } => s.refused = Some(message),
        Tell::Window { open } => s.window = open,
        Tell::VoiceAsked { share, by } => request(s, Request { share, by, wants: Wants::Voice }),
        Tell::ControlAsked { share, by } => request(s, Request { share, by, wants: Wants::Control }),
        Tell::Pointed { share, by, at } => {
            s.pointers.insert((share, by), (at, Instant::now()));
        }
        Tell::Drawn { .. } | Tell::Did { .. } | Tell::Error { .. } => {}
    });
}

fn request(s: &mut State, r: Request) {
    if !s.requests.contains(&r) && s.requests.len() < 20 {
        s.requests.push(r);
    }
}
