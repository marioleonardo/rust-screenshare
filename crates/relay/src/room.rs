use axum::body::Bytes;
use axum::extract::ws::Utf8Bytes;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Notify};
use video::proto::{Msg, State};

/// Messaggi tenuti in memoria per stanza, condivisi tra tutti gli spettatori.
const BACKLOG: usize = 128;
/// Una sola immagine completa al secondo, anche se la chiedono in mille.
const KEY_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub enum Out {
    Video { key: bool, data: Bytes },
    Sound(Bytes),
    Text(Utf8Bytes),
    End,
}

pub struct Room {
    pub pin: String,
    /// Segreto di chi trasmette, per riprendere la stanza dopo una caduta.
    secret: String,
    pub tx: broadcast::Sender<Out>,
    pub viewers: AtomicUsize,
    /// Quanti di loro sono browser, e se lo è chi trasmette.
    pub web_viewers: AtomicUsize,
    pub web: AtomicBool,
    /// Cambia a ogni nuovo caster: distingue chi è rientrato da chi se n'è andato.
    pub owner: AtomicU64,
    pub live: AtomicBool,
    pub changed: Notify,
    pub key_wanted: Notify,
    /// Segreto dell'incontro in corso tra chi trasmette e l'unico che guarda.
    pub meet: Mutex<String>,
    pub to_publisher: broadcast::Sender<Utf8Bytes>,
    last_key: Mutex<Option<Instant>>,
    sticky: Mutex<Sticky>,
}

#[derive(Default)]
struct Sticky {
    status: Option<Utf8Bytes>,
    shapes: Option<Utf8Bytes>,
}

impl Room {
    fn new(pin: String, secret: String) -> Self {
        Self {
            pin,
            secret,
            tx: broadcast::channel(BACKLOG).0,
            viewers: AtomicUsize::new(0),
            web_viewers: AtomicUsize::new(0),
            web: AtomicBool::new(false),
            owner: AtomicU64::new(1),
            live: AtomicBool::new(true),
            changed: Notify::new(),
            key_wanted: Notify::new(),
            meet: Mutex::default(),
            to_publisher: broadcast::channel(16).0,
            last_key: Mutex::new(None),
            sticky: Mutex::default(),
        }
    }

    /// Ricorda stato e annotazioni per chi entra dopo.
    pub fn text(&self, msg: &Msg) {
        let json = Utf8Bytes::from(msg.json());
        let mut s = self.sticky.lock().unwrap();
        match msg {
            Msg::Status { .. } => s.status = Some(json.clone()),
            Msg::Shapes { .. } => s.shapes = Some(json.clone()),
            _ => {}
        }
        let _ = self.tx.send(Out::Text(json));
    }

    /// Uno dei due è un browser.
    pub fn mixed(&self) -> bool {
        self.web.load(Relaxed) || self.web_viewers.load(Relaxed) > 0
    }

    /// Un nuovo incontro, da annunciare a chi trasmette. Chi guarda lo riceve da qui.
    pub fn introduce(&self, stun: &[String], must: bool) -> Utf8Bytes {
        let token = format!("{:032x}", rand::random::<u128>());
        self.meet.lock().unwrap().clone_from(&token);
        let m = Utf8Bytes::from(Msg::Meet { token, stun: stun.to_vec(), must, web: self.mixed() }.json());
        let _ = self.tx.send(Out::Text(m.clone()));
        m
    }

    /// Vero se è un indirizzo per l'incontro in corso, e non è spropositato.
    pub fn fits(&self, m: &Msg, len: usize) -> bool {
        matches!(m, Msg::Peer { token, .. } if len < 4096 && same(token, &self.meet.lock().unwrap()))
    }

    /// Si iscrive e legge lo stato insieme, così nessun messaggio va perso nel mezzo.
    pub fn join(&self) -> (broadcast::Receiver<Out>, Vec<Utf8Bytes>) {
        let s = self.sticky.lock().unwrap();
        (self.tx.subscribe(), s.status.iter().chain(&s.shapes).cloned().collect())
    }

    pub async fn wait_key_request(&self) {
        self.key_wanted.notified().await;
        let wait = {
            let last = self.last_key.lock().unwrap();
            last.map_or(Duration::ZERO, |t| KEY_EVERY.saturating_sub(t.elapsed()))
        };
        tokio::time::sleep(wait).await;
        *self.last_key.lock().unwrap() = Some(Instant::now());
    }
}

/// Confronto a tempo costante.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

#[derive(Default)]
pub struct Rooms(Mutex<HashMap<String, Arc<Room>>>);

impl Rooms {
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    pub fn get(&self, name: &str) -> Option<Arc<Room>> {
        self.0.lock().unwrap().get(name).cloned()
    }

    /// Apre la stanza, o la riprende se il caster era caduto e il PIN è lo stesso.
    pub fn publish(&self, name: &str, pin: &str, secret: &str, max: usize) -> Result<(Arc<Room>, u64), &'static str> {
        let mut rooms = self.0.lock().unwrap();
        if let Some(r) = rooms.get(name) {
            if r.live.load(Relaxed) || !same(&r.secret, secret) || !same(&r.pin, pin) {
                return Err("stanza già in uso");
            }
            r.live.store(true, Relaxed);
            r.key_wanted.notify_one();
            return Ok((r.clone(), r.owner.fetch_add(1, Relaxed) + 1));
        }
        if rooms.len() >= max {
            return Err("server pieno");
        }
        let r = Arc::new(Room::new(pin.to_string(), secret.to_string()));
        rooms.insert(name.to_string(), r.clone());
        Ok((r, 1))
    }

    /// Chiude la stanza, se nel frattempo non è stata ripresa.
    pub fn close(&self, name: &str, room: &Arc<Room>, owner: u64) {
        let mut rooms = self.0.lock().unwrap();
        if room.owner.load(Relaxed) != owner {
            return;
        }
        if rooms.get(name).is_some_and(|r| Arc::ptr_eq(r, room)) {
            rooms.remove(name);
        }
        drop(rooms);
        room.text(&Msg::Status { state: State::Ended });
        let _ = room.tx.send(Out::End);
    }
}
