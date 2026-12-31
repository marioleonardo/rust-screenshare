//! Il collegamento diretto con un browser: WebRTC, solo canali dati.
//!
//! Quattro canali con numeri fissi: pacchetti che si possono perdere (voce), immagini della webcam,
//! schermo e file. Chi trasmette, o chi comincia, fa la proposta. Il certificato lo garantisce
//! l'impronta scambiata attraverso il server, come per il collegamento tra due app.

use crate::direct::{open_port, ours, Heard, News, Port, Side};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::net::{Protocol, Receive};
use str0m::{crypto::CryptoProvider, Candidate, Event, Input, Output, Rtc};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedReceiver, UnboundedSender};
use tokio::sync::{oneshot, watch};
use tokio::time::{interval, sleep_until, timeout};
use video::proto::{Msg, Nat, MAX_MESSAGE};
use video::stun;
use video::team::rtc::*;

type Result<T> = std::result::Result<T, String>;

/// Quanto può aspettare nel canale: di più, e la voce arriverebbe in ritardo.
const FULL: usize = 256 * 1024;
const PING: Duration = Duration::from_millis(500);
const SILENCE: Duration = Duration::from_secs(4);

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct Do {
    chan: u16,
    binary: bool,
    data: Vec<u8>,
    done: Option<oneshot::Sender<()>>,
}

/// Quello che l'altro dice del file che gli mando.
enum Reply {
    More(u32, u64),
    End(u32, bool),
}

pub struct Wire {
    todo: Sender<Do>,
    heard: Mutex<Option<Receiver<Heard>>>,
    frames: Mutex<Option<Receiver<Vec<u8>>>>,
    replies: tokio::sync::Mutex<UnboundedReceiver<Reply>>,
    files: AtomicU32,
    pub to: Arc<Mutex<SocketAddr>>,
    rtt: Arc<AtomicU64>,
    alive: watch::Receiver<bool>,
    _port: Option<Port>,
}

impl Wire {
    pub fn rtt(&self) -> Duration {
        Duration::from_micros(self.rtt.load(Relaxed))
    }

    pub async fn closed(&self) {
        let _ = self.alive.clone().wait_for(|a| !a).await;
    }

    pub fn small(&self, data: Vec<u8>) -> bool {
        self.todo.try_send(Do { chan: SMALL, binary: true, data, done: None }).is_ok()
    }

    pub fn inbox(&self) -> Option<Receiver<Heard>> {
        self.heard.lock().unwrap().take()
    }

    pub fn frames(&self) -> Option<Receiver<Vec<u8>>> {
        self.frames.lock().unwrap().take()
    }

    pub async fn picture(&self, data: Vec<u8>) -> Result<()> {
        self.send(PICTURE, true, data).await
    }

    /// Torna quando c'è posto per altro.
    async fn send(&self, chan: u16, binary: bool, data: Vec<u8>) -> Result<()> {
        put(&self.todo, chan, binary, data).await
    }

    pub fn screen(&self) -> Screen {
        Screen(self.todo.clone())
    }

    pub async fn file(&self, head: &[u8], f: &mut (impl AsyncRead + Unpin)) -> Result<()> {
        // Uno alla volta.
        let mut replies = self.replies.lock().await;
        let n = self.files.fetch_add(1, Relaxed);
        self.send(FILE, false, format!("{START} {n}").into()).await?;
        self.send(FILE, true, [&(head.len() as u32).to_le_bytes()[..], head].concat()).await?;
        let (mut sent, mut got) = (0, 0);
        let mut end = None;
        let mut b = vec![0; PIECE];
        while end.is_none() {
            let len = f.read(&mut b).await.map_err(text)?;
            if len == 0 {
                break;
            }
            self.send(FILE, true, b[..len].to_vec()).await?;
            sent += len as u64;
            while end.is_none() {
                let wait = sent > got + AHEAD;
                let r = if wait { replies.recv().await } else { replies.try_recv().ok() };
                match r {
                    Some(Reply::More(m, all)) if m == n => got = all,
                    Some(Reply::End(m, ok)) if m == n => end = Some(ok),
                    Some(_) => {}
                    None if wait => return Err("chiuso".into()),
                    None => break,
                }
            }
        }
        while end.is_none() {
            match replies.recv().await.ok_or("chiuso")? {
                Reply::End(m, ok) if m == n => end = Some(ok),
                _ => {}
            }
        }
        end.filter(|ok| *ok).map(|_| ()).ok_or("non l'ha voluto".into())
    }
}

