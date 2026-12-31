//! Trasmissione: un thread cattura e comprime, uno tiene il collegamento col relay.
//! In rete locale il relay gira dentro l'app, su `PORT`.

use crate::camera::{self, Camera};
use crate::direct::{self, Attempt, Side};
use crate::recording::{Packet, Screen, Source as Voice, Tap};
use crate::sound;
use crate::source::{Source, Target};
use crate::{Meter, Notify, Rates};
use futures_util::{Sink, SinkExt, StreamExt};
use relay::client::SILENCE;
use relay::tokio_tungstenite::tungstenite::Message;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;
use video::proto::{pack, pack_sound, Msg, Role, Shape, State, VERSION};
use video::{encoder, Frame, Params};

pub const PORT: u16 = 7878;
pub const LAN_ROOM: &str = "schermo";
/// Frame in attesa di partire: oltre questi si salta, per non accumulare ritardo.
const MAX_QUEUED: usize = 2;
/// Lo stesso per i pacchetti d'audio: 200 ms.
const MAX_SOUNDS: usize = 10;
/// La webcam non serve più fluida di così, e ogni sua immagine fa lavorare il codec.
const CAMERA_STEP: Duration = Duration::from_millis(66);
/// Quanto può restare bloccato un invio prima di rifare il collegamento.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct Config {
    pub target: Target,
    pub params: Params,
    pub room: String,
    pub pin: String,
    /// Relay remoto; None = rete locale.
    pub server: Option<String>,
    pub key: String,
    pub port: u16,
    /// Anche quello che il computer sta suonando.
    pub sound: bool,
    /// Webcam sopra lo schermo: nome interno, vedi `camera::list`.
    pub camera: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Connecting,
    Live,
    Retrying(String),
    Failed(String),
}

#[derive(Clone, Default)]
pub struct Status {
    pub phase: Phase,
    pub viewers: usize,
    /// Strada usata se il video non passa dal server.
    pub direct: Option<&'static str>,
    pub rates: Rates,
    /// Tempo medio di compressione.
    pub encode_ms: f32,
    /// Metodo di cattura e millisecondi per immagine.
    pub capture: (&'static str, f32),
    pub skipped: u32,
    /// Chi sta comprimendo davvero (per esempio "nvenc").
    pub engine: String,
    /// Ultima immagine trasmessa; cambia `version` a ogni frame.
    pub preview: Arc<Frame>,
    pub version: u64,
    /// Qualcosa non va, ma si trasmette lo stesso.
    pub notice: Option<String>,
}

struct Controls {
    sound: bool,
    camera: Option<String>,
    state: State,
    /// x, y, larghezza, altezza da 0 a 1.
    crop: [f32; 4],
    shapes: Vec<Shape>,
}

struct Shared {
    status: Mutex<Status>,
    controls: Mutex<Controls>,
    stop: AtomicBool,
    want_key: AtomicBool,
    live: AtomicBool,
    queued: AtomicUsize,
    sounds: AtomicUsize,
    tap: Tap,
    notify: Notify,
}

impl Shared {
    fn update(&self, f: impl FnOnce(&mut Status)) {
        {
            let mut s = self.status.lock().unwrap();
            let failed = matches!(s.phase, Phase::Failed(_)).then(|| s.phase.clone());
            f(&mut s);
            // Il primo errore definitivo resta: l'altro thread può essere ancora al lavoro.
            if let Some(p) = failed {
                s.phase = p;
            }
        }
        (self.notify)();
    }

    fn fail(&self, e: String) {
        self.update(|s| s.phase = Phase::Failed(e));
        self.stop.store(true, Relaxed);
    }
}

enum Out {
    Video(Vec<u8>),
    Sound(Vec<u8>),
    Msg(Msg),
}

/// Comandi utilizzabili da qualunque thread, per esempio dalle scorciatoie globali.
#[derive(Clone)]
pub struct Remote(Arc<Shared>, UnboundedSender<Out>);

impl Remote {
    pub fn set_state(&self, state: State) {
        self.0.controls.lock().unwrap().state = state;
        (self.0.notify)();
    }

    pub fn state(&self) -> State {
        self.0.controls.lock().unwrap().state
    }

    pub fn crop(&self) -> [f32; 4] {
        self.0.controls.lock().unwrap().crop
    }

