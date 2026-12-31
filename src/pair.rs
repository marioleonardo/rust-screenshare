//! In due in chiamata: voce, webcam e file senza passare dal server.
//! Se la strada diretta tace si manda tutto anche al server, così non si sente uno stacco.

use crate::direct::{Attempt, Link, Side};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedSender};
use tokio::task::AbortHandle;
use tokio::time::{interval, sleep, timeout};
use video::proto::Msg;
use video::team::MAX_CAMERA;

type Result<T> = std::result::Result<T, String>;

const PING: Duration = Duration::from_millis(100);
/// Dopo questo silenzio, in un senso o nell'altro, si torna a usare anche il server.
const QUIET: u64 = 350;
/// Prima di riprovare, se il diretto non riesce o cade.
const AGAIN: Duration = Duration::from_secs(30);
/// Il primo byte di quello che viaggia: gli altri valori sono i pacchetti di voce e webcam.
const HELLO: u8 = 0;
/// Un file mandato direttamente: il server non c'entra, ma il disco di chi riceve sì.
pub const MAX_FILE: u64 = 2 << 30;

/// Cosa arriva dall'altro.
pub enum Event {
    /// Voce o webcam, impacchettate come per il server.
    Media(Vec<u8>),
    /// Da far avere all'altro attraverso il server.
    Say(Msg),
    /// Collegati, o non più.
    Changed,
    Again,
}

pub struct Meet {
    pub share: u32,
    pub token: String,
    pub stun: Vec<String>,
    pub lead: bool,
    pub with: u32,
}

/// Chi trova posto a un file che arriva: dal codice del messaggio e dal nome. None se non lo si vuole.
pub type Place = Arc<dyn Fn(&str, &str) -> Option<PathBuf> + Send + Sync>;

#[derive(Serialize, Deserialize)]
struct Parcel {
    id: String,
    name: String,
    size: u64,
}

pub struct Line {
    link: Link,
    since: Instant,
    /// L'ultima volta che si è sentito l'altro, e da quanto l'altro non sentiva me (millisecondi).
    heard: AtomicU64,
    deaf: AtomicU64,
    pictures: Sender<Vec<u8>>,
}

impl Line {
    fn now(&self) -> u64 {
        self.since.elapsed().as_millis() as u64
    }

    fn silence(&self) -> u64 {
        self.now().saturating_sub(self.heard.load(Relaxed))
    }

    /// Ci si sente bene tutti e due: il server non serve.
    pub fn good(&self) -> bool {
        self.silence().max(self.deaf.load(Relaxed)) < QUIET
    }

    /// Falso se bisogna mandarla anche al server.
    pub fn voice(&self, b: &[u8]) -> bool {
        self.link.conn.send_datagram(b.to_vec().into()).is_ok() && self.good()
    }

    /// Se la rete è lenta si salta un'immagine.
    pub fn picture(&self, b: &[u8]) -> bool {
        let _ = self.pictures.try_send(b.to_vec());
        self.good()
    }

    /// Finisce quando l'altro ha il file sul disco.
    pub async fn file(&self, id: &str, name: &str, path: &Path) -> Result<()> {
        let run = async {
            let mut f = tokio::fs::File::open(path).await.map_err(text)?;
            let size = f.metadata().await.map_err(text)?.len();
            let (mut tx, mut rx) = self.link.conn.open_bi().await.map_err(text)?;
            // Prima la webcam, poi il file.
            let _ = tx.set_priority(-1);
            let head = serde_json::to_vec(&Parcel { id: id.into(), name: name.into(), size }).map_err(text)?;
            tx.write_all(&(head.len() as u32).to_le_bytes()).await.map_err(text)?;
            tx.write_all(&head).await.map_err(text)?;
            tokio::io::copy(&mut f, &mut tx).await.map_err(text)?;
            tx.finish().map_err(text)?;
            let mut ok = [0];
            rx.read_exact(&mut ok).await.map_err(text)?;
            Ok(())
        };
        run.await
    }
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// L'incontro con l'altro della chiamata. Lasciarlo andare lo chiude.
pub struct Pair {
    pub share: u32,
    /// Il posto dell'altro.
    pub with: u32,
    token: String,
    news: UnboundedSender<Msg>,
    line: Arc<Mutex<Option<Arc<Line>>>>,
    task: AbortHandle,
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.task.abort();
        self.line.lock().unwrap().take();
    }
}