async fn put(todo: &Sender<Do>, chan: u16, binary: bool, data: Vec<u8>) -> Result<()> {
    let (done, wait) = oneshot::channel();
    todo.send(Do { chan, binary, data, done: Some(done) }).await.map_err(|_| "chiuso")?;
    wait.await.map_err(|_| "chiuso".into())
}

/// Lo schermo: i fotogrammi uno dietro l'altro, preceduti dalla lunghezza, a pezzi.
pub struct Screen(Sender<Do>);

impl Screen {
    pub async fn write(&self, frame: &[u8]) -> Result<()> {
        let all = [&(frame.len() as u32).to_le_bytes()[..], frame].concat();
        for piece in all.chunks(PIECE) {
            put(&self.0, SCREEN, true, piece.to_vec()).await?;
        }
        Ok(())
    }
}

fn provider() -> Arc<CryptoProvider> {
    static ONE: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    ONE.get_or_init(|| Arc::new(str0m::crypto::from_feature_flags())).clone()
}

fn channels() -> [ChannelConfig; 4] {
    let one = |id: u16, ordered, reliability| ChannelConfig {
        label: id.to_string(),
        ordered,
        reliability,
        negotiated: Some(id),
        ..Default::default()
    };
    [
        one(SMALL, false, Reliability::MaxRetransmits { retransmits: 0 }),
        one(PICTURE, false, Reliability::MaxPacketLifetime { lifetime: PICTURE_LIFE }),
        one(SCREEN, true, Reliability::Reliable),
        one(FILE, true, Reliability::Reliable),
    ]
}

struct Actor {
    rtc: Rtc,
    socks: Vec<(SocketAddr, Arc<UdpSocket>)>,
    ids: Vec<ChannelId>,
    open: usize,
    queues: [VecDeque<Do>; 4],
    heard: Sender<Heard>,
    frames: Option<Sender<Vec<u8>>>,
    /// Il pezzo di fotogramma arrivato finora.
    part: Vec<u8>,
    file: Option<(u32, UnboundedSender<Vec<u8>>)>,
    replies: UnboundedSender<Reply>,
    todo: Sender<Do>,
    to: Arc<Mutex<SocketAddr>>,
    rtt: Arc<AtomicU64>,
    began: Instant,
    last: Instant,
}

impl Actor {
    /// Fa uscire tutto quello che è pronto; dice quando svegliarsi.
    async fn drain(&mut self) -> Result<Instant> {
        loop {
            let when = loop {
                match self.rtc.poll_output().map_err(text)? {
                    Output::Timeout(t) => break t,
                    Output::Transmit(t) => {
                        if let Some((_, s)) = self.socks.iter().find(|s| s.0 == t.source) {
                            let _ = s.try_send_to(&t.contents, t.destination);
                            *self.to.lock().unwrap() = t.destination;
                        }
                    }
                    Output::Event(Event::ChannelOpen(..)) => self.open += 1,
                    Output::Event(Event::ChannelData(d)) => {
                        self.last = Instant::now();
                        let chan = self.ids.iter().position(|i| *i == d.id);
                        self.take(chan.unwrap_or(9) as u16, d.binary, d.data).await?;
                    }
                    Output::Event(_) => {}
                }
            };
            if !self.push()? {
                let hungry = self.queues.iter().any(|q| !q.is_empty());
                return Ok(if hungry { when.min(Instant::now() + Duration::from_millis(5)) } else { when });
            }
        }
    }

