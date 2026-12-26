//! Relay: un caster manda il flusso una volta, il relay lo consegna a tutti gli spettatori.
//! È usato sia dal server dedicato sia dentro l'app desktop, per la rete locale.

pub mod client;
mod edge;
mod files;
mod gate;
mod mail;
pub mod oidc;
mod post;
mod room;
mod session;
mod team;
mod web;

pub use tokio_tungstenite;

use axum::extract::{connect_info::ConnectInfo, ws::WebSocketUpgrade, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::serve::ListenerExt;
use axum::{body::Body, extract::DefaultBodyLimit, extract::Path, routing::get, routing::post, Router};
use room::Rooms;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

/// Contiene una password: non si stampa.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[derive(Clone, Debug)]
pub struct Smtp {
    /// `smtps://utente:password@host`, o `smtp://host:porta` per un server interno.
    pub url: Secret,
    pub from: String,
    /// Indirizzo pubblico di questo server, per il link negli inviti.
    pub server: String,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Se presente, serve per trasmettere.
    pub publish_key: Option<String>,
    pub max_viewers: usize,
    pub max_rooms: usize,
    /// Indirizzo ws(s):// di un altro relay da cui prendere le stanze che qui non ci sono.
    pub upstream: Option<String>,
    /// Legge l'IP da X-Forwarded-For: solo dietro un proxy fidato.
    pub trust_proxy: bool,
    /// Quanto resta aperta una stanza se il caster cade.
    pub grace: Duration,
    /// Accesso del team con Zitadel. Senza, `/team` non esiste.
    pub oidc: Option<oidc::Oidc>,
    /// Ogni quanto si richiede a Zitadel se una persona può ancora entrare.
    pub recheck: Duration,
    /// Chi perde la linea del team continua a vedere e trasmettere per questo tempo, poi basta.
    pub linger: Duration,
    /// Quando si è in due, fa conoscere i due computer così si collegano senza passare di qui.
    /// Risponde anche in UDP, sulla stessa porta e su quella dopo.
    pub direct: bool,
    /// Server STUN da usare al posto di questo, `host:porta`.
    pub stun: Vec<String>,
    /// Cartella per riunioni, caselle e file di passaggio. Senza, si perdono a ogni riavvio.
    pub data: Option<std::path::PathBuf>,
    /// RabbitMQ per i messaggi in attesa. Senza, stanno in memoria.
    pub amqp: Option<Secret>,
    pub smtp: Option<Smtp>,
    /// Peso massimo di un file nella chat.
    pub max_file: u64,
    /// Certificato e chiave PEM per rispondere anche in HTTPS sulla stessa porta
    /// (es. certificato Tailscale). Nessuno dei due: solo HTTP in chiaro.
    pub tls_cert: Option<std::path::PathBuf>,
    pub tls_key: Option<std::path::PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            publish_key: None,
            max_viewers: 10_000,
            max_rooms: 1_000,
            upstream: None,
            trust_proxy: false,
            grace: Duration::from_secs(20),
            oidc: None,
            recheck: Duration::from_secs(600),
            linger: Duration::from_secs(120),
            direct: false,
            stun: Vec::new(),
            data: None,
            amqp: None,
            smtp: None,
            max_file: 100 << 20,
            tls_cert: None,
            tls_key: None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Metrics {
    pub viewers: AtomicUsize,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
    pub frames_out: AtomicU64,
    pub skipped: AtomicU64,
    pub key_requests: AtomicU64,
}

pub(crate) struct App {
    pub cfg: Config,
    pub rooms: Rooms,
    pub metrics: Metrics,
    pub gate: Arc<gate::Gate>,
    pub team: Arc<team::Team>,
}

impl App {
    fn stun(&self) -> &[String] {
        &self.cfg.stun
    }
}

pub fn router(cfg: Config) -> Router {
    let team = Arc::new(team::Team::new(&cfg));
    let app = Arc::new(App { cfg, rooms: Rooms::default(), metrics: Metrics::default(), gate: Arc::default(), team });
    Router::new()
        .route("/ws", get(upgrade))
        .route("/team", get(join_team))
        .route("/team/config", get(login))
        .route("/team/file", post(upload).layer(DefaultBodyLimit::disable()))
        .route("/team/file/{id}", get(download))
        .route("/health", get(|| async { "ok" }))
        .route("/metrics", get(metrics))
        .fallback(web::file)
        .with_state(app)
}

/// L'indirizzo di chi chiama, ridotto alla sua rete se è IPv6.
fn caller(app: &App, addr: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let forwarded = || headers.get("x-forwarded-for")?.to_str().ok()?.rsplit(',').next()?.trim().parse().ok();
    gate::network(if app.cfg.trust_proxy { forwarded() } else { None }.unwrap_or(addr.ip()))
}

/// `null` se questo server non ha un team.
async fn login(State(app): State<Arc<App>>) -> axum::Json<Option<video::team::Login>> {
    let config = app.team.verifier.as_ref().map(|v| v.config());
    axum::Json(config.map(|c| video::team::Login {
        issuer: c.issuer.clone(),
        client_id: c.client_id.clone(),
        web_client_id: c.web_client_id.clone(),
        scopes: c.scopes.clone().unwrap_or(video::team::SCOPES.into()),
    }))
}

fn pass(headers: &HeaderMap) -> &str {
    headers.get("authorization").and_then(|v| v.to_str().ok()?.strip_prefix("Bearer ")).unwrap_or("")
}

/// Un file per la chat. Risponde col suo nome, da mettere nel messaggio.
async fn upload(State(app): State<Arc<App>>, headers: HeaderMap, body: Body) -> Response {
    let Some(from) = app.team.owner(pass(&headers)).pop() else { return StatusCode::UNAUTHORIZED.into_response() };
    match app.team.files.put(&from, body).await {
        Ok(id) => id.into_response(),
        Err(e) => (StatusCode::PAYLOAD_TOO_LARGE, e).into_response(),
    }
}

async fn download(State(app): State<Arc<App>>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let by = app.team.owner(pass(&headers));
    if by.is_empty() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some((path, size)) = by.iter().find_map(|b| app.team.files.find(&id, b)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(f) = tokio::fs::File::open(path).await else { return StatusCode::NOT_FOUND.into_response() };
    let head = [
        ("content-type", "application/octet-stream".to_string()),
        ("content-length", size.to_string()),
        // Mai aperto dal browser come se fosse una pagina di questo sito.
        ("content-disposition", "attachment".into()),
        ("x-content-type-options", "nosniff".into()),
        ("cache-control", "no-store".into()),
    ];
    (head, Body::from_stream(tokio_util::io::ReaderStream::new(f))).into_response()
}

/// Indirizzo del peer da una richiesta qualsiasi: in TLS arriva dal nostro
/// `PeerAddr`, in HTTP da `SocketAddr` (fornito da axum per il listener TCP).
/// Due estrattori: le due versioni di `serve` collegano l'uno o l'altro
/// percorso, mai entrambi insieme sulla stessa richiesta.
async fn join_team(
    ws: WebSocketUpgrade,
    addr: PeerOrSocket,
    headers: HeaderMap,
    State(app): State<Arc<App>>,
) -> Response {
    let Some(verifier) = app.team.verifier.clone() else { return StatusCode::NOT_FOUND.into_response() };
    let Some(pass) = app.gate.enter(caller(&app, addr.get(), &headers), false) else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.max_message_size(video::team::MAX_TEXT)
        .max_frame_size(video::team::MAX_TEXT)
        .on_upgrade(move |socket| team::run(app.team.clone(), verifier, socket, pass))
}

#[derive(serde::Deserialize)]
struct As {
    #[serde(default)]
    role: String,
}

async fn upgrade(
    ws: WebSocketUpgrade,
    Query(q): Query<As>,
    addr: PeerOrSocket,
    headers: HeaderMap,
    State(app): State<Arc<App>>,
) -> Response {
    let ip = caller(&app, addr.get(), &headers);
    // Solo chi trasmette manda messaggi grandi.
    let publisher = q.role == "publisher";
    let Some(pass) = app.gate.enter(ip, publisher) else { return StatusCode::TOO_MANY_REQUESTS.into_response() };
    let max = if publisher { video::proto::MAX_MESSAGE } else { 64 * 1024 };
    ws.max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| session::run(app, socket, ip, publisher, pass))
}

async fn metrics(State(app): State<Arc<App>>) -> String {
    let m = &app.metrics;
    format!(
        "relay_rooms {}\nrelay_viewers {}\nrelay_bytes_in {}\nrelay_bytes_out {}\nrelay_frames_out {}\nrelay_frames_skipped {}\nrelay_key_requests {}\nrelay_team_online {}\n",
        app.rooms.count(),
        m.viewers.load(Relaxed),
        m.bytes_in.load(Relaxed),
        m.bytes_out.load(Relaxed),
        m.frames_out.load(Relaxed),
        m.skipped.load(Relaxed),
        m.key_requests.load(Relaxed),
        app.team.online(),
    )
}

/// Serve finché `stop` non termina; al ritorno la porta è di nuovo libera.
///
/// Con `tls_cert`+`tls_key` in `cfg`, la stessa porta risponde in HTTPS
/// (e il WebSocket diventa `wss://`); senza, resta HTTP in chiaro.
pub async fn serve(listener: TcpListener, cfg: Config, stop: impl Future<Output = ()>) -> std::io::Result<()> {
    let at = listener.local_addr()?;
    let acceptor = match (&cfg.tls_cert, &cfg.tls_key) {
        (Some(cert), Some(key)) => Some(tls_acceptor(cert, key)?),
        (Some(_), None) | (None, Some(_)) => {
            eprintln!("TLS_CERT e TLS_KEY vanno insieme: relay in HTTP.");
            None
        }
        _ => None,
    };
    let mut cfg = cfg;
    let mut udp = Vec::new();
    if cfg.direct && cfg.stun.is_empty() {
        // Con due porte si capisce anche che tipo di router c'è di là.
        for port in [at.port(), at.port().saturating_add(1)] {
            if let Ok(s) = tokio::net::UdpSocket::bind((at.ip(), port)).await {
                udp.push(s);
                cfg.stun.push(format!(":{port}"));
            }
        }
    }
    let cfg2 = cfg.clone();
    let service_http = router(cfg).into_make_service_with_connect_info::<SocketAddr>();
    let service_tls = router(cfg2).into_make_service_with_connect_info::<PeerAddr>();
    tokio::select! {
        r = async {
            match acceptor {
                Some(a) => axum::serve(TlsListener::new(listener, a), service_tls).await,
                None => {
                    let tapped = listener.tap_io(|tcp| tap_tcp(tcp));
                    axum::serve(tapped, service_http).await
                }
            }
        } => r,
        _ = where_am_i(udp) => Ok(()),
        _ = stop => Ok(()),
    }
}

/// Impostazioni TCP per ogni connessione: niente ritardo di Nagle e buffer
/// contenuto, così chi è lento salta fotogrammi invece di vederli tardi.
fn tap_tcp(tcp: &tokio::net::TcpStream) {
    let _ = tcp.set_nodelay(true);
    let s = socket2::SockRef::from(&*tcp);
    let _ = s.set_send_buffer_size(512 * 1024);
    #[cfg(target_os = "linux")]
    let _ = s.set_tcp_notsent_lowat(32 * 1024);
}

/// Accetta connessioni TLS su una `TcpListener`, applicando le stesse
/// impostazioni TCP del percorso HTTP e terminando l'handshake prima di
/// consegnare lo stream ad `axum::serve`.
struct TlsListener {
    inner: TcpListener,
    acceptor: Arc<tokio_rustls::TlsAcceptor>,
}

impl TlsListener {
    fn new(inner: TcpListener, acceptor: Arc<tokio_rustls::TlsAcceptor>) -> Self {
        Self { inner, acceptor }
    }
}

impl axum::serve::Listener for TlsListener {
    type Io = tokio_rustls::server::TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (tcp, addr) = match self.inner.accept().await {
                Ok(pair) => pair,
                Err(_) => continue,
            };
            tap_tcp(&tcp);
            match self.acceptor.accept(tcp).await {
                Ok(tls) => return (tls, addr),
                // Handshake fallito (prova HTTP, scansione, client impaziente):
                // si scarta la connessione e si resta in ascolto, come TcpListener.
                Err(e) => {
                    eprintln!("TLS: handshake scartato da {addr}: {e}");
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// Porta l'indirizzo del peer da `axum::serve` agli handler.
/// Necessario per il listener TLS (axum non lo fornisce per il nostro
/// `TlsListener`); per quello TCP nudo lo fornisce già axum per `SocketAddr`.
#[derive(Clone, Copy, Debug)]
pub struct PeerAddr(pub SocketAddr);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, TlsListener>> for PeerAddr {
    fn connect_info(stream: axum::serve::IncomingStream<'_, TlsListener>) -> Self {
        PeerAddr(*stream.remote_addr())
    }
}

/// Estrattore unico per gli handler WebSocket: accetta l'indirizzo peer
/// sia dal percorso TLS (`PeerAddr`) sia da quello HTTP (`SocketAddr`).
/// In pratica una richiesta usa un solo percorso, quindi un solo valore c'è.
pub struct PeerOrSocket(Option<SocketAddr>);

impl PeerOrSocket {
    fn get(self) -> SocketAddr {
        self.0.expect("manca ConnectInfo: serve() non collegato o percorso sbagliato")
    }
}

impl<S> axum::extract::FromRequestParts<S> for PeerOrSocket
where
    S: Send + Sync,
{
    type Rejection = StatusCode;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        if let Ok(ConnectInfo::<PeerAddr>(a)) = ConnectInfo::<PeerAddr>::from_request_parts(parts, state).await {
            return Ok(Self(Some(a.0)));
        }
        if let Ok(ConnectInfo::<SocketAddr>(a)) = ConnectInfo::<SocketAddr>::from_request_parts(parts, state).await {
            return Ok(Self(Some(a)));
        }
        Err(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

/// Costruisce l'`TlsAcceptor` da certificato e chiave PEM (es. Tailscale:
/// `tailscale cert --cert-file x.crt --key-file x.key nome.ts.net`).
fn tls_acceptor(cert: &std::path::Path, key: &std::path::Path) -> std::io::Result<Arc<tokio_rustls::TlsAcceptor>> {
    use rustls::pki_types::CertificateDer;
    let cert_pem = std::fs::read(cert)?;
    let mut reader = std::io::BufReader::new(cert_pem.as_slice());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| std::io::Error::new(e.kind(), e))?
        .into_iter()
        .map(|c| c.into_owned())
        .collect();
    if certs.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("nessun certificato PEM in {}", cert.display()),
        ));
    }
    let key_pem = std::fs::read(key)?;
    let mut reader = std::io::BufReader::new(key_pem.as_slice());
    // `private_key` restituisce già `PrivateKeyDer<'static>`.
    let key = match rustls_pemfile::private_key(&mut reader) {
        Ok(Some(k)) => k,
        Ok(None) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("nessuna chiave privata PEM in {}", key.display()),
            ))
        }
        Err(e) => return Err(std::io::Error::new(e.kind(), e)),
    };
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cfg = rustls::ServerConfig::builder_with_provider(rustls::crypto::CryptoProvider::get_default().unwrap().clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    Ok(Arc::new(tokio_rustls::TlsAcceptor::from(Arc::new(cfg))))
}

/// Dice a chi chiede da quale indirizzo si vede arrivare.
async fn where_am_i(udp: Vec<tokio::net::UdpSocket>) {
    futures_util::future::join_all(udp.into_iter().map(answer)).await;
    std::future::pending().await
}

async fn answer(udp: tokio::net::UdpSocket) {
    let mut b = [0u8; 1500];
    loop {
        // Un errore riguarda un singolo mittente: si va avanti.
        match udp.recv_from(&mut b).await {
            Ok((n, from)) => {
                if let Some(r) = video::stun::reply(&b[..n], from) {
                    let _ = udp.try_send_to(&r, from);
                }
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
}