    /// Cambia i disegni e li manda a tutti.
    pub fn draw(&self, f: impl FnOnce(&mut Vec<Shape>)) {
        let mut c = self.0.controls.lock().unwrap();
        f(&mut c.shapes);
        let extra = c.shapes.len().saturating_sub(200);
        c.shapes.drain(..extra);
        let _ = self.1.send(Out::Msg(Msg::Shapes { shapes: c.shapes.clone() }));
        drop(c);
        (self.0.notify)();
    }

    pub fn stop(&self) {
        self.0.stop.store(true, Relaxed);
        (self.0.notify)();
    }
}

pub struct Caster {
    shared: Arc<Shared>,
    out: UnboundedSender<Out>,
    threads: Vec<JoinHandle<()>>,
}

/// Sotto, gli encoder delle schede video non partono.
const MIN_SIZE: (u32, u32) = (160, 64);

pub const FULL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

impl Caster {
    pub fn start(cfg: Config, notify: Notify) -> Caster {
        let shared = Arc::new(Shared {
            status: Mutex::default(),
            controls: Mutex::new(Controls {
                sound: cfg.sound,
                camera: cfg.camera.clone(),
                state: State::Live,
                crop: FULL,
                shapes: Vec::new(),
            }),
            stop: AtomicBool::new(false),
            want_key: AtomicBool::new(true),
            live: AtomicBool::new(false),
            queued: AtomicUsize::new(0),
            sounds: AtomicUsize::new(0),
            tap: Tap::default(),
            notify,
        });
        let (out, rx) = unbounded_channel();
        let (s1, s2, c1, c2, o) = (shared.clone(), shared.clone(), cfg.clone(), cfg, out.clone());
        let threads = vec![
            std::thread::spawn(move || {
                // Le librerie di cattura possono andare in panico: l'app deve restare in piedi.
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| produce(&s1, &c1, &o)));
                match run {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => s1.fail(e),
                    Err(_) => s1.fail("la cattura si è interrotta in modo imprevisto".into()),
                }
            }),
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build();
                match rt {
                    Ok(rt) => {
                        if let Err(e) = rt.block_on(network(&s2, &c2, rx)) {
                            s2.fail(e);
                        }
                        rt.shutdown_timeout(Duration::from_secs(1));
                    }
                    Err(e) => s2.fail(e.to_string()),
                }
            }),
        ];
        Caster { shared, out, threads }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn state(&self) -> State {
        self.shared.controls.lock().unwrap().state
    }

    pub fn remote(&self) -> Remote {
        Remote(self.shared.clone(), self.out.clone())
    }

    pub fn set_state(&self, state: State) {
        self.remote().set_state(state);
    }

    /// Vero se qualcuno ha chiesto lo stop.
    pub fn stopping(&self) -> bool {
        self.shared.stop.load(Relaxed)
    }

    pub fn crop(&self) -> [f32; 4] {
        self.shared.controls.lock().unwrap().crop
    }

    pub fn set_crop(&self, crop: [f32; 4]) {
        self.shared.controls.lock().unwrap().crop = crop;
    }

    /// Per chi registra. A schermo oscurato è nero anche qui.
    pub fn screen(&self) -> Screen {
        let shared = Arc::downgrade(&self.shared);
        Box::new(move || {
            let shared = shared.upgrade()?;
            if shared.controls.lock().unwrap().state == State::Blank {
                return Some((Arc::default(), u64::MAX));
            }
            let s = shared.status.lock().unwrap();
            Some((s.preview.clone(), s.version))
        })
    }

    pub fn tap(&self, to: std::sync::mpsc::Sender<Packet>) {
        self.shared.tap.open(0, to);
    }

    pub fn sound(&self) -> bool {
        self.shared.controls.lock().unwrap().sound
    }

    pub fn set_sound(&self, on: bool) {
        self.shared.controls.lock().unwrap().sound = on;
        self.shared.update(|s| s.notice = None);
    }

    pub fn camera(&self) -> Option<String> {
        self.shared.controls.lock().unwrap().camera.clone()
    }

    pub fn set_camera(&self, id: Option<String>) {
        self.shared.controls.lock().unwrap().camera = id;
        self.shared.update(|s| s.notice = None);
    }

    pub fn shapes(&self) -> Vec<Shape> {
        self.shared.controls.lock().unwrap().shapes.clone()
    }

    pub fn set_shapes(&self, shapes: Vec<Shape>) {
        self.remote().draw(|s| *s = shapes);
    }
}