impl Pair {
    pub fn start(m: Meet, server: &str, place: Place, tell: impl Fn(Event) + Send + Sync + 'static) -> Pair {
        let line = Arc::new(Mutex::new(None));
        let (news, mut heard) = unbounded_channel();
        let (now, server, token) = (line.clone(), server.to_string(), m.token.clone());
        let run = async move {
            let side = if m.lead { Side::Send } else { Side::Watch };
            let mut a = Attempt::start(side, m.token, &server, &m.stun);
            let link = loop {
                tokio::select! {
                    Some(say) = a.say.recv() => tell(Event::Say(say)),
                    Some(Msg::Peer { token, addrs, cert, nat }) = heard.recv() => a.peer(&token, &addrs, cert, nat),
                    l = a.done.recv() => break l.flatten(),
                }
            };
            if let Some(link) = link {
                let (pictures, queue) = channel(1);
                let (heard, deaf) = (AtomicU64::new(0), AtomicU64::new(0));
                let l = Arc::new(Line { link, since: Instant::now(), heard, deaf, pictures });
                *now.lock().unwrap() = Some(l.clone());
                tell(Event::Changed);
                talk(&l, queue, place, &tell).await;
                now.lock().unwrap().take();
                tell(Event::Changed);
            }
            // Lo chiede uno solo, o ci si incontrerebbe due volte.
            if m.lead {
                sleep(AGAIN).await;
                tell(Event::Again);
            }
        };
        Pair { share: m.share, with: m.with, token, news, line, task: tokio::spawn(run).abort_handle() }
    }

    /// Quello che l'altro ha detto attraverso il server.
    pub fn hear(&self, token: &str, news: &str) {
        if let (true, Ok(m)) = (token == self.token, Msg::parse(news)) {
            let _ = self.news.send(m);
        }
    }

    pub fn line(&self) -> Option<Arc<Line>> {
        self.line.lock().unwrap().clone()
    }

    /// Che strada fa e quanto ci mette, se si è collegati.
    pub fn near(&self) -> Option<(&'static str, Duration)> {
        self.line().filter(|l| l.good()).map(|l| (l.link.kind(), l.link.rtt()))
    }
}

/// Finché regge il collegamento.
async fn talk(l: &Arc<Line>, mut queue: Receiver<Vec<u8>>, place: Place, tell: &impl Fn(Event)) {
    let conn = &l.link.conn;
    let mut ping = interval(PING);
    let (seen, mut pictures) = channel::<Vec<u8>>(4);
    let mut good = true;
    let writer = {
        let conn = conn.clone();
        tokio::spawn(async move {
            while let Some(b) = queue.recv().await {
                let Ok(mut s) = conn.open_uni().await else { return };
                if s.write_all(&b).await.is_ok() {
                    let _ = s.finish();
                }
            }
        })
    };
    loop {
        tokio::select! {
            b = conn.read_datagram() => {
                let Ok(b) = b else { break };
                l.heard.store(l.now(), Relaxed);
                match (b.first(), b.get(1..3)) {
                    (Some(&HELLO), Some(n)) => l.deaf.store(u16::from_le_bytes([n[0], n[1]]).into(), Relaxed),
                    (Some(_), _) => tell(Event::Media(b.into())),
                    _ => {}
                }
            }
            s = conn.accept_uni() => {
                let Ok(mut s) = s else { break };
                let seen = seen.clone();
                tokio::spawn(async move {
                    if let Ok(b) = s.read_to_end(MAX_CAMERA + 64).await {
                        let _ = seen.send(b).await;
                    }
                });
            }
            Some(b) = pictures.recv() => tell(Event::Media(b)),
            s = conn.accept_bi() => {
                let Ok((mut tx, rx)) = s else { break };
                let place = place.clone();
                tokio::spawn(async move {
                    match take(rx, place).await {
                        Ok(()) => { let _ = tx.write_all(&[1]).await; let _ = tx.finish(); }
                        Err(e) => log::warn!("file diretto non arrivato: {e}"),
                    }
                });
            }
            _ = ping.tick() => {
                let n = l.silence().min(u16::MAX.into()) as u16;
                let [a, b] = n.to_le_bytes();
                let _ = conn.send_datagram(vec![HELLO, a, b].into());
                if l.good() != good {
                    good = !good;
                    tell(Event::Changed);
                }
            }
        }
    }
    writer.abort();
}

/// Mette sul disco un file che arriva.
async fn take(mut rx: quinn::RecvStream, place: Place) -> Result<()> {
    let mut len = [0; 4];
    rx.read_exact(&mut len).await.map_err(text)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > 4096 {
        return Err("intestazione troppo lunga".into());
    }
    let mut head = vec![0; len];
    rx.read_exact(&mut head).await.map_err(text)?;
    let p: Parcel = serde_json::from_slice(&head).map_err(text)?;
    if p.size > MAX_FILE {
        return Err("troppo grande".into());
    }
    let to = place(&p.id, &p.name).filter(|t| !t.exists()).ok_or("non richiesto")?;
    let part = to.with_file_name(format!("{}.parte", to.file_name().unwrap_or_default().to_string_lossy()));
    let run = async {
        tokio::fs::create_dir_all(to.parent().unwrap()).await.map_err(text)?;
        let mut o = tokio::fs::File::options();
        o.write(true).create_new(true);
        #[cfg(unix)]
        o.mode(0o600);
        let mut f = o.open(&part).await.map_err(text)?;
        let mut left = p.size;
        let mut b = vec![0; 64 * 1024];
        while left > 0 {
            let most = b.len().min(left as usize);
            let n = timeout(Duration::from_secs(20), AsyncReadExt::read(&mut rx, &mut b[..most])).await;
            let n = n.map_err(text)?.map_err(text)?;
            if n == 0 {
                return Err("si è interrotto".into());
            }
            f.write_all(&b[..n]).await.map_err(text)?;
            left -= n as u64;
        }
        f.sync_all().await.map_err(text)?;
        drop(f);
        tokio::fs::rename(&part, &to).await.map_err(text)
    };
    let r: Result<()> = run.await;
    if r.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    r
}

