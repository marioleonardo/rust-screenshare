//! Relay: un caster manda il flusso una volta, il relay lo consegna a tutti gli spettatori.
//! È usato sia dal server dedicato sia dentro l'app desktop, per la rete locale.

pub mod admin;
mod apps;
pub mod client;
mod edge;
mod files;
mod gate;
mod mail;
pub mod oidc;
mod past;
mod post;
mod push;
mod room;
mod session;
mod team;
pub mod tls;
mod web;

pub use tokio_tungstenite;

use axum::extract::{
    connect_info::{ConnectInfo, Connected},
    ws::WebSocketUpgrade,
    Query, State,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::serve::{IncomingStream, Listener};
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

/// Un S3 compatibile, come RustFS.
#[derive(Clone, Debug)]
pub struct S3 {
    pub endpoint: String,
    pub bucket: String,
    pub region: String,
    pub key: Secret,
    pub secret: Secret,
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
    /// Per gestire persone e organizzazioni da dentro il programma.
    pub zitadel: Option<admin::Zitadel>,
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
    /// Conservare i messaggi sul server: vietato, a scelta di ognuno, sempre.
    pub history: video::chat::Rule,
    /// Per quanti giorni.
    pub days: u32,
    /// Dove metterli al posto di `data`.
    pub s3: Option<S3>,
    /// Cifratura completa delle conversazioni: vietata, a scelta, obbligatoria.
    pub encryption: video::chat::Rule,
    /// Dal link di una riunione si entra senza account.
    pub guests: bool,
    /// Quanto dura un minuto per gli avvisi: le prove lo accorciano.
    pub minute: Duration,
    /// Dove stanno i file di una release da offrire a chi usa l'app. Senza, `app` dentro `data`.
    pub apps: Option<std::path::PathBuf>,
    /// Indirizzo pubblico di questo server, se può collegarsi ad altre aziende. Serve anche `data`.
    pub federation: Option<String>,
    /// Le altre aziende possono stare anche in rete privata o senza HTTPS: per una VPN, e per le prove.
    pub federation_private: bool,
    /// Un altro servizio per gli avvisi a pagina chiusa, oltre a quelli dei browser: serve alle prove.
    pub push: Option<String>,
    /// Senza, HTTP in chiaro.
    pub tls: Option<tls::Files>,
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
            zitadel: None,
            recheck: Duration::from_secs(600),
            linger: Duration::from_secs(120),
            direct: false,
            stun: Vec::new(),
            data: None,
            amqp: None,
            smtp: None,
            max_file: 100 << 20,
            history: Default::default(),
            days: 90,
            s3: None,
            encryption: Default::default(),
            guests: false,
            minute: Duration::from_secs(60),
            apps: None,
            federation: None,
            federation_private: false,
            push: None,
            tls: None,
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

fn router(cfg: Config, team: Arc<team::Team>) -> Router {
    let app = Arc::new(App { cfg, rooms: Rooms::default(), metrics: Metrics::default(), gate: Arc::default(), team });
    Router::new()
        .route("/ws", get(upgrade))
        .route("/team", get(join_team))
        .route("/team/config", get(login))
        .route("/team/file", post(upload).layer(DefaultBodyLimit::disable()))
        .route("/team/file/{id}", get(download))
        .route("/federation", get(team::fed::card).post(team::fed::hear))
        .route("/federation/file/{id}", post(team::fed::file).layer(DefaultBodyLimit::disable()))
        .route("/federation/call/{id}", get(team::away::call))
        .route("/federation/video/{id}", get(team::away::video))
        .route("/away/{ticket}/team", get(team::away::team))
        .route("/away/{ticket}/ws", get(team::away::screen))
        .route("/app", get(apps::page))
        .route("/app/{name}", get(apps::file))
        .route("/health", get(health))
        .route("/metrics", get(metrics))
        .fallback(web::file)
        .with_state(app)
}

async fn health(State(app): State<Arc<App>>) -> Response {
    if app.team.well() {
        "ok".into_response()
    } else {
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

/// L'indirizzo di chi chiama, ridotto alla sua rete se è IPv6.
fn caller(app: &App, addr: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let last = || headers.get_all("x-forwarded-for").iter().next_back()?.to_str().ok()?.rsplit(',').next();
    let forwarded = || address(last()?);
    gate::network(if app.cfg.trust_proxy { forwarded() } else { None }.unwrap_or(addr.ip()))
}

/// IIS ci mette anche la porta.
fn address(text: &str) -> Option<IpAddr> {
    let t = text.trim();
    t.parse().ok().or_else(|| Some(t.parse::<SocketAddr>().ok()?.ip()))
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
    let fresh = match by.iter().find_map(|b| app.team.files.find(&id, b)) {
        Some((path, size)) => {
            let f = tokio::fs::File::open(path).await.ok();
            f.map(|f| (size, Body::from_stream(tokio_util::io::ReaderStream::new(f))))
        }
        None => None,
    };
    let found = match fresh {
        Some(f) => Some(f),
        None => app.team.kept_file(pass(&headers), &id).await,
    };
    let Some((size, body)) = found else { return StatusCode::NOT_FOUND.into_response() };
    let head = [
        ("content-type", "application/octet-stream".to_string()),
        ("content-length", size.to_string()),
        // Mai aperto dal browser come se fosse una pagina di questo sito.
        ("content-disposition", "attachment".into()),
        ("x-content-type-options", "nosniff".into()),
        ("cache-control", "no-store".into()),
    ];
    (head, body).into_response()
}

async fn join_team(
    ws: WebSocketUpgrade,
    ConnectInfo(Peer(addr)): ConnectInfo<Peer>,
    headers: HeaderMap,
    State(app): State<Arc<App>>,
) -> Response {
    let Some(verifier) = app.team.verifier.clone() else { return StatusCode::NOT_FOUND.into_response() };
    let Some(pass) = app.gate.enter(caller(&app, addr, &headers), false) else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.max_message_size(video::team::MAX_TEXT)
        .max_frame_size(video::team::MAX_TEXT)
        .on_upgrade(move |socket| team::run(app.team.clone(), verifier, socket, pass))
}

#[derive(serde::Deserialize)]
pub(crate) struct As {
    #[serde(default)]
    pub role: String,
}

async fn upgrade(
    ws: WebSocketUpgrade,
    Query(q): Query<As>,
    ConnectInfo(Peer(addr)): ConnectInfo<Peer>,
    headers: HeaderMap,
    State(app): State<Arc<App>>,
) -> Response {
    let ip = caller(&app, addr, &headers);
    // Solo chi trasmette manda messaggi grandi.
    let publisher = q.role == "publisher";
    let Some(pass) = app.gate.enter(ip, publisher) else { return StatusCode::TOO_MANY_REQUESTS.into_response() };
    screen(ws, app, ip, publisher, pass)
}

pub(crate) fn screen(ws: WebSocketUpgrade, app: Arc<App>, ip: IpAddr, publisher: bool, pass: gate::Pass) -> Response {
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

/// L'indirizzo di chi si collega, con o senza TLS.
#[derive(Clone, Copy)]
struct Peer(SocketAddr);

impl Connected<IncomingStream<'_, Tuned>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Tuned>) -> Self {
        Peer(*stream.remote_addr())
    }
}

impl Connected<IncomingStream<'_, tls::Tls<Tuned>>> for Peer {
    fn connect_info(stream: IncomingStream<'_, tls::Tls<Tuned>>) -> Self {
        Peer(*stream.remote_addr())
    }
}

/// Connessioni regolate per il video: subito in viaggio, e poca coda.
struct Tuned(TcpListener);

impl Listener for Tuned {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        // Quello di axum: sugli errori aspetta e riprova.
        let (tcp, addr) = Listener::accept(&mut self.0).await;
        let _ = tcp.set_nodelay(true);
        // Un buffer enorme nasconderebbe il ritardo degli spettatori lenti.
        let s = socket2::SockRef::from(&tcp);
        let _ = s.set_send_buffer_size(512 * 1024);
        // Nel kernel resta poco da spedire: chi è lento salta fotogrammi invece di vederli tardi.
        #[cfg(target_os = "linux")]
        let _ = s.set_tcp_notsent_lowat(32 * 1024);
        (tcp, addr)
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.0.local_addr()
    }
}

/// Serve finché `stop` non termina; al ritorno la porta è di nuovo libera.
pub async fn serve(listener: TcpListener, cfg: Config, stop: impl Future<Output = ()>) -> std::io::Result<()> {
    let at = listener.local_addr()?;
    let listener = Tuned(listener);
    let mut cfg = cfg;
    let mut udp = Vec::new();
    if cfg.direct && cfg.stun.is_empty() {
        // Con due porte si capisce anche che tipo di router c'è di là.
        for port in [at.port(), at.port().saturating_add(1)] {
            match tokio::net::UdpSocket::bind((at.ip(), port)).await {
                Ok(s) => {
                    udp.push(s);
                    cfg.stun.push(format!(":{port}"));
                }
                Err(e) => eprintln!("Porta UDP {port} non disponibile: {e}"),
            }
        }
    }
    let files = cfg.tls.take();
    let team = Arc::new(team::Team::new(&cfg));
    let chores = tokio::spawn(team::chores(team.clone()));
    let fed = tokio::spawn(team.clone().federate());
    let service = router(cfg, team.clone()).into_make_service_with_connect_info::<Peer>();
    let serve = async {
        match files {
            Some(files) => axum::serve(tls::Tls::new(listener, files)?, service).await,
            None => axum::serve(listener, service).await,
        }
    };
    let r = tokio::select! {
        r = serve => r,
        _ = where_am_i(udp) => Ok(()),
        _ = stop => Ok(()),
    };
    chores.abort();
    fed.abort();
    team.close().await;
    r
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

#[cfg(test)]
mod tests {
    #[test]
    fn legge_l_indirizzo_anche_con_la_porta() {
        let read = |t| super::address(t).map(|a| a.to_string());
        assert_eq!(read(" 203.0.113.7").as_deref(), Some("203.0.113.7"));
        assert_eq!(read("203.0.113.7:50123").as_deref(), Some("203.0.113.7"));
        assert_eq!(read("2001:db8::1").as_deref(), Some("2001:db8::1"));
        assert_eq!(read("[2001:db8::1]:50123").as_deref(), Some("2001:db8::1"));
        assert_eq!(read("boh"), None);
    }
}
