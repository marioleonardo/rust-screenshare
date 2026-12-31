//! Collegamento diretto quando si è in due: il video non passa più dal server.
//!
//! Si provano insieme tutte le strade: rete locale, Tailscale e altre VPN, IPv6, porta aperta
//! dal router (UPnP o NAT-PMP), hole punching, e se uno dei due router è difficile molte porte a
//! caso. Vince quella che risponde prima. Sopra c'è QUIC,
//! e ognuno accetta solo il certificato che l'altro ha annunciato attraverso il server.
//! Se uno dei due è un browser si usa WebRTC, in `rtc.rs`: da qui in su non cambia nulla.

use crate::rtc;
use quinn::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use quinn::rustls::{self, crypto::CryptoProvider, DigitallySignedStruct, SignatureScheme};
use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncRead;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{channel, unbounded_channel, Receiver, Sender, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;
use tokio::time::{interval, sleep, timeout};
use video::proto::{Msg, Nat, MAX_MESSAGE};
use video::stun;
use video::team::MAX_CAMERA;

/// Si spegne dalle impostazioni: chi guarda e chi trasmette si scambiano gli indirizzi di rete.
pub static ON: AtomicBool = AtomicBool::new(true);

/// Dopo questo tempo si resta sul server.
const TRY: Duration = Duration::from_secs(12);
const LEASE: u32 = 7200;
const MAX_ADDRS: usize = 24;
/// Prima di passare alle porte a caso si dà tempo alle strade semplici.
const PATIENT: Duration = Duration::from_millis(1500);
/// Con 256 porte aperte di là, dopo un migliaio di prove a caso ci si trova quasi sempre.
const SPREAD: usize = 256;
const GUESSES: usize = 20;

pub struct News {
    pub addrs: Vec<String>,
    pub cert: String,
    pub nat: Nat,
    pub sdp: String,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    /// Chi trasmette.
    Send,
    /// Chi guarda.
    Watch,
}

/// Un collegamento riuscito.
pub struct Link(Wire);

enum Wire {
    Quic { to: SocketAddr, conn: quinn::Connection, _endpoint: quinn::Endpoint, _port: Option<Port> },
    Rtc(rtc::Wire),
}

/// Cosa arriva in chiamata.
pub enum Heard {
    Small(Vec<u8>),
    Picture(Vec<u8>),
    /// Un file che comincia, e dove dire se è stato preso.
    File(Box<dyn AsyncRead + Send + Unpin>, oneshot::Sender<bool>),
}

/// Dove scrive chi trasmette lo schermo.
pub enum Screen {
    Quic(quinn::SendStream),
    Rtc(rtc::Screen),
}

fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Link {
    /// Da mostrare a chi usa l'app.
    pub fn kind(&self) -> &'static str {
        match &self.0 {
            Wire::Quic { to, .. } => kind(to.ip()),
            Wire::Rtc(w) => kind(w.to.lock().unwrap().ip()),
        }
    }

    pub fn rtt(&self) -> Duration {
        match &self.0 {
            Wire::Quic { conn, .. } => conn.rtt(),
            Wire::Rtc(w) => w.rtt(),
        }
    }

    pub async fn closed(&self) {
        match &self.0 {
            Wire::Quic { conn, .. } => drop(conn.closed().await),
            Wire::Rtc(w) => w.closed().await,
        }
    }

    /// Un pacchetto che si può perdere.
    pub fn small(&self, b: Vec<u8>) -> bool {
        match &self.0 {
            Wire::Quic { conn, .. } => conn.send_datagram(b.into()).is_ok(),
            Wire::Rtc(w) => w.small(b),
        }
    }

    pub async fn picture(&self, b: Vec<u8>) -> Result<(), String> {
        match &self.0 {
            Wire::Quic { conn, .. } => {
                let mut s = conn.open_uni().await.map_err(say)?;
                s.write_all(&b).await.map_err(say)?;
                s.finish().map_err(say)
            }
            Wire::Rtc(w) => w.picture(b).await,
        }
    }

    /// Finisce quando l'altro dice di averlo preso.
    pub async fn file(&self, head: &[u8], f: &mut (impl AsyncRead + Unpin)) -> Result<(), String> {
        let conn = match &self.0 {
            Wire::Quic { conn, .. } => conn,
            Wire::Rtc(w) => return w.file(head, f).await,
        };
        let (mut tx, mut rx) = conn.open_bi().await.map_err(say)?;
        // Prima la webcam, poi il file.
        let _ = tx.set_priority(-1);
        tx.write_all(&(head.len() as u32).to_le_bytes()).await.map_err(say)?;
        tx.write_all(head).await.map_err(say)?;
        tokio::io::copy(f, &mut tx).await.map_err(say)?;
        tx.finish().map_err(say)?;
        rx.read_exact(&mut [0]).await.map_err(say)
    }

    /// Quello che arriva in chiamata; finisce col collegamento. Si chiede una volta sola.
    pub fn inbox(&self) -> Receiver<Heard> {
        let conn = match &self.0 {
            Wire::Quic { conn, .. } => conn.clone(),
            Wire::Rtc(w) => return w.inbox().unwrap_or_else(|| channel(1).1),
        };
        let (out, inbox) = channel(64);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    b = conn.read_datagram() => {
                        let Ok(b) = b else { return };
                        if out.send(Heard::Small(b.into())).await.is_err() { return }
                    }
                    s = conn.accept_uni() => {
                        let Ok(mut s) = s else { return };
                        let out = out.clone();
                        tokio::spawn(async move {
                            if let Ok(b) = s.read_to_end(MAX_CAMERA + 64).await {
                                let _ = out.send(Heard::Picture(b)).await;
                            }
                        });
                    }
                    s = conn.accept_bi() => {
                        let Ok((mut tx, rx)) = s else { return };
                        let (ok, end) = oneshot::channel();
                        if out.send(Heard::File(Box::new(rx), ok)).await.is_err() { return }
                        tokio::spawn(async move {
                            if end.await == Ok(true) {
                                let _ = tx.write_all(&[1]).await;
                                let _ = tx.finish();
                            }
                        });
                    }
                }
            }
        });
        inbox
    }

    pub async fn screen(&self) -> Option<Screen> {
        match &self.0 {
            Wire::Quic { conn, .. } => conn.open_uni().await.ok().map(Screen::Quic),
            Wire::Rtc(w) => Some(Screen::Rtc(w.screen())),
        }
    }

    /// I fotogrammi dell'altro; finiscono col collegamento. Si chiede una volta sola.
    pub fn frames(&self) -> Receiver<Vec<u8>> {
        match &self.0 {
            Wire::Quic { conn, .. } => {
                let (out, rx) = channel(2);
                tokio::spawn(read(conn.clone(), out));
                rx
            }
            Wire::Rtc(w) => w.frames().unwrap_or_else(|| channel(1).1),
        }
    }
}

