//! Accesso con Zitadel: si apre il browser, si torna su questo computer (PKCE).
//! Il refresh token sta nel portachiavi del sistema; il resto non è segreto.

use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use video::look::{How, Note, Opening};
use video::team::Login;

const WAIT: Duration = Duration::from_secs(300);
const SERVICE: &str = "condivisione-schermo";

/// Da chi aprire da soli gli schermi.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Auto {
    Never,
    Favorites,
    #[default]
    Everyone,
}

/// Un server del team, con il suo accesso.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Site {
    pub server: String,
    /// Provider OIDC scelto in questa app: l'accesso non va mai altrove, nemmeno se lo dice il server.
    pub issuer: String,
    pub client_id: String,
    pub signed_in: bool,
    /// Casuale: riconosce agente e finestra dello stesso computer.
    pub device: String,
    /// Il codice di recupero è stato messo al sicuro.
    pub code_saved: bool,
    /// Questo computer è stato scollegato da un altro: al prossimo accesso serve riscrivere la password.
    pub fresh: bool,
}

impl Default for Site {
    fn default() -> Self {
        Site {
            server: String::new(),
            issuer: String::new(),
            client_id: String::new(),
            signed_in: false,
            device: new_device(),
            code_saved: false,
            fresh: false,
        }
    }
}

impl Site {
    /// L'accesso di prima qui non vale più: se ne fa uno da capo, con un codice nuovo.
    pub fn unplugged(&mut self) {
        (self.signed_in, self.fresh, self.device) = (false, true, new_device());
    }
}

fn new_device() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// Come si chiama questo computer.
pub fn computer() -> String {
    let n = gethostname::gethostname().to_string_lossy().into_owned();
    n.split('.').next().unwrap_or_default().into()
}

/// Preferenze condivise tra finestra e agente.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Il server che si sta guardando. La 0.3 ne aveva uno solo, scritto così.
    #[serde(flatten)]
    pub site: Site,
    /// Gli altri a cui si resta collegati.
    pub others: Vec<Site>,
    pub auto: Auto,
    pub favorites: Vec<String>,
    pub how: How,
    /// Le room con una regola loro.
    pub rooms: BTreeMap<String, Opening>,
    /// Sentire la voce di chi trasmette appena si apre il suo schermo.
    pub listen: bool,
    /// In due, video senza passare dal server.
    pub direct: bool,
    pub sound: crate::voice::Tuning,
    /// La webcam per le chiamate; None = la prima che c'è.
    pub camera: Option<String>,
    pub look: video::look::Look,
    /// La versione nuova di cui non si vuole più sapere.
    pub skip: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            site: Site::default(),
            others: Vec::new(),
            auto: Auto::default(),
            favorites: Vec::new(),
            how: How::default(),
            rooms: BTreeMap::new(),
            listen: false,
            direct: true,
            sound: Default::default(),
            camera: None,
            look: Default::default(),
            skip: String::new(),
        }
    }
}

/// Cartella delle preferenze; `PROJ_HOME` la sposta, per le prove.
pub fn folder() -> PathBuf {
    std::env::var_os("PROJ_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::config_dir().unwrap_or_default().join("condivisione-schermo"))
}

/// Chat, file e accessi li apre solo chi usa il computer. Su Windows è già così.
pub fn private() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::create_dir_all(folder());
        let _ = std::fs::set_permissions(folder(), std::fs::Permissions::from_mode(0o700));
    }
}

