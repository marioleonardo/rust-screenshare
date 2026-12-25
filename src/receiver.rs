//! Ricezione: un thread di rete e uno che decodifica (e registra, se richiesto).

use crate::direct::{self, Attempt, Side};
use crate::recorder::Recorder;
use crate::sound::Player;
use crate::{Meter, Notify, Rates};
use futures_util::{SinkExt, StreamExt};
use relay::client::SILENCE;
use relay::tokio_tungstenite::tungstenite::{Bytes, Message};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver as Rx, Sender, UnboundedSender, WeakSender};
use tokio::time::timeout;
use video::proto::{unpack, unpack_sound, Msg, Role, Shape, State};
use video::{decoder, Codec, Decoder, Frame};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Connecting,
    Watching,
    Retrying,
    Ended,
    Failed(String),
}

#[derive(Clone)]
pub struct Status {
    pub phase: Phase,
    pub state: State,
    pub codec: Option<Codec>,
    pub rates: Rates,
    /// Dalla cattura all'immagine pronta. Vale solo se i due orologi sono d'accordo.
    pub delay_ms: f32,
    pub shapes: Vec<Shape>,
    pub frame: Arc<Frame>,
    pub version: u64,
    /// Arriva anche l'audio del computer di chi trasmette.
    pub sound: bool,
    pub recording: Option<PathBuf>,
    /// Strada usata se il video non passa dal server, e quanto è lunga.
    pub direct: Option<(&'static str, Duration)>,
    pub notice: Option<String>,
}

struct Shared {
    status: Mutex<Status>,
    stop: AtomicBool,
    record: AtomicBool,
    listen: AtomicBool,
    notify: Notify,
}

impl Shared {
    /// Vero se era audio, ed è già sistemato.
    fn sound(&self, player: &mut Option<Player>, b: &[u8]) -> bool {
        let Some((seq, opus)) = unpack_sound(b) else { return false };
        if !self.status.lock().unwrap().sound {
            self.update(|s| s.sound = true);
        }
        if self.listen.load(Relaxed) {
            player.get_or_insert_with(Player::start).push(seq, opus);
        } else {
            *player = None;
        }
        true
    }

    fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
        (self.notify)();
    }
}

enum In {
    Video(Bytes),
    Blank,
    /// Registrazione avviata o fermata: a schermo fermo non arriva altro.
    Record,
    /// Nuovo collegamento: il decoder riparte da un'immagine completa.
    Reset,
}

pub struct Receiver {
    shared: Arc<Shared>,
    frames: WeakSender<In>,
    threads: Vec<JoinHandle<()>>,
}