impl Screen {
    pub async fn write(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Screen::Quic(s) => write(s, data).await,
            Screen::Rtc(s) => s.write(data).await,
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        if let Wire::Quic { conn, .. } = &self.0 {
            conn.close(0u32.into(), b"");
        }
    }
}

fn tailscale(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64,
        IpAddr::V6(a) => a.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

/// L'indirizzo di questo computer su Tailscale, se c'è.
pub fn tailscale_ip() -> Option<IpAddr> {
    let all = local_ip_address::list_afinet_netifas().unwrap_or_default();
    all.into_iter().map(|(_, ip)| ip).find(|ip| ip.is_ipv4() && tailscale(*ip))
}

fn kind(ip: IpAddr) -> &'static str {
    let ip = ip.to_canonical();
    let near = match ip {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    };
    match ip {
        _ if tailscale(ip) => "Tailscale",
        _ if near => "rete locale",
        _ => "internet",
    }
}

/// Un tentativo in corso. Lasciarlo andare lo ferma.
pub struct Attempt {
    pub token: String,
    theirs: UnboundedSender<News>,
    /// Messaggi da far arrivare all'altro attraverso il server.
    pub say: UnboundedReceiver<Msg>,
    pub done: Receiver<Option<Link>>,
    task: AbortHandle,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Attempt {
    /// `server` è l'indirizzo del relay, `stun` quelli che ha detto lui: `:porta` o `host:porta`.
    pub fn start(side: Side, web: bool, token: String, server: &str, stun: &[String]) -> Attempt {
        let full = |s: &String| match s.strip_prefix(':') {
            Some(port) => format!("{}:{port}", host(server)),
            None => s.clone(),
        };
        let stun: Vec<_> = stun.iter().take(4).map(full).collect();
        let (theirs, news) = unbounded_channel();
        let (tx, say) = unbounded_channel();
        let (end, done) = channel(1);
        let t = token.clone();
        let task = tokio::spawn(async move {
            let link = timeout(TRY, async {
                match web {
                    true => rtc::run(side, &t, &stun, news, tx).await.map(|w| Link(Wire::Rtc(w))),
                    false => run(side, &t, &stun, news, tx).await,
                }
            });
            let link = link.await.unwrap_or_else(|_| Err("nessuna strada diretta".into()));
            match &link {
                Ok(l) => log::info!("collegamento diretto: {} in {:?}", l.kind(), l.rtt()),
                Err(e) => log::info!("si resta sul server: {e}"),
            }
            let _ = end.send(link.ok()).await;
        });
        Attempt { token, theirs, say, done, task: task.abort_handle() }
    }

    /// Quello che dice l'altro attraverso il server.
    pub fn hear(&self, m: Msg) {
        if let Msg::Peer { token, mut addrs, cert, nat, sdp } = m {
            addrs.truncate(MAX_ADDRS);
            if token == self.token {
                let _ = self.theirs.send(News { addrs, cert, nat, sdp });
            }
        }
    }
}

fn host(server: &str) -> String {
    let url = relay::client::ws_url(server);
    let h = url.split("://").nth(1).unwrap_or("").trim_end_matches("/ws");
    let h = h.split('/').next().unwrap_or("");
    match h.rsplit_once(':') {
        Some((a, port)) if port.parse::<u16>().is_ok() => a.to_string(),
        _ => h.to_string(),
    }
}

fn bind() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let open = |domain, at: SocketAddr| {
        let s = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        if at.is_ipv6() {
            s.set_only_v6(false)?;
        }
        s.set_nonblocking(true)?;
        s.bind(&at.into())?;
        UdpSocket::from_std(s.into())
    };
    open(Domain::IPV6, (Ipv6Addr::UNSPECIFIED, 0).into())
        .or_else(|_| open(Domain::IPV4, (Ipv4Addr::UNSPECIFIED, 0).into()))
}