impl Prefs {
    pub fn load() -> Prefs {
        let read = std::fs::read(folder().join("team.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
        read.unwrap_or_else(|| {
            let p = Prefs::default();
            let _ = p.save();
            p
        })
    }

    pub fn save(&self) -> Result<(), String> {
        write("team.json", &serde_json::to_vec_pretty(self).unwrap())
    }

    pub fn sites(&self) -> impl Iterator<Item = &Site> {
        std::iter::once(&self.site).chain(&self.others)
    }

    /// Passa a un altro dei propri server.
    pub fn pick(&mut self, server: &str) {
        if let Some(o) = self.others.iter_mut().find(|o| o.server == server) {
            std::mem::swap(&mut self.site, o);
        }
        self.others.retain(|o| !o.server.is_empty());
    }

    /// Un posto vuoto per un server in più.
    pub fn add(&mut self) {
        if !self.site.server.is_empty() {
            self.others.insert(0, std::mem::take(&mut self.site));
        }
    }

    pub fn site_mut(&mut self, server: &str) -> Option<&mut Site> {
        std::iter::once(&mut self.site).chain(&mut self.others).find(|s| s.server == server)
    }

    /// La regola generale.
    pub fn usual(&self) -> Opening {
        Opening { how: self.how, sound: self.listen }
    }

    /// Come aprire questa trasmissione. La regola della sua room, se c'è, vale più di quella generale.
    pub fn opening(&self, x: &video::team::Share) -> Opening {
        if let Some(o) = x.group.as_ref().and_then(|g| self.rooms.get(g)) {
            return *o;
        }
        let on = match self.auto {
            Auto::Never => false,
            Auto::Favorites => self.favorites.contains(&x.by.tag),
            Auto::Everyone => true,
        };
        if on {
            self.usual()
        } else {
            Opening { how: How::Nothing, ..self.usual() }
        }
    }
}

/// Scrittura completa o niente, leggibile solo dal proprietario.
pub(crate) fn write(name: &str, data: &[u8]) -> Result<(), String> {
    let dir = folder();
    let e = |e: std::io::Error| format!("impossibile salvare le preferenze: {e}");
    std::fs::create_dir_all(&dir).map_err(e)?;
    let tmp = dir.join(format!("{name}.{}", std::process::id()));
    let mut o = File::options();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(&tmp).and_then(|mut f| f.write_all(data)).map_err(e)?;
    std::fs::rename(&tmp, dir.join(name)).map_err(e)
}

/// Il portachiavi, o un file privato dove non c'è (per esempio Linux senza ambiente grafico).
mod secret {
    use super::*;

    /// Dove la 0.3 metteva l'unico accesso che aveva.
    const OLD: &str = "accesso";

    /// Il file di riserva: uno per ogni accesso e per ogni codice di recupero.
    fn file(name: &str) -> PathBuf {
        let short = |c: &str| {
            let h = ring::digest::digest(&ring::digest::SHA256, c.as_bytes());
            h.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let kind = ["codice", "chiave"].into_iter().find(|k| name.split_once(' ').is_some_and(|n| n.0 == *k));
        folder().join(format!("{}-{}", kind.unwrap_or(OLD), short(name)))
    }

    fn entry(server: &str) -> Option<keyring::Entry> {
        if std::env::var_os("PROJ_HOME").is_some() {
            return None;
        }
        keyring::Entry::new(SERVICE, server).ok()
    }

    pub fn get(server: &str) -> Option<String> {
        entry(server)
            .and_then(|e| e.get_password().ok())
            .or_else(|| std::fs::read_to_string(file(server)).ok())
            .or_else(|| old(server))
            .filter(|s| !s.is_empty())
    }

    fn old(server: &str) -> Option<String> {
        let t = std::fs::read_to_string(folder().join(OLD)).ok()?;
        let s: super::Saved = serde_json::from_str(&t).ok()?;
        (s.server == server).then_some(t)
    }

    pub fn set(server: &str, token: &str) -> Result<(), String> {
        if old(server).is_some() {
            let _ = std::fs::remove_file(folder().join(OLD));
        }
        if entry(server).is_some_and(|e| e.set_password(token).is_ok()) {
            let _ = std::fs::remove_file(file(server));
            return Ok(());
        }
        write(&file(server).file_name().unwrap_or_default().to_string_lossy(), token.as_bytes())
    }

    pub fn clear(server: &str) {
        if let Some(e) = entry(server) {
            let _ = e.delete_credential();
        }
        let _ = std::fs::remove_file(file(server));
        if old(server).is_some() {
            let _ = std::fs::remove_file(folder().join(OLD));
        }
    }
}

impl Prefs {
    /// Le notifiche come le vuole chi le legge.
    pub fn hush(&self, notes: Vec<Note>) -> Vec<(String, String)> {
        let dress = |n| self.look.show.dress(n);
        notes.into_iter().map(dress).map(|n| (n.title, n.text)).collect()
    }
}

/// Il codice di recupero di questa persona, se è già su questo computer.
pub fn code(server: &str, tag: &str) -> Option<String> {
    secret::get(&format!("codice {server} {tag}"))
}

pub fn set_code(server: &str, tag: &str, code: Option<&str>) -> Result<(), String> {
    let name = format!("codice {server} {tag}");
    match code {
        Some(c) => secret::set(&name, c),
        None => {
            secret::clear(&name);
            Ok(())
        }
    }
}

/// La chiave per trasmettere su un server, se si è scelto di ricordarla.
pub fn key(server: &str) -> Option<String> {
    secret::get(&format!("chiave {server}"))
}

pub fn set_key(server: &str, key: Option<&str>) -> Result<(), String> {
    let name = format!("chiave {server}");
    match key {
        Some(k) => secret::set(&name, k),
        None => {
            secret::clear(&name);
            Ok(())
        }
    }
}

/// Finestra e agente condividono un refresh token che vale una volta sola: uno alla volta.
fn lock() -> Option<File> {
    let _ = std::fs::create_dir_all(folder());
    let f = File::options().create(true).truncate(false).write(true).open(folder().join("accesso.lock")).ok()?;
    f.lock().ok()?;
    Some(f)
}

#[derive(Clone)]
pub struct Tokens {
    pub id: String,
    pub access: String,
    until: Instant,
}

impl Tokens {
    pub fn fresh(&self) -> bool {
        self.until > Instant::now()
    }
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// Serve rifare l'accesso.
    Login,
    /// Rete o server: si riprova.
    Retry(String),
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    revocation_endpoint: Option<String>,
}

/// Il refresh token con chi l'ha emesso: non va mai mandato ad altri, nemmeno se lo chiede il server.
#[derive(Serialize, Deserialize)]
struct Saved {
    server: String,
    issuer: String,
    client_id: String,
    token: String,
}

fn recall(server: &str) -> Option<Saved> {
    let s: Saved = serde_json::from_str(&secret::get(server)?).ok()?;
    (s.server == server).then_some(s)
}

fn keep(server: &str, login: &Login, token: String) -> Result<(), String> {
    let (issuer, client_id) = (login.issuer.clone(), login.client_id.clone());
    let s = Saved { server: server.into(), issuer, client_id, token };
    secret::set(server, &serde_json::to_string(&s).unwrap())
}

#[derive(Deserialize)]
struct Reply {
    id_token: Option<String>,
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

/// `https://host`, senza percorso. In chiaro solo verso questo computer.
pub fn base(server: &str) -> Result<String, String> {
    let s = server.trim().trim_end_matches('/');
    let s = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    if !relay::oidc::secure(&s) || !s.starts_with("http") {
        return Err("il server del team deve essere HTTPS".into());
    }
    Ok(s)
}

fn plain(e: reqwest::Error) -> String {
    e.without_url().to_string()
}

async fn config(server: &str) -> Result<(reqwest::Client, Login, Discovery), String> {
    let http = relay::oidc::http();
    let r = http.get(format!("{}/team/config", base(server)?)).send().await;
    let r = r.map_err(|e| format!("il server non risponde: {}", plain(e)))?;
    let login: Option<Login> = r.json().await.map_err(|_| "risposta inattesa dal server")?;
    let login = login.ok_or("questo server non ha l'accesso per i team")?;
    if !relay::oidc::secure(&login.issuer) {
        return Err("l'accesso non usa HTTPS".into());
    }
    let url = format!("{}/.well-known/openid-configuration", login.issuer.trim_end_matches('/'));
    let get = async { http.get(url).send().await?.error_for_status()?.json::<Discovery>().await };
    let d = get.await.map_err(|e| format!("il provider di accesso non risponde: {}", plain(e)))?;
    let safe = [&d.authorization_endpoint, &d.token_endpoint].into_iter().all(|u| relay::oidc::secure(u));
    if !safe || d.issuer.trim_end_matches('/') != login.issuer.trim_end_matches('/') {
        return Err("configurazione dell'accesso non valida".into());
    }
    Ok((http, login, d))
}

fn random() -> String {
    BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Apre il browser e aspetta il ritorno. `browse` riceve l'indirizzo da aprire.
/// Provider e client id usati da questo server.
pub async fn ask(server: &str) -> Result<(String, String), String> {
    config(server).await.map(|(_, l, _)| (l.issuer, l.client_id))
}

/// `oidc` è il provider e il client id scelti da chi accede; None = quelli del server.
/// `fresh`: la password va riscritta anche se il browser ricorda l'accesso.
pub async fn sign_in(
    server: &str,
    oidc: Option<(&str, &str)>,
    fresh: bool,
    browse: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let (http, login, d) = config(server).await?;
    if let Some((issuer, id)) = oidc {
        if issuer.trim_end_matches('/') != login.issuer.trim_end_matches('/') {
            return Err(format!("questo server accetta solo accessi da {}", login.issuer));
        }
        if id != login.client_id {
            return Err("questo server si aspetta un altro client id".into());
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    let back = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(|e| e.to_string())?.port());
    let (state, verifier) = (random(), random());
    let proof = BASE64_URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    let mark = if d.authorization_endpoint.contains('?') { '&' } else { '?' };
    browse(&format!(
        "{}{mark}response_type=code&client_id={}&redirect_uri={}&scope={}&state={state}&code_challenge={proof}&code_challenge_method=S256{}",
        d.authorization_endpoint,
        escape(&login.client_id),
        escape(&back),
        escape(&login.scopes),
        if fresh { "&prompt=login" } else { "" },
    ))?;
    let code = tokio::time::timeout(WAIT, callback(&listener, &state)).await;
    let code = code.map_err(|_| "accesso non completato in tempo")??;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &back),
        ("client_id", &login.client_id),
        ("code_verifier", &verifier),
    ];
    let r = http.post(&d.token_endpoint).form(&form).send().await.map_err(plain)?;
    let t: Reply =
        r.error_for_status().map_err(|_| "il provider ha rifiutato l'accesso")?.json().await.map_err(plain)?;
    let refresh = t.refresh_token.ok_or("il provider non dà un refresh token: va abilitato per questa app")?;
    let server = server.to_string();
    let save = move || {
        let _one = lock();
        keep(&server, &login, refresh)
    };
    tokio::task::spawn_blocking(save).await.map_err(|e| e.to_string())?
}

/// Legge il ritorno dal browser, ignorando richieste che non c'entrano.
async fn callback(l: &TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut tcp, _) = l.accept().await.map_err(|e| e.to_string())?;
        let mut buf = vec![0; 8192];
        let read = tokio::time::timeout(Duration::from_secs(3), async {
            let mut n = 0;
            while n < buf.len() && !buf[..n].windows(2).any(|w| w == b"\r\n") {
                match tcp.read(&mut buf[n..]).await {
                    Ok(0) | Err(_) => break,
                    Ok(k) => n += k,
                }
            }
            n
        });
        let n = read.await.unwrap_or(0);
        let line = String::from_utf8_lossy(&buf[..n]);
        let path = line.split(' ').nth(1).unwrap_or("");
        let query = path.strip_prefix("/callback?").unwrap_or("");
        let get = |k: &str| {
            let v = query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('='))?;
            Some(relay::client::percent_decode(v))
        };
        let ours = get("state").as_deref() == Some(state);
        let result = match (get("code"), get("error")) {
            (Some(c), _) if ours => Some(Ok(c)),
            (_, Some(_)) if ours => Some(Err("accesso annullato".to_string())),
            _ => None,
        };
        let (status, text) = match &result {
            Some(Ok(_)) => ("200 OK", "Accesso riuscito. Puoi chiudere questa pagina e tornare all'app."),
            Some(Err(_)) => ("200 OK", "Accesso annullato. Puoi chiudere questa pagina."),
            None => ("404 Not Found", "Pagina non trovata."),
        };
        let page = format!("<!doctype html><meta charset=utf-8><title>Rustrovo</title><p>{text}");
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
            page.len()
        );
        let _ = tcp.write_all((head + &page).as_bytes()).await;
        let _ = tcp.shutdown().await;
        if let Some(r) = result {
            return r;
        }
    }
}