    /// Scrive una cosa sola: prima di un'altra bisogna far uscire quello che ne nasce.
    fn push(&mut self) -> Result<bool> {
        if self.open < self.ids.len() {
            return Ok(false);
        }
        for (q, id) in self.queues.iter_mut().zip(&self.ids) {
            let Some(d) = q.front() else { continue };
            let Some(mut c) = self.rtc.channel(*id) else { continue };
            if c.buffered_amount() > FULL || !c.write(d.binary, &d.data).map_err(text)? {
                // La voce che non parte subito non serve più.
                if d.chan == SMALL {
                    q.pop_front();
                }
                continue;
            }
            if let Some(done) = q.pop_front().and_then(|d| d.done) {
                let _ = done.send(());
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn say(&mut self, chan: u16, binary: bool, data: Vec<u8>) {
        self.queues[chan as usize].push_back(Do { chan, binary, data, done: None });
    }

    async fn take(&mut self, chan: u16, binary: bool, b: Vec<u8>) -> Result<()> {
        match chan {
            SMALL => match (b.first(), b.len()) {
                (Some(&PING_ASK), 5) => self.say(SMALL, true, [&[PING_ANSWER], &b[1..]].concat()),
                (Some(&PING_ANSWER), 5) => {
                    let sent = u32::from_le_bytes(b[1..5].try_into().unwrap());
                    let gone = (self.began.elapsed().as_micros() as u32).wrapping_sub(sent);
                    self.rtt.store(gone.into(), Relaxed);
                }
                // Chi non ascolta non deve fermare il resto.
                _ => drop(self.heard.try_send(Heard::Small(b))),
            },
            PICTURE => drop(self.heard.try_send(Heard::Picture(b))),
            SCREEN => {
                self.part.extend_from_slice(&b);
                while let Some(len) = self.part.first_chunk::<4>() {
                    let len = u32::from_le_bytes(*len) as usize;
                    if len > MAX_MESSAGE {
                        return Err("fotogramma troppo grande".into());
                    }
                    if self.part.len() < 4 + len {
                        break;
                    }
                    let rest = self.part.split_off(4 + len);
                    let frame = std::mem::replace(&mut self.part, rest).split_off(4);
                    if let Some(f) = &self.frames {
                        if f.send(frame).await.is_err() {
                            self.frames = None;
                        }
                    }
                }
            }
            FILE if binary => {
                if let Some((_, f)) = &self.file {
                    let _ = f.send(b);
                }
            }
            FILE => {
                let t = String::from_utf8_lossy(&b).into_owned();
                let mut w = t.split(' ');
                let (what, n) = (w.next().unwrap_or(""), w.next().and_then(|n| n.parse().ok()).unwrap_or(0));
                match what {
                    START => {
                        let (tx, rx) = unbounded_channel();
                        self.file = Some((n, tx));
                        tokio::spawn(receive(n, rx, self.heard.clone(), self.todo.clone()));
                    }
                    MORE => {
                        let all = w.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                        let _ = self.replies.send(Reply::More(n, all));
                    }
                    YES | NO => drop(self.replies.send(Reply::End(n, what == YES))),
                    _ => {}
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// Passa un file che arriva a chi lo mette sul disco, dicendo man mano quanto ne è passato.
async fn receive(n: u32, mut rx: UnboundedReceiver<Vec<u8>>, heard: Sender<Heard>, todo: Sender<Do>) {
    let (mut tx, inner) = tokio::io::duplex(1 << 20);
    let (ok, end) = oneshot::channel();
    if heard.send(Heard::File(Box::new(inner), ok)).await.is_err() {
        return;
    }
    let tell = |t: String| put(&todo, FILE, false, t.into());
    let pass = async {
        let (mut all, mut told) = (0u64, 0);
        while let Some(b) = rx.recv().await {
            if tx.write_all(&b).await.is_err() {
                return;
            }
            all += b.len() as u64;
            if all - told > AHEAD / 4 {
                told = all;
                let _ = tell(format!("{MORE} {n} {all}")).await;
            }
        }
    };
    let ok = tokio::select! {
        ok = end => ok.unwrap_or(false),
        _ = pass => false,
    };
    let _ = tell(format!("{} {n}", if ok { YES } else { NO })).await;
}

/// L'incontro; torna quando i canali sono aperti.
pub async fn run(
    side: Side,
    token: &str,
    stun: &[String],
    mut news: UnboundedReceiver<News>,
    say: UnboundedSender<Msg>,
) -> Result<Wire> {
    let tell = |sdp: String, cands: &[Candidate]| {
        let mut sdp = sdp;
        let all: Vec<String> = cands.iter().map(|c| c.to_sdp_string()).collect();
        for part in all.chunks(8).chain(all.is_empty().then_some(&[][..])) {
            let (sdp, addrs) = (std::mem::take(&mut sdp), part.to_vec());
            let _ = say.send(Msg::Peer { token: token.into(), addrs, cert: String::new(), nat: Nat::Unknown, sdp });
        }
    };
    let mut rtc = Rtc::builder().set_crypto_provider(provider()).build(Instant::now());
    let mut socks = Vec::new();
    let (packets, mut arrived) = channel::<(SocketAddr, SocketAddr, Vec<u8>)>(512);
    let mut readers = tokio::task::JoinSet::new();
    let mut mine = Vec::new();
    for a in ours(0).into_iter().take(12) {
        let Ok(s) = UdpSocket::bind(a).await else { continue };
        let (Ok(local), s) = (s.local_addr(), Arc::new(s)) else { continue };
        let Ok(c) = Candidate::host(local, "udp") else { continue };
        if rtc.add_local_candidate(c.clone()).is_some() {
            mine.push(c);
        }
        socks.push((local, s.clone()));
        let packets = packets.clone();
        readers.spawn(async move {
            let mut b = vec![0; 2048];
            loop {
                // Su Windows un indirizzo irraggiungibile torna qui come errore.
                match s.recv_from(&mut b).await {
                    Ok((n, from)) => {
                        if packets.send((local, from, b[..n].to_vec())).await.is_err() {
                            return;
                        }
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(1)).await,
                }
            }
        });
    }
    if socks.is_empty() {
        return Err("nessuna rete".into());
    }
    let mut servers: Vec<SocketAddr> = Vec::new();
    for s in stun {
        if let Ok(Ok(all)) = timeout(Duration::from_secs(2), tokio::net::lookup_host(s)).await {
            servers.extend(all.take(2));
        }
    }
    let home = local_ip_address::local_ip().ok();
    let home = socks.iter().map(|s| s.0).find(|a| Some(a.ip()) == home);
    let router = async move {
        match home {
            Some(a) => open_port(a.port()).await.map(|(p, ip)| (p, ip, a)),
            None => None,
        }
    };
    tokio::pin!(router);
    let (mut asked, mut port) = (false, None);

    let (todo, mut jobs) = channel(64);
    let (heard, inbox) = channel(64);
    let (frames_tx, frames) = channel(2);
    let (replies_tx, replies) = unbounded_channel();
    let now = Instant::now();
    let mut a = Actor {
        rtc,
        ids: Vec::new(),
        open: 0,
        queues: Default::default(),
        heard,
        frames: Some(frames_tx),
        part: Vec::new(),
        file: None,
        replies: replies_tx,
        todo: todo.clone(),
        to: Arc::new(Mutex::new(socks[0].0)),
        rtt: Arc::default(),
        began: now,
        last: now,
        socks,
    };
    let mut pending: Option<SdpPendingOffer> = None;
    if side == Side::Send {
        let mut change = a.rtc.sdp_api();
        a.ids = channels().into_iter().map(|c| change.add_channel_with_config(c)).collect();
        let (offer, p) = change.apply().ok_or("niente da proporre")?;
        pending = Some(p);
        tell(offer.to_sdp_string(), &mine);
    }

    // Un numero diverso per ogni socket: il router dà a ognuno la sua porta.
    let asks: HashMap<SocketAddr, [u8; 12]> = a.socks.iter().map(|s| (s.0, rand::random())).collect();
    let mut seen: Vec<SocketAddr> = Vec::new();
    let mut tick = interval(Duration::from_millis(100));
    let mut n = 0;
    while a.ids.is_empty() || a.open < a.ids.len() {
        let when = a.drain().await?;
        tokio::select! {
            _ = sleep_until(when.into()) => a.rtc.handle_input(Input::Timeout(Instant::now())).map_err(text)?,
            _ = tick.tick() => {
                n += 1;
                for (local, s) in a.socks.iter().filter(|s| n < 20 && !seen.contains(&s.0)) {
                    for to in servers.iter().filter(|t| t.is_ipv4() == local.is_ipv4()) {
                        let _ = s.try_send_to(&stun::request(asks[local]), *to);
                    }
                }
            }
            r = &mut router, if !asked => {
                asked = true;
                if let Some((p, ip, base)) = r {
                    port = Some(p);
                    let out = SocketAddr::new(ip, port.as_ref().unwrap().outside);
                    if let Some(c) = Candidate::server_reflexive(out, base, "udp").ok().filter(|_| out != base) {
                        a.rtc.add_local_candidate(c.clone());
                        tell(String::new(), &[c]);
                    }
                }
            }
            Some(m) = news.recv() => {
                if !m.sdp.is_empty() && side == Side::Watch && a.ids.is_empty() {
                    let offer = SdpOffer::from_sdp_string(&m.sdp).map_err(text)?;
                    let answer = a.rtc.sdp_api().accept_offer(offer).map_err(text)?;
                    a.drain().await?;
                    for c in channels() {
                        a.ids.push(a.rtc.direct_api().create_data_channel(c));
                        a.drain().await?;
                    }
                    tell(answer.to_sdp_string(), &mine);
                } else if let Some(p) = pending.take_if(|_| !m.sdp.is_empty()) {
                    let answer = SdpAnswer::from_sdp_string(&m.sdp).map_err(text)?;
                    a.rtc.sdp_api().accept_answer(p, answer).map_err(text)?;
                }
                // I nomi `.local` dei browser qui non si leggono: è il browser a farsi vivo.
                for c in m.addrs.iter().filter_map(|c| Candidate::from_sdp_string(c.trim_start_matches("a=")).ok()) {
                    a.drain().await?;
                    a.rtc.add_remote_candidate(c);
                }
            }
            Some((local, from, b)) = arrived.recv() => {
                if servers.contains(&from) {
                    if let Some(out) = stun::answer(&b, asks[&local]).filter(|_| !seen.contains(&local)) {
                        seen.push(local);
                        if let Some(c) = Candidate::server_reflexive(out, local, "udp").ok().filter(|_| out != local) {
                            a.rtc.add_local_candidate(c.clone());
                            tell(String::new(), &[c]);
                        }
                    }
                } else {
                    a.packet(local, from, &b)?;
                }
            }
        }
    }

    let (to, rtt) = (a.to.clone(), a.rtt.clone());
    let (life, alive) = watch::channel(true);
    tokio::spawn(async move {
        let _readers = readers;
        a.last = Instant::now();
        let mut ping = interval(PING);
        let r: Result<()> = async {
            loop {
                let when = a.drain().await?;
                let room = a.queues.iter().all(|q| q.len() < 64);
                tokio::select! {
                    _ = sleep_until(when.into()) => {
                        a.rtc.handle_input(Input::Timeout(Instant::now())).map_err(text)?;
                    }
                    Some((local, from, b)) = arrived.recv() => a.packet(local, from, &b)?,
                    d = jobs.recv(), if room => match d {
                        Some(d) if d.data.is_empty() && d.chan == BYE => return Ok(()),
                        Some(d) => a.queues[d.chan as usize].push_back(d),
                        None => return Ok(()),
                    },
                    _ = ping.tick() => {
                        if a.last.elapsed() > SILENCE || !a.rtc.is_alive() {
                            return Err("l'altro non risponde".into());
                        }
                        let stamp = (a.began.elapsed().as_micros() as u32).to_le_bytes();
                        a.say(SMALL, true, [&[PING_ASK], &stamp[..]].concat());
                    }
                }
            }
        }
        .await;
        if let Err(e) = r {
            log::info!("collegamento col browser finito: {e}");
        }
        let _ = a.rtc.close();
        let _ = a.drain().await;
        let _ = life.send(false);
    });
    Ok(Wire {
        todo,
        heard: Mutex::new(Some(inbox)),
        frames: Mutex::new(Some(frames)),
        replies: replies.into(),
        files: AtomicU32::new(1),
        to,
        rtt,
        alive,
        _port: port,
    })
}

/// Non è un canale: chiede di chiudere.
const BYE: u16 = 99;

impl Drop for Wire {
    fn drop(&mut self) {
        let todo = self.todo.clone();
        let bye = Do { chan: BYE, binary: true, data: Vec::new(), done: None };
        if let (Err(e), Ok(rt)) = (todo.try_send(bye), tokio::runtime::Handle::try_current()) {
            let bye = e.into_inner();
            rt.spawn(async move { todo.send(bye).await });
        }
    }
}

impl Actor {
    fn packet(&mut self, local: SocketAddr, from: SocketAddr, b: &[u8]) -> Result<()> {
        let Ok(r) = Receive::new(Protocol::Udp, from, local, b) else { return Ok(()) };
        self.rtc.handle_input(Input::Receive(Instant::now(), r)).map_err(text)
    }
}
