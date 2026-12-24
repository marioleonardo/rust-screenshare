//! Ricezione: un thread di rete e uno che decodifica (e registra, se richiesto).

use crate::recorder::Recorder;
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
use video::proto::{unpack, Msg, Role, Shape, State};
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
    pub shapes: Vec<Shape>,
    pub frame: Arc<Frame>,
    pub version: u64,
    pub recording: Option<PathBuf>,
    pub notice: Option<String>,
}

struct Shared {
    status: Mutex<Status>,
    stop: AtomicBool,
    record: AtomicBool,
    notify: Notify,
}

impl Shared {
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
                shapes: Vec::new(),
                frame: Arc::default(),
                version: 0,
                recording: None,
                notice: None,
            }),
            stop: AtomicBool::new(false),
            record: AtomicBool::new(false),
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
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until((heard + SILENCE).into()) => break,
                m = ws.next() => { heard = Instant::now(); match m {
                    Some(Ok(Message::Binary(b))) => {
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
                        Ok(Msg::Shapes { shapes }) => shared.update(|s| s.shapes = shapes),
                        _ => {}
                    },
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }},
                Some(()) = asked.recv() => {
                    let _ = timeout(SILENCE, ws.send(Message::text(Msg::NeedKey.json()))).await;
                }
                _ = stopped(shared) => {
                    let _ = timeout(Duration::from_millis(500), ws.close(None)).await;
                    return Phase::Ended;
                }
            }
        }
        shared.update(|s| s.phase = Phase::Retrying);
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