/// L'indirizzo nella forma che vuole questo socket.
fn fit(s: &UdpSocket, a: SocketAddr) -> Option<SocketAddr> {
    let v6 = s.local_addr().ok()?.is_ipv6();
    match a {
        SocketAddr::V4(v) if v6 => Some((v.ip().to_ipv6_mapped(), v.port()).into()),
        SocketAddr::V6(_) if !v6 => None,
        a => Some(a),
    }
}

pub fn ours(port: u16) -> Vec<SocketAddr> {
    let all = local_ip_address::list_afinet_netifas().unwrap_or_default();
    let good = |ip: &IpAddr| match ip {
        IpAddr::V4(a) => !a.is_link_local() && !a.is_loopback(),
        IpAddr::V6(a) => !a.is_unicast_link_local() && !a.is_loopback(),
    };
    let mut out: Vec<_> = all.into_iter().map(|(_, ip)| ip).filter(good).map(|ip| (ip, port).into()).collect();
    out.sort();
    out.dedup();
    out.truncate(MAX_ADDRS - 4);
    out
}

/// Pacchetto di prova: tipo, chi lo manda, ora di partenza, segreto del tentativo.
fn knock(answer: bool, side: Side, stamp: u64, token: &str) -> Vec<u8> {
    let mut b = vec![0, answer as u8, (side == Side::Send) as u8];
    b.extend_from_slice(&stamp.to_le_bytes());
    b.extend_from_slice(token.as_bytes());
    b
}