impl Receiver {
    pub fn start(address: String, room: String, pin: String, notify: Notify) -> Receiver {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status {
                phase: Phase::Connecting,
                state: State::Live,
                codec: None,
                rates: Rates::default(),
                delay_ms: 0.0,
                shapes: Vec::new(),
                frame: Arc::default(),
                version: 0,
                sound: false,
                recording: None,
                direct: None,
                notice: None,
            }),
            stop: AtomicBool::new(false),
            record: AtomicBool::new(false),
            listen: AtomicBool::new(true),
            notify,
        });
        // Coda corta: se la decodifica resta indietro, il relay salta alla prossima immagine completa.
        let (tx, rx) = channel(4);
        let frames = tx.downgrade();
        let (ask, asked) = unbounded_channel();
        let (s1, s2) = (shared.clone(), shared.clone());
        let threads = vec![
            std::thread::spawn(move || decode(&s1, rx, ask)),
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let end = match rt {
                    Ok(rt) => rt.block_on(network(&s2, &address, &room, &pin, tx, asked)),
                    Err(e) => Phase::Failed(e.to_string()),
                };
                s2.update(|s| s.phase = end);
            }),
        ];
        Receiver { shared, frames, threads }
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    pub fn listening(&self) -> bool {
        self.shared.listen.load(Relaxed)
    }

    pub fn listen(&self, on: bool) {
        self.shared.listen.store(on, Relaxed);
    }

    pub fn record(&self, on: bool) {
        self.shared.record.store(on, Relaxed);
        // Se la coda è piena i messaggi stanno già arrivando.
        if let Some(f) = self.frames.upgrade() {
            let _ = f.try_send(In::Record);
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

async fn stopped(shared: &Shared) {
    while !shared.stop.load(Relaxed) {
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

/// Il video può arrivare dal server o direttamente: si cambia solo su un'immagine completa più nuova.
#[derive(Default)]
struct Paths {
    direct: bool,
    last: u32,
}

impl Paths {
    fn take(&mut self, direct: bool, b: &[u8]) -> bool {
        let Ok((h, _)) = unpack(b) else { return true };
        if direct != self.direct {
            if !h.key || h.seq.wrapping_sub(self.last) > u32::MAX / 2 {
                return false;
            }
            self.direct = direct;
        }
        self.last = h.seq;
        true
    }
}

/// Una lettura che non c'è non arriva mai.
async fn maybe<T>(rx: &mut Option<Rx<T>>) -> Option<T> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

enum Step {
    Say(Msg),
    Joined(Option<direct::Link>),
}

async fn step(a: &mut Option<Attempt>) -> Step {
    match a {
        Some(a) => tokio::select! {
            Some(m) = a.say.recv() => Step::Say(m),
            l = a.done.recv() => Step::Joined(l.flatten()),
        },
        None => std::future::pending().await,
    }
}

async fn network(
    shared: &Shared,
    address: &str,
    room: &str,
    pin: &str,
    frames: Sender<In>,
    mut asked: tokio::sync::mpsc::UnboundedReceiver<()>,
) -> Phase {
    let mut ever = false;
    let mut attempts = 0;
    let mut player = None;
    loop {
        let ws = tokio::select! {
            r = relay::client::connect(address, Role::Viewer, room, pin, "") => r,
            _ = stopped(shared) => return Phase::Ended,
        };
        let mut ws = match ws {
            Ok(ws) => ws,
            Err(e) if !ever => return Phase::Failed(e),
            Err(e) => {
                attempts += 1;
                if attempts > 15 {
                    return Phase::Failed(e);
                }
                shared.update(|s| s.phase = Phase::Retrying);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => continue,
                    _ = stopped(shared) => return Phase::Ended,
                }
            }
        };
        (ever, attempts) = (true, 0);
        shared.update(|s| s.phase = Phase::Watching);
        let _ = frames.send(In::Reset).await;
        let mut heard = Instant::now();
        let mut paths = Paths::default();
        let mut attempt: Option<Attempt> = None;
        let mut link: Option<direct::Link> = None;
        let mut near: Option<Rx<Vec<u8>>> = None;
        let mut gauge = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until((heard + SILENCE).into()) => break,
                m = ws.next() => { heard = Instant::now(); match m {
                    Some(Ok(Message::Binary(b))) => {
                        if shared.sound(&mut player, &b) || !paths.take(false, &b) { continue }
                        tokio::select! {
                            _ = frames.send(In::Video(b)) => {}
                            _ = stopped(shared) => return Phase::Ended,
                        }
                    }
                    Some(Ok(Message::Text(t))) => match Msg::parse(&t) {
                        Ok(Msg::Status { state: State::Ended }) => return Phase::Ended,
                        Ok(Msg::Status { state }) => {
                            shared.update(|s| s.state = state);
                            if state == State::Blank {
                                let _ = frames.send(In::Blank).await;
                            }
                        }
                        Ok(Msg::Meet { token, stun }) if direct::ON.load(Relaxed) => {
                            attempt = Some(Attempt::start(Side::Watch, token, address, &stun));
                        }
                        Ok(Msg::Peer { token, addrs, cert, nat }) => {
                            if let Some(a) = &attempt { a.peer(&token, &addrs, cert, nat) }
                        }
                        Ok(Msg::Shapes { shapes }) => shared.update(|s| s.shapes = shapes),
                        _ => {}
                    },
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }},
                s = step(&mut attempt) => match s {
                    Step::Say(m) => { let _ = timeout(SILENCE, ws.send(Message::text(m.json()))).await; }
                    Step::Joined(l) => {
                        attempt = None;
                        if let Some(l) = l {
                            let (tx, rx) = channel(2);
                            tokio::spawn(direct::read(l.conn.clone(), tx));
                            shared.update(|s| s.direct = Some((l.kind(), l.rtt())));
                            (link, near) = (Some(l), Some(rx));
                        }
                    }
                },
                b = maybe(&mut near) => match b {
                    Some(b) => {
                        if shared.sound(&mut player, &b) || !paths.take(true, &b) { continue }
                        tokio::select! {
                            _ = frames.send(In::Video(b.into())) => {}
                            _ = stopped(shared) => return Phase::Ended,
                        }
                    }
                    None => {
                        (link, near) = (None, None);
                        shared.update(|s| s.direct = None);
                        let _ = timeout(SILENCE, ws.send(Message::text(Msg::NeedKey.json()))).await;
                    }
                },
                _ = gauge.tick(), if link.is_some() => {
                    let d = link.as_ref().map(|l| (l.kind(), l.rtt()));
                    shared.status.lock().unwrap().direct = d;
                }
                Some(()) = asked.recv() => {
                    let _ = timeout(SILENCE, ws.send(Message::text(Msg::NeedKey.json()))).await;
                }
                _ = stopped(shared) => {
                    let _ = timeout(Duration::from_millis(500), ws.close(None)).await;
                    return Phase::Ended;
                }
            }
        }
        shared.update(|s| (s.phase, s.direct) = (Phase::Retrying, None));
    }
}

fn decode(shared: &Shared, mut frames: Rx<In>, ask: UnboundedSender<()>) {
    let mut dec: Option<(Codec, Box<dyn Decoder>)> = None;
    let mut out = Frame::default();
    let mut waiting = true;
    let mut meter = Meter::new();
    let mut recorder: Option<Recorder> = None;
    while let Some(m) = frames.blocking_recv() {
        let shown = match m {
            In::Record => false,
            In::Reset => {
                (dec, waiting) = (None, true);
                false
            }
            In::Blank => {
                out = Frame::new(out.width.max(2), out.height.max(2));
                (dec, waiting) = (None, true);
                true
            }
            In::Video(b) => match show(&b, &mut dec, &mut waiting, &mut out) {
                Ok(new) => {
                    meter.add(b.len());
                    if let Ok((h, _)) = unpack(&b) {
                        let ms = crate::now_ms() as f64 - h.time_ms as f64;
                        shared.status.lock().unwrap().delay_ms = ms as f32;
                    }
                    new
                }
                Err(_) => {
                    (dec, waiting) = (None, true);
                    let _ = ask.send(());
                    false
                }
            },
        };
        let codec = dec.as_ref().map(|d| d.0);
        if shown {
            let f = Arc::new(out.clone());
            shared.update(|s| {
                s.frame = f;
                s.version += 1;
                s.codec = codec.or(s.codec);
            });
        }
        if let Some(r) = meter.tick() {
            shared.update(|s| s.rates = r);
        }
        let wanted = shared.record.load(Relaxed);
        if !wanted && recorder.is_some() {
            finish(shared, recorder.take());
        }
        if wanted && out.width > 0 && (shown || recorder.is_none()) {
            let result = match &mut recorder {
                Some(r) => r.add(&out),
                None => Recorder::create(None).and_then(|mut r| {
                    r.add(&out)?;
                    let path = r.path();
                    shared.update(|s| (s.recording, s.notice) = (Some(path), None));
                    recorder = Some(r);
                    Ok(())
                }),
            };
            if let Err(e) = result {
                shared.record.store(false, Relaxed);
                recorder = None;
                shared.update(|s| (s.recording, s.notice) = (None, Some(format!("Registrazione interrotta: {e}"))));
            }
        }
    }
    finish(shared, recorder);
}

fn finish(shared: &Shared, recorder: Option<Recorder>) {
    let Some(r) = recorder else { return };
    let notice = match r.finish() {
        Ok(path) => format!("Registrazione salvata in {}", path.display()),
        Err(e) => format!("Registrazione non salvata: {e}"),
    };
    shared.update(|s| (s.recording, s.notice) = (None, Some(notice)));
}

fn show(
    b: &[u8],
    dec: &mut Option<(Codec, Box<dyn Decoder>)>,
    waiting: &mut bool,
    out: &mut Frame,
) -> Result<bool, String> {
    let (h, data) = unpack(b)?;
    if *waiting && !h.key {
        return Ok(false);
    }
    if dec.as_ref().is_none_or(|d| d.0 != h.codec) {
        *dec = Some((h.codec, decoder(h.codec)?));
    }
    let new = dec.as_mut().unwrap().1.decode(data, h.width, h.height, out)?;
    *waiting = false;
    Ok(new)
}