/// Accesso valido a partire da quello salvato, senza aprire il browser.
pub async fn refresh(server: &str) -> Result<Tokens, Failure> {
    let (http, login, d) = config(server).await.map_err(Failure::Retry)?;
    let one = tokio::task::spawn_blocking(lock).await.ok().flatten();
    let s = server.to_string();
    let old = tokio::task::spawn_blocking(move || recall(&s)).await.ok().flatten().ok_or(Failure::Login)?;
    if (&old.issuer, &old.client_id) != (&login.issuer, &login.client_id) {
        return Err(Failure::Login);
    }
    // Niente "scope": Zitadel rifiuta i suoi al rinnovo, e senza valgono quelli dell'accesso.
    let form = [("grant_type", "refresh_token"), ("refresh_token", &old.token), ("client_id", &login.client_id)];
    let r = http.post(&d.token_endpoint).form(&form).send().await.map_err(|e| Failure::Retry(plain(e)))?;
    if matches!(r.status().as_u16(), 400 | 401) {
        return Err(Failure::Login);
    }
    let r = async { r.error_for_status()?.json::<Reply>().await };
    let t = r.await.map_err(|e| Failure::Retry(plain(e)))?;
    if let Some(new) = t.refresh_token {
        let s = server.to_string();
        let _ = tokio::task::spawn_blocking(move || keep(&s, &login, new)).await;
    }
    drop(one);
    let id = t.id_token.ok_or(Failure::Login)?;
    let secs = t.expires_in.unwrap_or(300);
    // Un po' prima della scadenza vera.
    let until = Instant::now() + Duration::from_secs(secs.saturating_sub(60).max(secs / 2));
    Ok(Tokens { id, access: t.access_token, until })
}