async fn run(
    side: Side,
    token: &str,
    stun: &[String],
    mut news: UnboundedReceiver<News>,
    say: UnboundedSender<Msg>,
) -> Result<Link, String> {
    let mut sock = bind().map_err(|e| e.to_string())?;
    let port = sock.local_addr().map_err(|e| e.to_string())?.port();
    let me = me();
    let tell = |addrs: Vec<SocketAddr>, nat: Nat| {
        let addrs = addrs.iter().map(|a| a.to_string()).collect();
        let _ = say.send(Msg::Peer { token: token.into(), addrs, cert: me.print.clone(), nat, sdp: String::new() });
    };
    tell(ours(port), Nat::Unknown);

    let mut servers: Vec<SocketAddr> = Vec::new();
    for s in stun {
        if let Ok(Ok(all)) = timeout(Duration::from_secs(2), tokio::net::lookup_host(s)).await {
            servers.extend(all.filter_map(|a| fit(&sock, a)).take(2));
        }
    }
    let ask: [u8; 12] = rand::random();
    // Il router risponde con calma: intanto si prova il resto.
    let router = open_port(port);
    tokio::pin!(router);
    let (mut asked, mut opened) = (false, None);

    let began = Instant::now();
    let mut theirs: Vec<SocketAddr> = Vec::new();
    let mut print = String::new();
    // Come ci vede ogni server, e che router abbiamo.
    let mut seen: HashMap<SocketAddr, SocketAddr> = HashMap::new();
    let (mut mine, mut nat) = (Nat::Unknown, Nat::Unknown);
    // Indirizzi dell'altro visti da fuori.
    let mut outside: Vec<SocketAddr> = Vec::new();
    let (found_tx, mut found) = channel(1);
    let mut spread = false;
    let mut good: HashMap<SocketAddr, Duration> = HashMap::new();
    let mut first: Option<Instant> = None;
    let mut tick = interval(Duration::from_millis(100));
    let mut buf = [0u8; 2048];
    let mut n = 0u32;
    let to = loop {
        tokio::select! {
            _ = tick.tick() => {
                if first.is_some_and(|t| t.elapsed() > Duration::from_millis(250)) {
                    let best = good.iter().min_by_key(|g| g.1).map(|g| *g.0);
                    if let Some(a) = best { break Some(a) }
                }
                if n < 20 && seen.len() < servers.len() || n.is_multiple_of(50) {
                    for s in &servers {
                        let _ = sock.try_send_to(&stun::request(ask), *s);
                    }
                }
                let stamp = began.elapsed().as_micros() as u64;
                for a in &theirs {
                    let _ = sock.try_send_to(&knock(false, side, stamp, token), *a);
                }
                n += 1;
                if good.is_empty() && began.elapsed() > PATIENT {
                    let v4 = outside.iter().find(|a| a.ip().to_canonical().is_ipv4());
                    match (mine, nat, v4) {
                        (Nat::Hard, Nat::Easy | Nat::Unknown, Some(a)) if !spread => {
                            spread = true;
                            let hello = knock(false, side, 0, token);
                            tokio::spawn(many(*a, hello, token.to_string(), found_tx.clone()));
                        }
                        (Nat::Easy, Nat::Hard, Some(a)) => for _ in 0..GUESSES {
                            let to = SocketAddr::new(a.ip(), rand::random_range(1024..=u16::MAX));
                            let Some(to) = fit(&sock, to) else { break };
                            let _ = sock.try_send_to(&knock(false, side, stamp, token), to);
                        },
                        _ => {}
                    }
                }
            }
            Some((s, from)) = found.recv() => {
                log::debug!("trovati da una porta a caso: {from}");
                // Da qui in poi si usa la porta che ha funzionato.
                if good.is_empty() {
                    (sock, theirs) = (s, vec![from]);
                }
            }
            r = &mut router, if !asked => {
                asked = true;
                if let Some((p, ip)) = r {
                    tell(vec![(ip, p.outside).into()], Nat::Unknown);
                    opened = Some(p);
                }
            }
            Some(m) = news.recv() => {
                if print.is_empty() { print = m.cert }
                if m.nat != Nat::Unknown { nat = m.nat }
                log::debug!("l'altro: {:?} {:?}", m.addrs, m.nat);
                for a in m.addrs.iter().filter_map(|a| a.parse().ok()) {
                    if let Some(a) = fit(&sock, a).filter(|a| !theirs.contains(a) && a.port() != 0) {
                        if theirs.len() < MAX_ADDRS { theirs.push(a) }
                    }
                    if m.nat != Nat::Unknown { outside.push(a) }
                }
            }
            // Si guarda senza togliere: se è già QUIC tocca a lui leggerlo.
            r = sock.peek_from(&mut buf) => {
                let Ok((len, from)) = r else {
                    // Su Windows un indirizzo irraggiungibile torna qui come errore.
                    let _ = sock.try_recv_from(&mut buf);
                    sleep(Duration::from_millis(1)).await;
                    continue;
                };
                if side == Side::Send && buf[0] & 0xc0 == 0xc0 && good.contains_key(&from) {
                    // Il certificato arriva dal server: può metterci più del primo pacchetto.
                    if !print.is_empty() { break None }
                    sleep(Duration::from_millis(5)).await;
                    while let Ok(m) = news.try_recv() { if print.is_empty() { print = m.cert } }
                    continue;
                }
                let _ = sock.try_recv_from(&mut buf);
                let b = &buf[..len];
                if servers.contains(&from) {
                    if let Some(a) = stun::answer(b, ask).filter(|a| seen.get(&from) != Some(a)) {
                        // Stessa porta da due punti diversi: router facile.
                        let twin = seen.iter().find(|s| *s.0 != from && s.1.is_ipv4() == a.is_ipv4());
                        mine = match twin {
                            Some((_, b)) if *b == a => Nat::Easy,
                            Some(_) => Nat::Hard,
                            None => mine,
                        };
                        seen.insert(from, a);
                        log::debug!("visto da {from} come {a}: router {mine:?}");
                        tell(vec![a], mine);
                    }
                    continue;
                }
                let other = (side == Side::Watch) as u8;
                if b.len() != 11 + token.len() || b[0] != 0 || b[2] != other || &b[11..] != token.as_bytes() {
                    continue;
                }
                let stamp = u64::from_le_bytes(b[3..11].try_into().unwrap());
                if b[1] == 0 {
                    let _ = sock.try_send_to(&knock(true, side, stamp, token), from);
                    // Un NAT può mostrarci un indirizzo che l'altro non conosceva.
                    if !theirs.contains(&from) && theirs.len() < MAX_ADDRS { theirs.push(from) }
                    if side == Side::Send { good.entry(from).or_default(); }
                } else if side == Side::Watch {
                    let rtt = began.elapsed().saturating_sub(Duration::from_micros(stamp));
                    good.entry(from).and_modify(|r| *r = rtt.min(*r)).or_insert(rtt);
                    first.get_or_insert_with(Instant::now);
                }
            }
        }
    };
    if print.is_empty() {
        return Err("certificato mancante".into());
    }
    let std = sock.into_std().map_err(|e| e.to_string())?;
    let (endpoint, conn) = quic(side, std, to, &print).await?;
    Ok(Link(Wire::Quic { to: conn.remote_address(), conn, _endpoint: endpoint, _port: opened }))
}

