//! Zitadel finto, solo per le prove: stessi indirizzi e stessi dati, nessuna password.
//! Le persone si scelgono con `login_hint` (vedi `PEOPLE`) o dalla pagina di accesso.

pub mod zitadel;

use axum::extract::{Form, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{routing::any, routing::get, routing::post, Json, Router};
use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine};
use rsa::pkcs1v15::SigningKey;
use rsa::sha2::{Digest, Sha256};
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;

/// Identificativo, nome, organizzazione, ruolo.
pub const PEOPLE: [(&str, &str, &str, &str); 6] = [
    ("anna", "Anna Prova", "org-1", "schermo"),
    ("bruno", "Bruno Prova", "org-1", "schermo"),
    ("carla", "Carla Prova", "org-1", "altro"),
    ("elena", "Elena Prova", "org-1", "schermo"),
    ("dario", "Dario Prova", "org-2", "schermo"),
    ("fabio", "Fabio Prova", "org-2", "schermo"),
];

type Map = HashMap<String, String>;

pub struct Fake {
    pub issuer: String,
    key: SigningKey<Sha256>,
    n: String,
    e: String,
    codes: Mutex<HashMap<String, (String, Map)>>,
    refresh: Mutex<HashMap<String, (String, String, u64)>>,
    /// Quanti accessi: ognuno ha un momento diverso.
    logins: std::sync::atomic::AtomicU64,
    access: Mutex<HashMap<String, String>>,
    pub store: Mutex<zitadel::Store>,
    /// Durata degli accessi, in secondi.
    pub ttl: Mutex<u64>,
}

fn b64(b: impl AsRef<[u8]>) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(b)
}