/// Quali pacchetti sono già arrivati: con due strade aperte la stessa voce può arrivare due volte.
#[derive(Clone, Copy, Default)]
pub struct Seen {
    top: u16,
    bits: u64,
}

impl Seen {
    /// Vero se è la prima volta che si vede.
    pub fn first(&mut self, seq: u16) -> bool {
        let ahead = seq.wrapping_sub(self.top) as i16;
        if self.bits == 0 || ahead >= 64 || ahead <= -64 {
            // Il primo, oppure l'altro ha ricominciato da capo.
            (self.top, self.bits) = (seq, 1);
            return true;
        }
        if ahead > 0 {
            (self.top, self.bits) = (seq, self.bits << ahead | 1);
            return true;
        }
        let bit = 1 << -ahead;
        let new = self.bits & bit == 0;
        self.bits |= bit;
        new
    }

    /// Più nuovo di tutti gli altri: per le immagini, quelle vecchie non servono più.
    pub fn newest(&mut self, seq: u16) -> bool {
        let old = (seq.wrapping_sub(self.top) as i16) < 0;
        self.first(seq) && (self.top == seq || !old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogni_pacchetto_una_volta_sola() {
        let mut s = Seen::default();
        let got: Vec<bool> = [65534, 65535, 65535, 1, 0, 0, 65534, 2].into_iter().map(|n| s.first(n)).collect();
        assert_eq!(got, [true, true, false, true, true, false, false, true]);
        // Chi riapre l'app ricomincia da zero.
        assert!(s.first(500) && s.first(0) && !s.first(0));
        let mut s = Seen::default();
        assert!(s.newest(10) && s.newest(12) && !s.newest(11) && !s.newest(12));
    }

    async fn until(what: &str, ok: impl Fn() -> bool) -> Duration {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(10), "mai: {what}");
            sleep(Duration::from_millis(5)).await;
        }
        t.elapsed()
    }

    #[tokio::test]
    async fn in_due_senza_server_e_ci_si_accorge_se_l_altro_tace() {
        let dir = std::env::temp_dir().join(format!("diretta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let got: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let (to_a, mut for_a) = unbounded_channel();
        let (to_b, mut for_b) = unbounded_channel();
        let meet = |lead| Meet { share: 1, token: "t".into(), stun: vec![], lead, with: 2 };
        let (d, all) = (dir.clone(), got.clone());
        let place: Place = Arc::new(move |id, name| (id != "no").then(|| d.join(format!("{id}-{name}"))));
        let say = |to: UnboundedSender<String>, all: Arc<Mutex<Vec<Vec<u8>>>>| {
            move |e| match e {
                Event::Say(m) => drop(to.send(m.json())),
                Event::Media(b) => all.lock().unwrap().push(b),
                _ => {}
            }
        };
        let a = Pair::start(meet(true), "127.0.0.1:1", place.clone(), say(to_b, Arc::default()));
        let b = Pair::start(meet(false), "127.0.0.1:1", place, say(to_a, all));
        let swap = async {
            loop {
                tokio::select! {
                    Some(m) = for_a.recv() => a.hear("t", &m),
                    Some(m) = for_b.recv() => { b.hear("altro", "{}"); b.hear("t", &m) }
                }
            }
        };
        let run = async {
            until("collegati", || a.near().is_some() && b.near().is_some()).await;
            let l = a.line().unwrap();
            assert!(l.voice(&[2; 90]) && l.picture(&[3; 40_000]));
            until("voce e webcam", || got.lock().unwrap().len() == 2).await;
            assert!(got.lock().unwrap().iter().any(|b| b.len() == 40_000));

            let big: Vec<u8> = (0..30 << 20).map(|i: u32| (i / 7) as u8).collect();
            std::fs::write(dir.join("da-mandare"), &big).unwrap();
            l.file("uno", "x.bin", &dir.join("da-mandare")).await.unwrap();
            assert!(std::fs::read(dir.join("uno-x.bin")).unwrap() == big);
            // Un file che c'è già non si riscrive, e uno non voluto non entra.
            assert!(l.file("uno", "x.bin", &dir.join("da-mandare")).await.is_err());
            assert!(l.file("no", "x.bin", &dir.join("da-mandare")).await.is_err());

            // L'altro sparisce senza salutare: in meno di mezzo secondo si parla anche dal server.
            b.task.abort();
            let t = until("silenzio", || !l.voice(&[2; 90])).await;
            assert!(t < Duration::from_millis(700), "{t:?}");
            assert!(a.near().is_none());
        };
        tokio::select! { _ = swap => {}, _ = run => {} }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