/// Apre tante porte verso l'altro e restituisce la prima da cui si sente rispondere.
async fn many(to: SocketAddr, hello: Vec<u8>, token: String, found: Sender<(UdpSocket, SocketAddr)>) {
    let mut all: Vec<UdpSocket> = Vec::new();
    for _ in 0..SPREAD {
        let Ok(s) = bind() else { break };
        if let Some(a) = fit(&s, to) {
            let _ = s.send_to(&hello, a).await;
        }
        all.push(s);
    }
    let mut b = [0u8; 128];
    let mut tick = interval(Duration::from_millis(20));
    for _ in 0..(TRY.as_millis() / 20) {
        tick.tick().await;
        let hit = all.iter().enumerate().find_map(|(i, s)| match s.try_recv_from(&mut b) {
            Ok((n, from)) if b[..n].ends_with(token.as_bytes()) => Some((i, from)),
            _ => None,
        });
        if let Some((i, from)) = hit {
            let _ = found.send((all.swap_remove(i), from)).await;
            return;
        }
    }
}

#[allow(deprecated)]
async fn quic(
    side: Side,
    sock: std::net::UdpSocket,
    to: Option<SocketAddr>,
    print: &str,
) -> Result<(quinn::Endpoint, quinn::Connection), String> {
    fn text(e: impl std::fmt::Display) -> String {
        e.to_string()
    }
    let me = me();
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(Duration::from_secs(4).try_into().map_err(text)?))
        .keep_alive_interval(Some(Duration::from_secs(1)))
        .initial_rtt(Duration::from_millis(100))
        // Poco in viaggio: se la rete rallenta si saltano fotogrammi invece di accumularli.
        .send_window(1024 * 1024)
        .max_concurrent_bidi_streams(2u32.into())
        .max_concurrent_uni_streams(4u32.into());
    let transport = Arc::new(transport);
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let only = Arc::new(Only { print: print.into(), provider: provider.clone() });
    let (cert, key) = (vec![me.cert.clone()], PrivatePkcs8KeyDer::from(me.key.clone()));
    let runtime = Arc::new(quinn::TokioRuntime);
    let tls13 = &[&rustls::version::TLS13];
    if side == Side::Send {
        let mut c = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(tls13)
            .map_err(text)?
            .with_client_cert_verifier(only)
            .with_single_cert(cert, key.into())
            .map_err(text)?;
        c.alpn_protocols = vec![b"proj/1".to_vec()];
        let c = quinn::crypto::rustls::QuicServerConfig::try_from(c).map_err(text)?;
        let mut c = quinn::ServerConfig::with_crypto(Arc::new(c));
        c.transport_config(transport);
        let e = quinn::Endpoint::new(Default::default(), Some(c), sock, runtime).map_err(text)?;
        loop {
            // Chi non ha il certificato giusto non blocca chi ce l'ha.
            let incoming = e.accept().await.ok_or("chiuso")?;
            if let Ok(conn) = incoming.await {
                return Ok((e, conn));
            }
        }
    }
    let mut c = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(tls13)
        .map_err(text)?
        .dangerous()
        .with_custom_certificate_verifier(only)
        .with_client_auth_cert(cert, key.into())
        .map_err(text)?;
    c.alpn_protocols = vec![b"proj/1".to_vec()];
    let c = quinn::crypto::rustls::QuicClientConfig::try_from(c).map_err(text)?;
    let mut c = quinn::ClientConfig::new(Arc::new(c));
    c.transport_config(transport);
    let e = quinn::Endpoint::new(Default::default(), None, sock, runtime).map_err(text)?;
    let conn = e.connect_with(c, to.ok_or("nessun indirizzo")?, "proj").map_err(text)?.await.map_err(text)?;
    Ok((e, conn))
}

