//! Verifica dell'accesso con un server OIDC qualsiasi; senza altre indicazioni, Zitadel.
//!
//! L'ID token dice che l'accesso è stato fatto per questa app (firma, emittente, destinatario);
//! l'access token serve a chiedere nome, organizzazione e ruoli aggiornati.

use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine};
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::OnceCell;

const ROLES: &str = "urn:zitadel:iam:org:project:roles";
const ORG: &str = "urn:zitadel:iam:user:resourceowner:id";
const ORG_NAME: &str = "urn:zitadel:iam:user:resourceowner:name";
/// Differenza tollerata tra gli orologi.
const SKEW: u64 = 60;

#[derive(Clone, Debug)]
pub struct Oidc {
    pub issuer: String,
    /// App nativa, per il programma desktop.
    pub client_id: String,
    /// App per il browser; di solito diversa da quella nativa.
    pub web_client_id: String,
    /// Se presente, entra solo chi ha questo ruolo.
    pub role: Option<String>,
    /// Dove leggere i ruoli o i gruppi, se non è Zitadel.
    pub role_claim: Option<String>,
    /// Campo che distingue un team dall'altro, se non è Zitadel. `*`: tutti nello stesso.
    pub team_claim: Option<String>,
    pub scopes: Option<String>,
    /// Ruolo di chi gestisce le persone della sua organizzazione.
    pub admin: String,
    /// Ruolo di chi crea ed elimina le organizzazioni.
    pub owner: String,
}

/// Quanto può gestire una persona.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    #[default]
    Member,
    Admin,
    Owner,
}

impl Default for Oidc {
    fn default() -> Self {
        Oidc {
            issuer: String::new(),
            client_id: String::new(),
            web_client_id: String::new(),
            role: None,
            role_claim: None,
            team_claim: None,
            scopes: None,
            admin: "admin".into(),
            owner: "owner".into(),
        }
    }
}