fn random() -> String {
    format!("{:032x}", rand::random::<u128>())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

impl Fake {
    pub async fn start(port: u16) -> Arc<Fake> {
        let l = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let issuer = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let key = rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
        let fake = Arc::new(Fake {
            issuer,
            n: b64(key.n().to_bytes_be()),
            e: b64(key.e().to_bytes_be()),
            key: SigningKey::new(key),
            codes: Mutex::default(),
            refresh: Mutex::default(),
            logins: Default::default(),
            access: Mutex::default(),
            store: Mutex::default(),
            ttl: Mutex::new(3600),
        });
        let app = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/keys", get(keys))
            .route("/authorize", get(authorize))
            .route("/token", post(token).options(preflight))
            .route("/revoke", post(forget))
            .route("/userinfo", get(userinfo))
            .fallback_service(Router::new().route("/{*path}", any(zitadel::api)).with_state(fake.clone()))
            .with_state(fake.clone());
        tokio::spawn(async move { axum::serve(l, app).await });
        fake
    }

    pub fn sign(&self, header: Value, claims: Value) -> String {
        let text = format!("{}.{}", b64(header.to_string()), b64(claims.to_string()));
        let sig = self.key.sign(text.as_bytes()).to_bytes();
        format!("{text}.{}", b64(sig))
    }

    pub fn claims(&self, who: &str, client: &str) -> Value {
        let ttl = *self.ttl.lock().unwrap();
        json!({ "iss": self.issuer, "sub": who, "aud": [client], "azp": client, "iat": now(), "exp": now() + ttl })
    }

    /// ID token e access token, senza passare dal browser.
    pub fn login(&self, who: &str, client: &str) -> (String, String) {
        self.login_at(who, client, self.moment())
    }

    fn moment(&self) -> u64 {
        now() - 100_000 + self.logins.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Come il rinnovo di un accesso fatto in quel momento.
    pub fn login_at(&self, who: &str, client: &str, since: u64) -> (String, String) {
        let access = random();
        self.access.lock().unwrap().insert(access.clone(), who.into());
        let mut claims = self.claims(who, client);
        claims["auth_time"] = since.into();
        (self.sign(json!({ "alg": "RS256", "kid": "k1", "typ": "JWT" }), claims), access)
    }

    /// Come disattivare la persona in Zitadel.
    pub fn revoke(&self, who: &str) {
        self.access.lock().unwrap().retain(|_, w| w != who);
        self.refresh.lock().unwrap().retain(|_, (w, ..)| w != who);
    }

    fn tokens(&self, who: &str, client: &str, since: u64) -> Value {
        let (id, access) = self.login_at(who, client, since);
        let refresh = random();
        self.refresh.lock().unwrap().insert(refresh.clone(), (who.into(), client.into(), since));
        let ttl = *self.ttl.lock().unwrap();
        json!({ "id_token": id, "access_token": access, "refresh_token": refresh, "expires_in": ttl, "token_type": "Bearer" })
    }
}

async fn discovery(State(f): State<Arc<Fake>>) -> Response {
    let i = &f.issuer;
    let v = json!({
        "issuer": i,
        "authorization_endpoint": format!("{i}/authorize"),
        "token_endpoint": format!("{i}/token"),
        "revocation_endpoint": format!("{i}/revoke"),
        "userinfo_endpoint": format!("{i}/userinfo"),
        "jwks_uri": format!("{i}/keys"),
    });
    ([(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")], Json(v)).into_response()
}

async fn keys(State(f): State<Arc<Fake>>) -> Json<Value> {
    Json(json!({ "keys": [{ "kty": "RSA", "use": "sig", "alg": "RS256", "kid": "k1", "n": f.n, "e": f.e }] }))
}

async fn authorize(State(f): State<Arc<Fake>>, Query(q): Query<Map>) -> Response {
    let get = |k: &str| q.get(k).cloned().unwrap_or_default();
    if get("code_challenge_method") != "S256" || get("response_type") != "code" {
        return (StatusCode::BAD_REQUEST, "serve PKCE").into_response();
    }
    let who = get("login_hint");
    if !PEOPLE.iter().any(|p| p.0 == who) {
        let query: Vec<String> =
            q.iter().filter(|(k, _)| *k != "login_hint").map(|(k, v)| format!("{k}={}", escape(v))).collect();
        let links = PEOPLE.map(|(id, name, ..)| {
            format!("<p><a id={id} href=\"/authorize?{}&login_hint={id}\">{name}</a>", query.join("&amp;"))
        });
        return Html(format!("<!doctype html><meta charset=utf-8><h1>Accesso di prova</h1>{}", links.concat()))
            .into_response();
    }
    let code = random();
    let back = format!("{}?code={code}&state={}", get("redirect_uri"), escape(&get("state")));
    f.codes.lock().unwrap().insert(code, (who, q));
    Redirect::to(&back).into_response()
}

fn escape(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn preflight() -> Response {
    [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::ACCESS_CONTROL_ALLOW_HEADERS, "*")].into_response()
}

async fn token(State(f): State<Arc<Fake>>, Form(q): Form<Map>) -> Response {
    let get = |k: &str| q.get(k).cloned().unwrap_or_default();
    let reply = match get("grant_type").as_str() {
        "authorization_code" => f.codes.lock().unwrap().remove(&get("code")).and_then(|(who, a)| {
            let same = |k: &str| a.get(k) == q.get(k);
            let proof = b64(Sha256::digest(get("code_verifier"))) == a["code_challenge"];
            (proof && same("client_id") && same("redirect_uri")).then(|| f.tokens(&who, &a["client_id"], f.moment()))
        }),
        // Come in Zitadel, ogni refresh token vale una volta sola.
        // Rifiuta gli scope al rinnovo, come lui.
        "refresh_token" if q.contains_key("scope") => None,
        "refresh_token" => {
            let old = f.refresh.lock().unwrap().remove(&get("refresh_token"));
            old.filter(|(_, c, _)| *c == get("client_id")).map(|(who, c, since)| f.tokens(&who, &c, since))
        }
        _ => None,
    };
    let cors = [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")];
    match reply {
        Some(v) => (cors, Json(v)).into_response(),
        None => (StatusCode::BAD_REQUEST, cors, Json(json!({ "error": "invalid_grant" }))).into_response(),
    }
}

async fn forget(State(f): State<Arc<Fake>>, Form(q): Form<Map>) {
    f.refresh.lock().unwrap().remove(q.get("token").map_or("", String::as_str));
}

async fn userinfo(State(f): State<Arc<Fake>>, h: HeaderMap) -> Response {
    let token = h.get("authorization").and_then(|v| v.to_str().ok()?.strip_prefix("Bearer ")).unwrap_or("");
    let who = f.access.lock().unwrap().get(token).cloned();
    let found = who.and_then(|w| f.store.lock().unwrap().person(&w).filter(|p| p.active).cloned());
    let Some(p) = found else { return StatusCode::UNAUTHORIZED.into_response() };
    let (id, name, org) = (p.id, p.name, p.org);
    let roles: serde_json::Map<String, Value> =
        p.roles.into_iter().map(|r| (r, json!({ &org: "esempio.it" }))).collect();
    Json(json!({
        "sub": id,
        "name": name,
        "email": format!("{id}@example.com"),
        "email_verified": true,
        "groups": ["/tutti"],
        "tenant": org,
        "urn:zitadel:iam:user:resourceowner:id": org,
        "urn:zitadel:iam:user:resourceowner:name": format!("Squadra {org}"),
        "urn:zitadel:iam:org:project:roles": roles,
    }))
    .into_response()
}