impl Drop for Caster {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Audio e webcam: si accendono e si spengono mentre si trasmette.
#[derive(Default)]
struct Extras {
    sound: Option<sound::Capture>,
    seq: Arc<AtomicU32>,
    camera: Option<(String, Camera)>,
    seen: u64,
    shown: Option<Instant>,
}

impl Extras {
    /// Vero se la webcam è cambiata.
    fn tick(&mut self, shared: &Arc<Shared>, out: &UnboundedSender<Out>, live: bool) -> bool {
        let (sound, camera) = {
            let c = shared.controls.lock().unwrap();
            (c.sound, c.camera.clone())
        };
        // In pausa e a schermo oscurato non deve uscire nemmeno il suono.
        if (sound && live) != self.sound.is_some() {
            self.sound = None;
            if sound && live {
                let (s, o, seq) = (shared.clone(), out.clone(), self.seq.clone());
                let send = move |p: Vec<u8>| {
                    let n = seq.fetch_add(1, Relaxed);
                    s.tap.push(0, Voice::Computer, n, &p);
                    if s.live.load(Relaxed) && s.sounds.load(Relaxed) < MAX_SOUNDS {
                        s.sounds.fetch_add(1, Relaxed);
                        let _ = o.send(Out::Sound(pack_sound(n, &p)));
                    }
                };
                let s = shared.clone();
                let failed = move |e| {
                    s.controls.lock().unwrap().sound = false;
                    s.update(|s| s.notice = Some(e));
                };
                self.sound = Some(sound::Capture::start(send, failed));
            }
        }
        let mut new = false;
        if self.camera.as_ref().map(|c| &c.0) != camera.as_ref() {
            new = self.camera.is_some();
            self.camera = camera.map(|id| (id.clone(), Camera::open(&id)));
            (self.seen, self.shown) = (0, None);
        }
        let Some((_, c)) = &self.camera else { return new };
        if let Some(e) = c.error() {
            shared.controls.lock().unwrap().camera = None;
            shared.update(|s| s.notice = Some(e));
        }
        let n = c.last().1;
        if live && n != self.seen && self.shown.is_none_or(|t| t.elapsed() >= CAMERA_STEP) {
            (self.seen, self.shown, new) = (n, Some(Instant::now()), true);
        }
        new
    }

