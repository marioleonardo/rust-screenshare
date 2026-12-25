//! Relay: un caster manda il flusso una volta, il relay lo consegna a tutti gli spettatori.
//! È usato sia dal server dedicato sia dentro l'app desktop, per la rete locale.

pub mod client;
mod edge;
mod gate;
pub mod oidc;
mod room;
mod session;
mod team;
mod web;

pub use tokio_tungstenite;

use axum::extract::{connect_info::ConnectInfo, ws::WebSocketUpgrade, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::serve::ListenerExt;
use axum::{routing::get, Router};
use room::Rooms;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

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

pub fn router(cfg: Config) -> Router {
    let team = Arc::new(team::Team::new(&cfg));
    let app = Arc::new(App { cfg, rooms: Rooms::default(), metrics: Metrics::default(), gate: Arc::default(), team });
    Router::new()
        .route("/ws", get(upgrade))
        .route("/team", get(join_team))
        .route("/team/config", get(login))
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

async fn join_team(
    ws: WebSocketUpgrade,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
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
struct As {
    #[serde(default)]
    role: String,
}

async fn upgrade(
    ws: WebSocketUpgrade,
    Query(q): Query<As>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    State(app): State<Arc<App>>,
) -> Response {
    let ip = caller(&app, addr, &headers);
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
pub async fn serve(listener: TcpListener, cfg: Config, stop: impl Future<Output = ()>) -> std::io::Result<()> {
    let listener = listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
        // Un buffer enorme nasconderebbe il ritardo degli spettatori lenti.
        let s = socket2::SockRef::from(&*tcp);
        let _ = s.set_send_buffer_size(512 * 1024);
        // Nel kernel resta poco da spedire: chi è lento salta fotogrammi invece di vederli tardi.
        #[cfg(target_os = "linux")]
        let _ = s.set_tcp_notsent_lowat(32 * 1024);
    });
    let service = router(cfg).into_make_service_with_connect_info::<SocketAddr>();
    tokio::select! {
        r = async { axum::serve(listener, service).await } => r,
        _ = stop => Ok(()),
    }
}