/// I fotogrammi uno dietro l'altro, preceduti dalla lunghezza.
async fn write(s: &mut quinn::SendStream, data: &[u8]) -> Result<(), String> {
    s.write_all(&(data.len() as u32).to_le_bytes()).await.map_err(|e| e.to_string())?;
    s.write_all(data).await.map_err(|e| e.to_string())
}

/// Finisce quando finisce il collegamento.
async fn read(conn: quinn::Connection, out: Sender<Vec<u8>>) {
    let Ok(mut s) = conn.accept_uni().await else { return };
    let mut len = [0u8; 4];
    while s.read_exact(&mut len).await.is_ok() {
        let n = u32::from_le_bytes(len) as usize;
        if n > MAX_MESSAGE {
            return;
        }
        let mut b = vec![0; n];
        if s.read_exact(&mut b).await.is_err() || out.send(b).await.is_err() {
            return;
        }
    }
}

struct Me {
    cert: CertificateDer<'static>,
    key: Vec<u8>,
    print: String,
}

/// Certificato valido finché l'app è aperta.
fn me() -> &'static Me {
    static ME: OnceLock<Me> = OnceLock::new();
    ME.get_or_init(|| {
        let c = rcgen::generate_simple_self_signed(vec!["proj".into()]).expect("certificato");
        let cert = c.cert.der().clone();
        Me { print: print(&cert), key: c.signing_key.serialize_der(), cert }
    })
}