/// Dimentica l'accesso qui e, se la rete c'è, lo annulla anche in Zitadel.
pub fn sign_out(server: &str) {
    let one = lock();
    let old = recall(server);
    secret::clear(server);
    crate::chat::Known::forget(server);
    drop(one);
    let Some(old) = old else { return };
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        rt.block_on(async {
            let Ok((http, login, d)) = config(&old.server).await else { return };
            let to = d.revocation_endpoint.filter(|u| relay::oidc::secure(u) && login.issuer == old.issuer);
            if let Some(to) = to {
                let form = [("token", &old.token), ("client_id", &old.client_id)];
                let _ = http.post(to).form(&form).send().await;
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_preferenze_della_0_3_diventano_il_primo_server() {
        let old =
            r#"{"server":"https://a.example.com","signed_in":true,"device":"d1","favorites":["x"],"listen":false}"#;
        let mut p: Prefs = serde_json::from_str(old).unwrap();
        assert_eq!((p.site.server.as_str(), p.site.device.as_str(), p.listen), ("https://a.example.com", "d1", false));
        p.add();
        p.site.server = "https://b.example.com".into();
        assert_ne!(p.site.device, "d1");
        let mut p: Prefs = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(p.sites().count(), 2);
        p.pick("https://a.example.com");
        assert_eq!((p.site.device.as_str(), p.others[0].server.as_str()), ("d1", "https://b.example.com"));
        // Un server cominciato ad aggiungere e lasciato lì non resta.
        p.add();
        p.pick("https://b.example.com");
        assert_eq!(p.sites().count(), 2);
        p.site_mut("https://a.example.com").unwrap().unplugged();
        assert!(p.others[0].fresh && !p.others[0].signed_in && p.others[0].device != "d1");
    }

    #[test]
    fn la_chiave_si_ricorda_e_si_dimentica() {
        let dir = std::env::temp_dir().join(format!("rustrovo-chiave-{}", std::process::id()));
        // Solo questa prova, nel programma delle prove interne, sposta la cartella.
        std::env::set_var("PROJ_HOME", &dir);
        assert_eq!(key("https://a.example.com"), None);
        set_key("https://a.example.com", Some("segreta")).unwrap();
        assert_eq!(key("https://a.example.com").as_deref(), Some("segreta"));
        assert_eq!((key("https://b.example.com"), secret::get("https://a.example.com")), (None, None));
        set_key("https://a.example.com", None).unwrap();
        assert_eq!(key("https://a.example.com"), None);
        std::env::remove_var("PROJ_HOME");
        let _ = std::fs::remove_dir_all(dir);
    }
}
