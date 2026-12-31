//! In due in chiamata: voce, webcam e file senza passare dal server. Come `src/pair.rs` nell'app.

use crate::dom::*;
use crate::near::{Near, News};
use std::cell::RefCell;
use std::collections::HashMap;
use video::proto::Msg;
use video::team::rtc::Parcel;
use video::team::*;
use web_sys::Blob;

/// Dopo questo silenzio si usa anche il server.
const QUIET: f64 = 350.0;
const AGAIN: i32 = 30_000;

struct Pair {
    share: u32,
    with: u32,
    token: String,
    lead: bool,
    near: Near,
    /// L'ultima volta che l'ho sentito, da quanto lui non sentiva me, e l'ultima volta che gliel'ho detto.
    heard: f64,
    deaf: f64,
    told: f64,
    good: bool,
}

impl Pair {
    fn good(&self) -> bool {
        self.near.open() && (now() - self.heard).max(self.deaf) < QUIET
    }

    /// Da quanto non lo sento.
    fn hello(&mut self) {
        self.told = now();
        let [a, b] = ((now() - self.heard).min(65535.0) as u16).to_le_bytes();
        self.near.small(&[HELLO, a, b]);
    }
}

thread_local! {
    static PAIR: RefCell<Option<Pair>> = const { RefCell::new(None) };
    static SEEN: RefCell<HashMap<(u32, u32, bool), Seen>> = RefCell::default();
}

fn with<T>(token: &str, f: impl FnOnce(&mut Pair) -> T) -> Option<T> {
    PAIR.with_borrow_mut(|p| p.as_mut().filter(|p| p.token == token).map(f))
}

/// Il server dice che si è in due.
pub fn meet(share: u32, token: String, stun: &[String], lead: bool, other: u32, files: bool) {
    let old = PAIR.take();
    drop(old);
    let t = token.clone();
    let near = Near::start(lead, token.clone(), stun, files, move |n| news(share, other, &t, n));
    let Ok(near) = near else { return };
    let (heard, told) = (now(), 0.0);
    PAIR.set(Some(Pair { share, with: other, token, lead, near, heard, deaf: 0.0, told, good: false }));
}

fn news(share: u32, other: u32, token: &str, n: News) {
    match n {
        News::Say(m) => crate::team::ask(Ask::Peer { share, token: token.into(), news: m.json() }),
        News::Open => {
            with(token, |p| p.heard = now());
            tick(token.into());
        }
        News::Small(b) if b.first() == Some(&HELLO) && b.len() >= 3 => {
            with(token, |p| {
                (p.heard, p.deaf) = (now(), u16::from_le_bytes([b[1], b[2]]).into());
                // In secondo piano i miei orologi rallentano: si risponde a chi si fa sentire.
                if now() - p.told > 90.0 {
                    p.hello();
                }
            });
        }
        News::Small(b) => {
            with(token, |p| p.heard = now());
            // Chi è e di che chiamata lo dice il server, non lui.
            if let Ok((v, opus)) = unpack_voice(&b) {
                crate::team::media(&pack_voice(Voice { share, by: other, ..v }, opus));
            }
        }
        News::Picture(b) => {
            if let Ok((v, jpeg)) = unpack_camera(&b) {
                crate::team::media(&pack_camera(Voice { share, by: other, ..v }, jpeg));
            }
        }
        News::File(p, b) => crate::chat::arrived(p, b),
        News::Frame(_) => {}
        News::Closed => {
            let lead = with(token, |p| p.lead).unwrap_or(false);
            let token = token.to_string();
            later(0, crate::team::calls);
            // Lo chiede uno solo, o ci si incontrerebbe due volte.
            if lead {
                later(AGAIN, move || {
                    if with(&token, |_| ()).is_some() {
                        crate::team::ask(Ask::Again { share });
                    }
                });
            }
        }
    }
}

fn tick(token: String) {
    let r = with(&token, |p| {
        if p.near.open() {
            p.hello();
        }
        let good = p.good();
        (p.near.open(), std::mem::replace(&mut p.good, good) != good)
    });
    let Some((open, changed)) = r else { return };
    if changed {
        crate::team::calls();
    }
    if open {
        later(100, move || tick(token));
    }
}

pub fn hear(share: u32, token: &str, news: &str) {
    if let Ok(m) = Msg::parse(news) {
        with(token, |p| (p.share == share).then(|| p.near.hear(m)));
    }
}

/// Non si è più in due, o si è usciti.
pub fn apart(share: u32) {
    let old = PAIR.with_borrow_mut(|p| p.take_if(|p| p.share == share));
    drop(old);
}

/// Manda all'altro; falso se bisogna mandarlo anche al server.
pub fn send(share: u32, camera: bool, b: &[u8]) -> bool {
    PAIR.with_borrow(|p| {
        let Some(p) = p.as_ref().filter(|p| p.share == share && p.near.open()) else { return false };
        // Un'immagine saltata non va dal server: arriverebbe comunque tardi.
        let ok = if camera { p.near.picture(b) || p.good() } else { p.near.small(b) };
        ok && p.good()
    })
}

/// Con due strade aperte la stessa cosa può arrivare due volte.
pub fn first(v: &Voice, camera: bool) -> bool {
    SEEN.with_borrow_mut(|s| {
        let s = s.entry((v.share, v.by, camera)).or_default();
        if camera {
            s.newest(v.seq)
        } else {
            s.first(v.seq)
        }
    })
}

/// In questa chiamata si è collegati direttamente: quanto ci mette, in millisecondi.
pub fn near(share: u32) -> Option<f64> {
    PAIR.with_borrow(|p| p.as_ref().filter(|p| p.share == share && p.good()).map(|p| p.near.rtt()))
}

/// Il posto dell'altro, se si è collegati.
pub fn other() -> Option<(u32, u32)> {
    PAIR.with_borrow(|p| p.as_ref().filter(|p| p.good()).map(|p| (p.share, p.with)))
}

pub async fn file(p: Parcel, f: Blob) -> Result<(), String> {
    let send = PAIR.with_borrow(|x| x.as_ref().map(|x| x.near.file(p, f)));
    send.ok_or("non si è collegati")?.await
}