    fn draw(&self, f: &mut Frame) {
        if let Some(cam) = self.camera.as_ref().and_then(|c| c.1.last().0) {
            camera::overlay(f, &cam);
        }
    }
}

/// Senza permesso certi sistemi non danno errore: semplicemente non arriva nulla.
const NO_IMAGE: Duration = Duration::from_secs(5);

fn produce(shared: &Arc<Shared>, cfg: &Config, out: &UnboundedSender<Out>) -> Result<(), String> {
    let p = cfg.params.clone().sane();
    let mut enc = encoder(&p)?;
    let mut source = Source::open(cfg.target, p.fps)?;
    shared.update(|s| s.engine = enc.describe());
    let step = Duration::from_secs(1) / p.fps;
    let mut next = Instant::now();
    let mut raw = Frame::default();
    let mut current = Arc::new(Frame::default());
    let (mut seq, mut failures, mut skipped) = (0u32, 0, 0);
    let (mut meter, mut busy, mut grabbed) = (Meter::new(), (0.0f32, 0u32), (0.0f32, 0u32));
    let (mut state, mut crop) = (State::Live, FULL);
    // Immagine nuova non ancora partita: H.264 ne salta, e a schermo fermo resterebbe la vecchia.
    let mut pending = false;
    let mut extras = Extras::default();
    let mut silent = Some(Instant::now());
    while !shared.stop.load(Relaxed) {
        let wait = next.saturating_duration_since(Instant::now());
        std::thread::sleep(wait);
        // Se siamo in ritardo non si recupera: conta l'immagine di adesso.
        next = (next + step).max(Instant::now());

        let (new_state, new_crop) = {
            let c = shared.controls.lock().unwrap();
            (c.state, c.crop)
        };
        let mut fresh = false;
        if new_state != state {
            if state == State::Blank {
                if new_state == State::Paused {
                    // La pausa rimanda l'ultima immagine: dopo "oscura" deve essere nera.
                    current = Arc::new(Frame::new(current.width.max(2), current.height.max(2)));
                }
                fresh = true;
            }
            state = new_state;
            // Da questo thread, così nessuna immagine può partire dopo "oscurato".
            let _ = out.send(Out::Msg(Msg::Status { state }));
            shared.want_key.fetch_or(state != State::Blank, Relaxed);
        }
        if let Some(r) = meter.tick() {
            let ms = busy.0 / busy.1.max(1) as f32;
            let capture = (source.describe(), grabbed.0 / grabbed.1.max(1) as f32);
            (busy, grabbed) = ((0.0, 0), (0.0, 0));
            shared.update(|s| (s.rates, s.encode_ms, s.skipped, s.capture) = (r, ms, skipped, capture));
        }
        fresh &= state == State::Live;
        if state == State::Live {
            let t = Instant::now();
            if let Some(f) = source.grab(Duration::from_millis(1))? {
                grabbed = (grabbed.0 + t.elapsed().as_secs_f32() * 1000.0, grabbed.1 + 1);
                raw = f;
                fresh = true;
            }
            fresh |= new_crop != crop;
            crop = new_crop;
        }
        fresh |= extras.tick(shared, out, state == State::Live) && state == State::Live;
        if !raw.rgba.is_empty() {
            silent = None;
        } else if silent.is_some_and(|t| t.elapsed() > NO_IMAGE) {
            silent = None;
            let mac = " Controlla il permesso in Impostazioni > Privacy e sicurezza > Registrazione schermo.";
            let hint = if cfg!(target_os = "macos") { mac } else { "" };
            shared.update(|s| s.notice = Some(format!("Da questa sorgente non arriva nessuna immagine.{hint}")));
        }
        if raw.rgba.is_empty() || state == State::Blank {
            continue;
        }
        if fresh {
            let px = |v: f32, n: u32| (v.clamp(0.0, 1.0) * n as f32).round() as u32;
            let (w, h) = (raw.width, raw.height);
            let f = raw.crop(px(crop[0], w), px(crop[1], h), px(crop[2], w), px(crop[3], h)).fit_height(p.max_height);
            let mut f = f.at_least(MIN_SIZE.0, MIN_SIZE.1);
            extras.draw(&mut f);
            fresh = f != *current;
            if fresh {
                current = Arc::new(f);
                pending = true;
                shared.update(|s| {
                    s.preview = current.clone();
                    s.version += 1;
                });
            }
        }
        let want_key = shared.want_key.load(Relaxed);
        if !pending && !want_key && enc.can_skip_identical() {
            continue;
        }
        if !shared.live.load(Relaxed) {
            continue;
        }
        if shared.queued.load(Relaxed) >= MAX_QUEUED {
            skipped += 1;
            continue;
        }
        let t = Instant::now();
        let packets = match enc.encode(&current, want_key) {
            Ok(p) => p,
            Err(e) => {
                failures += 1;
                if failures > 3 {
                    return Err(e);
                }
                enc = encoder(&p)?;
                shared.want_key.store(true, Relaxed);
                continue;
            }
        };
        failures = 0;
        pending &= packets.is_empty();
        busy = (busy.0 + t.elapsed().as_secs_f32() * 1000.0, busy.1 + 1);
        for e in packets {
            if e.key {
                shared.want_key.store(false, Relaxed);
            }
            let data = pack(p.codec, seq, crate::now_ms(), &e);
            seq = seq.wrapping_add(1);
            meter.add(data.len());
            shared.queued.fetch_add(1, Relaxed);
            let _ = out.send(Out::Video(data));
        }
    }
    Ok(())
}

/// Aspetta che venga chiesto lo stop.
async fn stopped(shared: &Shared) {
    while !shared.stop.load(Relaxed) {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// Da che parte sta andando il video. Si cambia solo su un'immagine completa.
#[derive(PartialEq)]
enum Path {
    Server,
    ToDirect,
    Direct,
    ToServer,
}

struct Pair {
    path: Path,
    attempt: Option<Attempt>,
    link: Option<(direct::Link, quinn::SendStream)>,
    /// Tentativi andati male di fila.
    failed: u32,
    again: Option<Instant>,
}

impl Pair {
    fn new() -> Self {
        Pair { path: Path::Server, attempt: None, link: None, again: None, failed: 0 }
    }

    fn leave(&mut self, shared: &Shared) {
        (self.attempt, self.link, self.again) = (None, None, None);
        if self.path == Path::Direct {
            self.path = Path::ToServer;
            shared.want_key.store(true, Relaxed);
        } else if self.path == Path::ToDirect {
            self.path = Path::Server;
        }
        if shared.status.lock().unwrap().direct.is_some() {
            shared.update(|s| s.direct = None);
        }
    }

    fn lost(&mut self, shared: &Shared) {
        self.leave(shared);
        self.again = Some(Instant::now() + Duration::from_secs(5));
    }

    async fn joined(&mut self, shared: &Shared, link: Option<direct::Link>) {
        self.attempt = None;
        let stream = match &link {
            Some(l) => l.conn.open_uni().await.ok(),
            None => None,
        };
        let (Some(l), Some(s)) = (link, stream) else {
            // Un messaggio perso o la rete che cambia: si riprova, sempre più di rado.
            self.failed += 1;
            let wait = [4, 30, 300][self.failed.min(3) as usize - 1];
            self.again = Some(Instant::now() + Duration::from_secs(wait));
            return;
        };
        self.failed = 0;
        shared.update(|s| s.direct = Some(l.kind()));
        self.link = Some((l, s));
        self.path = Path::ToDirect;
        shared.want_key.store(true, Relaxed);
    }

    /// Manda per la strada diretta; restituisce il fotogramma se invece tocca al server.
    async fn send(&mut self, shared: &Shared, v: Vec<u8>, sound: bool) -> Option<Vec<u8>> {
        let key = v[2] == 1;
        match self.path {
            _ if sound => {}
            Path::ToDirect if key => self.path = Path::Direct,
            Path::ToServer if key => self.path = Path::Server,
            Path::ToServer => return None,
            _ => {}
        }
        if self.path != Path::Direct {
            return Some(v);
        }
        let (_, s) = self.link.as_mut()?;
        if !matches!(timeout(Duration::from_secs(2), direct::write(s, &v)).await, Ok(Ok(()))) {
            self.lost(shared);
        }
        None
    }

    /// Prossima cosa da fare per il collegamento diretto.
    async fn next(&mut self) -> Step {
        let again = self.again;
        let wait = async move {
            match again {
                Some(t) => tokio::time::sleep_until(t.into()).await,
                None => std::future::pending().await,
            }
        };
        if let Some((l, _)) = &self.link {
            l.conn.closed().await;
            return Step::Lost;
        }
        if let Some(a) = &mut self.attempt {
            return tokio::select! {
                Some(m) = a.say.recv() => Step::Say(m),
                l = a.done.recv() => Step::Joined(l.flatten()),
            };
        }
        wait.await;
        self.again = None;
        Step::Say(Msg::Again)
    }
}

enum Step {
    Say(Msg),
    Joined(Option<direct::Link>),
    Lost,
}

async fn network(shared: &Shared, cfg: &Config, mut out: UnboundedReceiver<Out>) -> Result<(), String> {
    let (address, key) = match &cfg.server {
        Some(s) => (s.clone(), cfg.key.clone()),
        None => {
            // Con una chiave casuale solo questa app può trasmettere sul relay incorporato.
            let key = format!("{:032x}", rand::random::<u128>());
            let at = SocketAddr::from((Ipv4Addr::UNSPECIFIED, cfg.port));
            let listener =
                TcpListener::bind(at).await.map_err(|e| format!("la porta {} non è disponibile: {e}", cfg.port))?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let relay = relay::Config { publish_key: Some(key.clone()), max_rooms: 1, ..Default::default() };
            tokio::spawn(relay::serve(listener, relay, std::future::pending()));
            (format!("127.0.0.1:{port}"), key)
        }
    };
    let hello = Msg::Hello {
        version: VERSION,
        role: Role::Publisher,
        room: cfg.room.clone(),
        pin: cfg.pin.clone(),
        key,
        owner: format!("{:032x}", rand::random::<u128>()),
    };
    let (mut state, mut shapes) = (State::Live, Vec::new());
    let mut ever = false;
    while !shared.stop.load(Relaxed) {
        let open = relay::client::open(&address, &hello);
        let ws = tokio::select! {
            r = open => r,
            _ = stopped(shared) => return Ok(()),
        };
        let ws = match ws {
            Ok(ws) => ws,
            Err(e) if !ever => return Err(e),
            Err(e) => {
                shared.update(|s| s.phase = Phase::Retrying(e));
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = stopped(shared) => return Ok(()),
                }
                continue;
            }
        };
        ever = true;
        // Quello che era in coda è vecchio; stato e annotazioni invece contano.
        while let Ok(o) = out.try_recv() {
            remember(shared, &o, &mut state, &mut shapes);
        }
        let (mut tx, mut rx) = ws.split();
        let mut heard = Instant::now();
        let mut pair = Pair::new();
        for m in [Msg::Status { state }, Msg::Shapes { shapes: shapes.clone() }] {
            let _ = timeout(PATIENCE, tx.send(Message::text(m.json()))).await;
        }
        shared.want_key.store(true, Relaxed);
        shared.live.store(true, Relaxed);
        shared.update(|s| s.phase = Phase::Live);
        loop {
            tokio::select! {
                o = out.recv() => {
                    let Some(o) = o else { return bye(tx).await };
                    remember(shared, &o, &mut state, &mut shapes);
                    let m = match o {
                        Out::Video(v) => match pair.send(shared, v, false).await {
                            Some(v) => Message::binary(v),
                            None => continue,
                        },
                        Out::Sound(v) => match pair.send(shared, v, true).await {
                            Some(v) => Message::binary(v),
                            None => continue,
                        },
                        Out::Msg(m) => Message::text(m.json()),
                    };
                    // Una rete bloccata non deve fermare anche lo stop.
                    tokio::select! {
                        r = timeout(PATIENCE, tx.send(m)) => if !matches!(r, Ok(Ok(()))) { break },
                        _ = stopped(shared) => return bye(tx).await,
                    }
                }
                _ = tokio::time::sleep_until((heard + SILENCE).into()) => break,
                m = rx.next() => { heard = Instant::now(); match m {
                    Some(Ok(Message::Text(t))) => match Msg::parse(&t) {
                        Ok(Msg::NeedKey) => shared.want_key.store(true, Relaxed),
                        Ok(Msg::Viewers { count }) => {
                            shared.update(|s| s.viewers = count);
                            if count != 1 { pair.leave(shared) }
                        }
                        Ok(Msg::Meet { token, stun, must }) if must || direct::ON.load(Relaxed) => {
                            pair.leave(shared);
                            pair.attempt = Some(Attempt::start(Side::Send, token, &address, &stun));
                        }
                        Ok(Msg::Peer { token, addrs, cert, nat }) => {
                            if let Some(a) = &pair.attempt { a.peer(&token, &addrs, cert, nat) }
                        }
                        _ => {}
                    },
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }},
                step = pair.next() => match step {
                    Step::Say(m) => if !matches!(timeout(PATIENCE, tx.send(Message::text(m.json()))).await, Ok(Ok(()))) { break },
                    Step::Joined(l) => pair.joined(shared, l).await,
                    Step::Lost => pair.lost(shared),
                },
                _ = stopped(shared) => return bye(tx).await,
            }
        }
        pair.leave(shared);
        shared.live.store(false, Relaxed);
        shared.update(|s| s.phase = Phase::Retrying("connessione persa".into()));
    }
    Ok(())
}

/// Senza questo saluto chi guarda aspetterebbe un ritorno che non arriva.
async fn bye(mut tx: impl Sink<Message> + Unpin) -> Result<(), String> {
    let say = async {
        let _ = tx.send(Message::text(Msg::Status { state: State::Ended }.json())).await;
        let _ = tx.close().await;
    };
    let _ = timeout(Duration::from_millis(500), say).await;
    // Il tempo di avvisare gli spettatori prima di spegnere il relay.
    tokio::time::sleep(Duration::from_millis(200)).await;
    Ok(())
}

fn remember(shared: &Shared, o: &Out, state: &mut State, shapes: &mut Vec<Shape>) {
    match o {
        Out::Video(_) => {
            shared.queued.fetch_sub(1, Relaxed);
        }
        Out::Sound(_) => {
            shared.sounds.fetch_sub(1, Relaxed);
        }
        Out::Msg(Msg::Status { state: s }) => *state = *s,
        Out::Msg(Msg::Shapes { shapes: s }) => *shapes = s.clone(),
        Out::Msg(_) => {}
    }
}