fn print(cert: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, cert).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// Accetta un solo certificato, quello annunciato.
#[derive(Debug)]
struct Only {
    print: String,
    provider: Arc<CryptoProvider>,
}

impl Only {
    fn check(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        let right = print(cert) == self.print;
        right.then_some(()).ok_or(rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer))
    }
    fn signed(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, s, &self.provider.signature_verification_algorithms)
    }
    fn refuse() -> rustls::Error {
        rustls::Error::General("serve TLS 1.3".into())
    }
}

impl rustls::client::danger::ServerCertVerifier for Only {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        self.check(cert).map(|_| rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(Self::refuse())
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.signed(m, c, s)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

impl rustls::server::danger::ClientCertVerifier for Only {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        self.check(cert).map(|_| rustls::server::danger::ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(Self::refuse())
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.signed(m, c, s)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// Porta aperta sul router; si richiude quando il collegamento finisce, o da sola dopo due ore.
pub struct Port {
    pub outside: u16,
    close: Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send + Sync>>>,
}

impl Drop for Port {
    fn drop(&mut self) {
        if let (Some(c), Ok(rt)) = (self.close.take(), tokio::runtime::Handle::try_current()) {
            rt.spawn(c);
        }
    }
}

fn private(ip: &IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(a) if a.is_private() => Some(*a),
        _ => None,
    }
}

pub async fn open_port(port: u16) -> Option<(Port, IpAddr)> {
    let Ok(IpAddr::V4(me)) = local_ip_address::local_ip() else { return None };
    private(&me.into())?;
    let pmp = nat_pmp(me, port, LEASE);
    let upnp = upnp(me, port);
    tokio::pin!(pmp, upnp);
    // Vale il primo che riesce.
    tokio::select! {
        Some(p) = &mut pmp => Some(p),
        Some(p) = &mut upnp => Some(p),
        else => None,
    }
}

async fn upnp(me: Ipv4Addr, port: u16) -> Option<(Port, IpAddr)> {
    use igd_next::{aio::tokio::search_gateway, PortMappingProtocol::UDP, SearchOptions};
    let mut opt = SearchOptions::default();
    opt.bind_addr = (me, 0).into();
    (opt.timeout, opt.single_search_timeout) = (Some(Duration::from_secs(4)), Some(Duration::from_secs(4)));
    let g = search_gateway(opt).await.ok()?;
    let ip = g.get_external_ip().await.ok()?;
    let outside = g.add_any_port(UDP, (me, port).into(), LEASE, "proj").await.ok()?;
    let close = async move {
        let _ = g.remove_port(UDP, outside).await;
    };
    Some((Port { outside, close: Some(Box::pin(close)) }, ip))
}

/// Il router di casa è quasi sempre il primo o l'ultimo indirizzo della rete.
async fn nat_pmp(me: Ipv4Addr, port: u16, lease: u32) -> Option<(Port, IpAddr)> {
    let s = UdpSocket::bind((me, 0)).await.ok()?;
    let [a, b, c, _] = me.octets();
    let mut ask = vec![0, 1, 0, 0];
    ask.extend_from_slice(&port.to_be_bytes());
    ask.extend_from_slice(&port.to_be_bytes());
    ask.extend_from_slice(&lease.to_be_bytes());
    // Prima l'indirizzo esterno, poi la porta: rispondono nello stesso ordine.
    let mut ip = None;
    let mut r = [0u8; 16];
    for wait in [250, 500, 1000] {
        for last in [1, 254] {
            for m in [&[0u8, 0][..], &ask] {
                let _ = s.send_to(m, (Ipv4Addr::new(a, b, c, last), 5351)).await;
            }
        }
        while let Ok(Ok((n, from))) = timeout(Duration::from_millis(wait), s.recv_from(&mut r)).await {
            if n == 12 && r[..4] == [0, 128, 0, 0] {
                ip = Some(IpAddr::from([r[8], r[9], r[10], r[11]]));
            }
            if n != 16 || r[..4] != [0, 129, 0, 0] || r[8..10] != port.to_be_bytes() {
                continue;
            }
            let outside = u16::from_be_bytes([r[10], r[11]]);
            let close = async move {
                let mut bye = vec![0, 1, 0, 0];
                bye.extend_from_slice(&port.to_be_bytes());
                bye.extend_from_slice(&[0; 6]);
                let _ = s.send_to(&bye, from).await;
            };
            return Some((Port { outside, close: Some(Box::pin(close)) }, ip?));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn riconosce_la_strada() {
        let k = |s: &str| kind(s.parse().unwrap());
        assert_eq!(k("100.101.2.3"), "Tailscale");
        assert_eq!(k("::ffff:100.64.0.1"), "Tailscale");
        assert_eq!(k("fd7a:115c:a1e0::5"), "Tailscale");
        assert_eq!(k("100.128.0.1"), "internet");
        assert_eq!(k("192.168.1.4"), "rete locale");
        assert_eq!(k("2001:db8::1"), "internet");
    }

    #[test]
    fn trova_il_nome_del_server() {
        assert_eq!(host("https://schermo.example"), "schermo.example");
        assert_eq!(host("10.0.0.2:9000"), "10.0.0.2");
        assert_eq!(host("wss://a.example:8443/ws"), "a.example");
        assert_eq!(host("http://[::1]:7878"), "[::1]");
    }

    /// Due tentativi che si parlano attraverso il server.
    async fn pair(token: (&str, &str), web: bool, swap_cert: bool) -> (Option<Link>, Option<Link>) {
        let mut a = Attempt::start(Side::Send, web, token.0.into(), "127.0.0.1:1", &[]);
        let mut b = Attempt::start(Side::Watch, web, token.1.into(), "127.0.0.1:1", &[]);
        let (mut la, mut lb) = (None, None);
        let end = sleep(Duration::from_secs(4));
        tokio::pin!(end);
        // Un certificato che non è il suo.
        let swap = |m: Msg| match m {
            Msg::Peer { token, addrs, nat, sdp, .. } if swap_cert => {
                let old = sdp.split("a=fingerprint:sha-256 ").nth(1).and_then(|s| s.get(..95)).unwrap_or("-");
                let sdp = sdp.replace(old, &["00"; 32].join(":"));
                Msg::Peer { token, addrs, nat, sdp, cert: "00".repeat(32) }
            }
            m => m,
        };
        while la.is_none() || lb.is_none() {
            tokio::select! {
                Some(m) = a.say.recv() => b.hear(swap(m)),
                Some(m) = b.say.recv() => a.hear(m),
                l = a.done.recv(), if la.is_none() => la = l,
                l = b.done.recv(), if lb.is_none() => lb = l,
                _ = &mut end => break,
            }
        }
        (la.flatten(), lb.flatten())
    }

    #[tokio::test]
    async fn due_computer_si_trovano() {
        for web in [false, true] {
            let t = "ab".repeat(16);
            let (Some(a), Some(b)) = pair((&t, &t), web, false).await else { panic!("niente collegamento: {web}") };
            let mut rx = b.frames();
            let mut s = a.screen().await.unwrap();
            let big = vec![7u8; 3_000_000];
            for data in [&b"uno"[..], &big, b""] {
                s.write(data).await.unwrap();
                assert_eq!(rx.recv().await.unwrap(), data);
            }
            // Chi trasmette chiude: di là si viene a sapere subito.
            drop(a);
            assert!(timeout(Duration::from_secs(1), rx.recv()).await.unwrap().is_none(), "{web}");
        }
    }

    #[tokio::test]
    async fn un_estraneo_resta_fuori() {
        for web in [false, true] {
            let t = "ab".repeat(16);
            let (a, b) = pair((&t, &"cd".repeat(16)), web, false).await;
            assert!(a.is_none() && b.is_none());
            let (a, b) = pair((&t, &t), web, true).await;
            assert!(a.is_none() && b.is_none());
        }
    }
}
