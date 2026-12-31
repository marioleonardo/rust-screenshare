//! Collegamento a un relay, per app desktop, relay in cascata e test.

use futures_util::{SinkExt, StreamExt};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use video::proto::{Msg, Role, MAX_MESSAGE, VERSION};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Accetta `host`, `host:porta`, `http(s)://…` e `ws(s)://…`.
pub fn ws_url(address: &str) -> String {
    let a = address.trim().trim_end_matches('/').trim_end_matches("/ws");
    let (scheme, host) = a.split_once("://").unwrap_or(("", a));
    let scheme = if matches!(scheme, "https" | "wss") { "wss" } else { "ws" };
    // Senza schema né porta si intende un caster in rete locale.
    let bare = !a.contains("://") && !host.rsplit(']').next().unwrap_or("").contains(':');
    format!("{scheme}://{host}{}/ws", if bare { ":7878" } else { "" })
}

/// Il relay si fa sentire ogni 10 secondi: oltre questo silenzio il collegamento è morto.
pub const SILENCE: Duration = Duration::from_secs(30);

/// Certificati verificati con l'archivio del sistema, quindi valgono anche quelli aziendali.
/// Con `ring`: aws-lc complica la compilazione su Windows.
#[allow(deprecated)]
pub fn tls() -> Arc<rustls::ClientConfig> {
    static TLS: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let make = || {
        use rustls_platform_verifier::BuilderVerifierExt;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let cfg = rustls::ClientConfig::builder().with_platform_verifier().expect("certificati di sistema");
        Arc::new(cfg.with_no_client_auth())
    };
    TLS.get_or_init(make).clone()
}

/// Apre il WebSocket, senza ancora presentarsi.
pub async fn dial(url: &str, max: usize) -> Result<Socket, String> {
    let cfg = WebSocketConfig::default().max_message_size(Some(max)).max_frame_size(Some(max));
    let tls = Some(Connector::Rustls(tls()));
    let open = tokio_tungstenite::connect_async_tls_with_config(url, Some(cfg), true, tls);
    let (ws, _) = timeout(Duration::from_secs(8), open)
        .await
        .map_err(|_| "il server non risponde")?
        .map_err(|e| format!("connessione non riuscita: {e}"))?;
    Ok(ws)
}

pub async fn connect(address: &str, role: Role, room: &str, pin: &str, key: &str) -> Result<Socket, String> {
    let (room, pin, key) = (room.into(), pin.into(), key.into());
    open(address, &Msg::Hello { version: VERSION, role, room, pin, key, owner: String::new(), web: false }).await
}

pub async fn open(address: &str, hello: &Msg) -> Result<Socket, String> {
    let publisher = matches!(hello, Msg::Hello { role: Role::Publisher, .. });
    let url = ws_url(address) + if publisher { "?role=publisher" } else { "" };
    let mut ws = dial(&url, MAX_MESSAGE).await?;
    ws.send(Message::text(hello.json())).await.map_err(|e| e.to_string())?;
    // Un PIN errato viene rifiutato subito; un relay in cascata può metterci di più.
    let reply = timeout(Duration::from_secs(12), ws.next()).await.map_err(|_| "il server non risponde")?;
    match reply {
        Some(Ok(Message::Text(t))) => match Msg::parse(&t)? {
            Msg::Welcome => Ok(ws),
            Msg::Error { message } => Err(message),
            _ => Err("risposta inattesa dal server".into()),
        },
        _ => Err("il server ha chiuso la connessione".into()),
    }
}

/// Pagina da aprire nel browser per guardare. Il PIN sta dopo `#`, quindi non arriva al server.
pub fn page_url(address: &str, room: &str, pin: &str) -> String {
    let pin: String = pin
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("{}#stanza={room}&pin={pin}", site_url(address))
}

/// La pagina di un server.
pub fn site_url(address: &str) -> String {
    format!("http{}/", ws_url(address).trim_start_matches("ws").trim_end_matches("/ws"))
}

/// Inverso della codifica usata nei link; quello che non è codificato resta com'è.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match hex.filter(|_| b[i] == b'%') {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