/// Un ruolo può arrivare da solo, in un elenco o come chiave, secondo il provider.
fn has(roles: &Value, role: &str) -> bool {
    match roles {
        Value::String(s) => s.split_whitespace().any(|r| r == role),
        Value::Array(a) => a.iter().any(|r| r.as_str().is_some_and(|r| r.trim_start_matches('/') == role)),
        Value::Object(o) => o.contains_key(role),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub sub: String,
    pub name: String,
    /// Persone di organizzazioni diverse non si vedono.
    pub org: String,
    pub org_name: String,
    /// Dove scrivergli, se l'accesso lo dice.
    pub email: Option<String>,
    /// Secondi Unix.
    pub expires: u64,
    /// Quando ha scritto la password, in secondi Unix. Resta uguale a ogni rinnovo; 0 se il provider non lo dice.
    pub since: u64,
    pub rank: Rank,
}

pub enum Denied {
    /// Accesso scaduto o non valido: serve rifarlo.
    Login(String),
    /// Accesso valido, ma questa persona non può entrare.
    Role(String),
    /// Zitadel non risponde: si può riprovare.
    Unavailable(String),
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
    userinfo_endpoint: String,
}

#[derive(Clone, Deserialize)]
struct Key {
    kty: String,
    kid: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    n: Option<String>,
    e: Option<String>,
    crv: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
}

pub struct Verifier {
    cfg: Oidc,
    http: reqwest::Client,
    discovery: OnceCell<Discovery>,
    keys: Mutex<(Vec<Key>, Option<Instant>)>,
}

/// HTTPS ovunque; in chiaro solo verso questo computer.
pub fn secure(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let bare = if let Some(h) = host.strip_prefix('[') {
        h.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    let local = bare == "localhost" || bare.parse::<std::net::IpAddr>().is_ok_and(|i| i.is_loopback());
    !host.contains('@') && (matches!(scheme, "https" | "wss") || matches!(scheme, "http" | "ws") && local)
}

pub fn http() -> reqwest::Client {
    crate::client::tls();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("client HTTP")
}

fn b64(s: &str) -> Option<Vec<u8>> {
    BASE64_URL_SAFE_NO_PAD.decode(s).ok()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Key {
    /// L'algoritmo deve corrispondere al tipo di chiave: il token non può sceglierne uno più debole.
    fn check(&self, alg: &str, message: &[u8], sig: &[u8]) -> bool {
        let get = |v: &Option<String>| v.as_deref().and_then(b64).unwrap_or_default();
        let raw = |a: &'static dyn signature::VerificationAlgorithm, key: Vec<u8>| {
            UnparsedPublicKey::new(a, key).verify(message, sig).is_ok()
        };
        let point = || [vec![4], get(&self.x), get(&self.y)].concat();
        match (self.kty.as_str(), alg, self.crv.as_deref()) {
            ("RSA", "RS256" | "RS384" | "RS512", _) => {
                let a = match alg {
                    "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
                    "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
                    _ => &signature::RSA_PKCS1_2048_8192_SHA512,
                };
                RsaPublicKeyComponents { n: get(&self.n), e: get(&self.e) }.verify(a, message, sig).is_ok()
            }
            ("EC", "ES256", Some("P-256")) => raw(&signature::ECDSA_P256_SHA256_FIXED, point()),
            ("EC", "ES384", Some("P-384")) => raw(&signature::ECDSA_P384_SHA384_FIXED, point()),
            ("OKP", "EdDSA", Some("Ed25519")) => raw(&signature::ED25519, get(&self.x)),
            _ => false,
        }
    }
}

impl Verifier {
    pub fn new(cfg: Oidc) -> Self {
        Self { cfg, http: http(), discovery: OnceCell::new(), keys: Mutex::default() }
    }

    pub fn config(&self) -> &Oidc {
        &self.cfg
    }

    async fn discovery(&self) -> Result<&Discovery, Denied> {
        let down = |e: String| Denied::Unavailable(format!("accesso non raggiungibile: {e}"));
        self.discovery
            .get_or_try_init(|| async {
                let url = format!("{}/.well-known/openid-configuration", self.cfg.issuer.trim_end_matches('/'));
                let get = self.http.get(url).send().await.and_then(|r| r.error_for_status());
                let d: Discovery = get.map_err(|e| down(plain(e)))?.json().await.map_err(|e| down(plain(e)))?;
                if d.issuer.trim_end_matches('/') != self.cfg.issuer.trim_end_matches('/') {
                    return Err(down("l'emittente non corrisponde".into()));
                }
                if !secure(&d.jwks_uri) || !secure(&d.userinfo_endpoint) {
                    return Err(down("indirizzi senza HTTPS".into()));
                }
                Ok(d)
            })
            .await
    }

    /// Le chiavi si riscaricano solo se ne arriva una nuova, e non più di una volta ogni 10 secondi.
    async fn key(&self, kid: Option<&str>, uri: &str) -> Result<Vec<Key>, Denied> {
        let pick = |all: &[Key]| {
            let fits = |k: &&Key| (kid.is_none() || k.kid.as_deref() == kid) && k.usage.as_deref() != Some("enc");
            all.iter().filter(fits).cloned().collect::<Vec<_>>()
        };
        {
            let mut k = self.keys.lock().unwrap();
            let found = pick(&k.0);
            let recent = k.1.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
            if recent && k.0.is_empty() {
                return Err(Denied::Unavailable("chiavi in arrivo".into()));
            }
            if recent || !found.is_empty() {
                return Ok(found);
            }
            k.1 = Some(Instant::now());
        }
        #[derive(Deserialize)]
        struct Keys {
            keys: Vec<Value>,
        }
        let fetch = async { self.http.get(uri).send().await?.error_for_status()?.json::<Keys>().await };
        let all = match fetch.await {
            Ok(k) => k.keys.into_iter().filter_map(|k| serde_json::from_value(k).ok()).collect::<Vec<Key>>(),
            Err(e) => {
                self.keys.lock().unwrap().1 = None;
                return Err(Denied::Unavailable(plain(e)));
            }
        };
        let found = pick(&all);
        self.keys.lock().unwrap().0 = all;
        Ok(found)
    }

    pub async fn check(&self, id_token: &str, access_token: &str) -> Result<User, Denied> {
        let (sub, expires, since) = self.id_token(id_token).await?;
        Ok(User { since, ..self.user(&sub, expires, access_token).await? })
    }

    async fn id_token(&self, token: &str) -> Result<(String, u64, u64), Denied> {
        let bad = |m: &str| Denied::Login(format!("accesso non valido: {m}"));
        let parts: Vec<&str> = token.split('.').collect();
        let [head, body, sig] = parts[..] else { return Err(bad("formato")) };
        let decoded = (|| {
            let h: Header = serde_json::from_slice(&b64(head)?).ok()?;
            Some((h, serde_json::from_slice::<Value>(&b64(body)?).ok()?, b64(sig)?))
        })();
        let Some((h, claims, sig)) = decoded else { return Err(bad("formato")) };
        let d = self.discovery().await?;
        let signed = &token.as_bytes()[..head.len() + 1 + body.len()];
        let keys = self.key(h.kid.as_deref(), &d.jwks_uri).await?;
        if !keys.iter().any(|k| k.check(&h.alg, signed, &sig)) {
            return Err(bad("firma"));
        }
        if claims["iss"].as_str() != Some(&d.issuer) {
            return Err(bad("emittente"));
        }
        let ours = |v: &Value| v.as_str().is_some_and(|a| a == self.cfg.client_id || a == self.cfg.web_client_id);
        let aud = &claims["aud"];
        let azp = &claims["azp"];
        if !(ours(aud) || aud.as_array().is_some_and(|a| a.iter().any(ours))) || !(azp.is_null() || ours(azp)) {
            return Err(bad("fatto per un'altra app"));
        }
        let expires = claims["exp"].as_f64().unwrap_or(0.0) as u64;
        if expires + SKEW <= now() {
            return Err(bad("scaduto"));
        }
        if claims["nbf"].as_f64().is_some_and(|n| n as u64 > now() + SKEW) {
            return Err(bad("non ancora valido"));
        }
        let sub = claims["sub"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| bad("senza utente"))?;
        Ok((sub.into(), expires, claims["auth_time"].as_f64().unwrap_or(0.0) as u64))
    }

    /// Ripetuto ogni tanto: chi viene disattivato in Zitadel esce anche da qui.
    pub async fn user(&self, sub: &str, expires: u64, access_token: &str) -> Result<User, Denied> {
        let d = self.discovery().await?;
        let r = self.http.get(&d.userinfo_endpoint).bearer_auth(access_token).send().await;
        let r = r.map_err(|e| Denied::Unavailable(plain(e)))?;
        if matches!(r.status().as_u16(), 400 | 401 | 403) {
            return Err(Denied::Login("accesso scaduto o revocato".into()));
        }
        let info = async { r.error_for_status()?.json::<Value>().await };
        let info = info.await.map_err(|e| Denied::Unavailable(plain(e)))?;
        if info["sub"].as_str() != Some(sub) {
            return Err(Denied::Login("accesso non valido: utente diverso".into()));
        }
        if let Some(role) = &self.cfg.role {
            if !has(&info[self.cfg.role_claim.as_deref().unwrap_or(ROLES)], role) {
                return Err(Denied::Role(format!("ti manca il ruolo \"{role}\": chiedilo a chi gestisce gli accessi")));
            }
        }
        let text = |k: &str| info[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        // Senza, persone di aziende diverse finirebbero nello stesso team.
        let org = match self.cfg.team_claim.as_deref() {
            Some("*") => Some("*"),
            c => text(c.unwrap_or(ORG)),
        };
        let org = org.ok_or_else(|| Denied::Role("l'accesso non dice di che team sei: vedi OIDC_TEAM_CLAIM".into()))?;
        // Un ruolo avuto in un'altra organizzazione non vale nella propria.
        let holds = |role: &str| info[ROLES][role].get(org).is_some();
        let rank = match (holds(&self.cfg.owner), holds(&self.cfg.admin)) {
            (true, _) => Rank::Owner,
            (_, true) => Rank::Admin,
            _ => Rank::Member,
        };
        let name = text("name").or(text("preferred_username")).unwrap_or("Senza nome");
        Ok(User {
            sub: sub.into(),
            name: name.chars().filter(|c| !c.is_control()).take(80).collect(),
            org: org.into(),
            org_name: text(ORG_NAME).unwrap_or_default().chars().take(80).collect(),
            // Un indirizzo non verificato potrebbe essere di qualcun altro.
            email: text("email").filter(|e| info["email_verified"] == true && crate::mail::valid(e)).map(String::from),
            expires,
            since: 0,
            rank,
        })
    }
}

/// Errore senza l'indirizzo, che potrebbe finire davanti a chiunque.
fn plain(e: reqwest::Error) -> String {
    e.without_url().to_string()
}
