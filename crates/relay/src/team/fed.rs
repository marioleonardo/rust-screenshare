//! Altre aziende, ognuna col suo server. I due server si parlano con richieste firmate, e solo se
//! chi amministra ha aggiunto l'altro da tutte e due le parti: da uno sconosciuto non si accetta nulla.
//! Accessi e token non escono mai: di una persona passano nome, stato, chiave pubblica e quello che scrive.

use super::*;
use crate::App;
use axum::extract::{Path as Route, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::digest::{digest, SHA256};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use tokio::task::JoinHandle;
use video::ally::*;

/// Quanto possono essere diversi i due orologi.
const DRIFT: u64 = 5 * 60 * 1000;
/// Ogni quanto ci si fa sentire, e dopo quanto silenzio gli altri risultano assenti.
const BEAT: Duration = Duration::from_secs(60);
const GONE: Duration = Duration::from_secs(150);
const MAX_ALLIES: usize = 50;
/// Persone che si conoscono di ogni azienda.
const MAX_FAR: usize = 2000;
const MAX_BONDS: usize = 500;
/// Sconosciuti di una stessa azienda in attesa che uno li accetti.
const MAX_ASKING: usize = 20;
/// Quante persone può cercare un'altra azienda, al minuto.
const MAX_FINDS: usize = 30;
/// Al posto dei primi messaggi contati: prima di essere bloccato era stato accettato.
const TALKED: u8 = u8::MAX;
const MAX_ITEMS: usize = 200;
/// Quante cose può dire un'altra azienda: di colpo, e al secondo.
const BURST: f32 = 2000.0;
const PACE: f32 = 50.0;
/// Quante room alla volta: una può pesare centomila byte.
const ROOMS: usize = 10;
const LOST: &str = "l'altra azienda non risponde: riprova più tardi";
const NOBODY: &str = "a questo indirizzo non c'è nessuno con cui puoi parlare";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fed {
    /// L'organizzazione che si collega: una sola per server.
    pub(super) org: String,
    allies: Vec<Ally>,
    far: Vec<Far>,
    bonds: Vec<Pair>,
    pub(super) allow: Allow,
    pub(super) left: Vec<shared::Left>,
    /// Chiamate in arrivo da altre aziende.
    #[serde(skip)]
    pub(super) away: Vec<away::Away>,
    /// Sveglia chi parla con le altre aziende.
    #[serde(skip)]
    pub(super) nudge: Arc<tokio::sync::Notify>,
    /// Il nostro indirizzo; vuoto se la federazione è spenta.
    #[serde(skip)]
    pub(super) here: String,
    #[serde(skip)]
    code: String,
    #[serde(skip)]
    nonces: VecDeque<(u64, String)>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Ally {
    pub(super) host: String,
    pub(super) url: String,
    pub(super) name: String,
    key: String,
    /// La sua regola per la cifratura, e il file più grande che accetta.
    #[serde(default)]
    seal: Rule,
    #[serde(default)]
    max: u64,
    /// Anche loro ci hanno aggiunto. Se adesso non rispondono, i messaggi aspettano.
    #[serde(default)]
    pub(super) both: bool,
    /// Diverso a ogni collegamento: chi serviva quello di prima smette.
    #[serde(skip)]
    turn: u64,
    #[serde(skip)]
    on: bool,
    #[serde(skip)]
    why: String,
    #[serde(skip)]
    heard: Option<Instant>,
    #[serde(skip)]
    finds: Vec<Instant>,
    #[serde(skip)]
    budget: Option<(f32, Instant)>,
    /// Quello che, se non passa subito, non serve più.
    #[serde(skip)]
    quick: Vec<Item>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Far {
    pub(super) host: String,
    pub(super) tag: String,
    name: String,
    handle: String,
    key: String,
    #[serde(skip)]
    online: bool,
    #[serde(skip)]
    status: Status,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Pair {
    me: String,
    far: String,
    bond: Bond,
    /// L'altro vuole la cifratura.
    seal: bool,
    /// Quanti messaggi sono passati prima che uno dei due accettasse.
    first: u8,
}

/// Quello che un server dice all'altro.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(super) enum Item {
    Say {
        said: Said,
        key: String,
        handle: String,
    },
    /// Com'è adesso `from`, per `to` che ha accettato di parlarci.
    Look {
        from: Contact,
        to: String,
        online: bool,
        status: Status,
        key: String,
        handle: String,
        seal: bool,
    },
    Typing {
        from: String,
        to: String,
    },
    Find {
        handle: String,
    },
    /// Tutte le chiamate che aspettano qualcuno di voi.
    Rings {
        list: Vec<away::Ring>,
    },
    /// Una nostra room con dentro qualcuno di voi.
    Room {
        room: shared::Shared,
    },
    /// Tutte le nostre room dove siete.
    Rooms {
        ids: Vec<String>,
    },
    /// Chi di noi è in una vostra room.
    Seats {
        seats: shared::Seats,
    },
    /// Non siamo più collegati.
    Bye,
    #[serde(other)]
    New,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Reply {
    /// Cambia se il server riparte: ha dimenticato chi c'è.
    boot: String,
    seal: Rule,
    max: u64,
    found: Option<Found>,
    /// Messaggi non accettati, e perché.
    refused: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Found {
    pub(super) who: Contact,
    pub(super) key: String,
    pub(super) handle: String,
}

#[derive(Serialize, Deserialize)]
struct Hello {
    host: String,
    key: String,
}

/// Quello che aspetta di partire per un'altra azienda.
#[derive(Serialize, Deserialize)]
struct Parcel {
    said: Said,
    file: Option<String>,
}

pub struct Mind {
    key: Ed25519KeyPair,
    http: reqwest::Client,
    private: bool,
}

/// La casella dei messaggi in partenza.
fn queue(host: &str) -> String {
    format!("{OUTSIDE}{host}")
}

/// Un nome che si può leggere a voce.
fn finger(key: &str) -> String {
    let h = hex(&digest(&SHA256, key.as_bytes()).as_ref()[..8]);
    h.as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ")
}

pub(super) fn plain_tag(t: &str) -> bool {
    t.len() == 24 && t.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, ..] = a.octets();
            let shared = x == 100 && (64..128).contains(&y);
            let odd =
                x == 0 || x >= 224 || (x, y) == (198, 18) || (x, y) == (198, 19) || a.octets()[..3] == [192, 0, 0];
            !(a.is_private() || a.is_loopback() || a.is_link_local() || shared || odd)
        }
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => public(v4.into()),
            // Solo gli indirizzi globali, tolti quelli che ne nascondono uno IPv4.
            None => a.segments()[0] & 0xe000 == 0x2000 && a.segments()[0] != 0x2002 && a.segments()[..2] != [0x2001, 0],
        },
    }
}

/// Un nome che porta dentro la rete dell'azienda non si segue.
struct Outdoors;

impl reqwest::dns::Resolve for Outdoors {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let all = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let all: Vec<SocketAddr> = all.filter(|a| public(a.ip())).collect();
            if all.is_empty() {
                return Err("nessun indirizzo pubblico".into());
            }
            Ok(Box::new(all.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// `https://chat.example.com` e il nome con cui si riconosce, `chat.example.com`.
fn place(s: &str, private: bool) -> Option<(String, String)> {
    let s = s.trim().trim_end_matches('/');
    let full = if s.contains("://") { s.into() } else { format!("https://{s}") };
    let u = reqwest::Url::parse(&full).ok()?;
    let clean = u.username().is_empty() && u.password().is_none() && u.path() == "/" && u.query().is_none();
    let named = u.domain().is_some_and(|d| d.contains('.'));
    let safe = private && u.scheme() == "http" || u.scheme() == "https" && (private || named);
    let host = u.host_str()?.to_string() + &u.port().map(|p| format!(":{p}")).unwrap_or_default();
    (clean && safe && u.fragment().is_none()).then(|| (u.origin().ascii_serialization(), host))
}

fn words(to: &str, from: &str, at: u64, nonce: &str, path: &str, body: &str) -> String {
    format!("rustrovo-federazione-1\n{to}\n{from}\n{at}\n{nonce}\n{path}\n{body}")
}

/// La risposta è firmata anche lei: chi si prende l'indirizzo di un'azienda non si prende la sua chiave.
fn echo(to: &str, from: &str, nonce: &str, path: &str, body: &str) -> String {
    format!("rustrovo-risposta-1\n{to}\n{from}\n{nonce}\n{path}\n{body}")
}

const ECHO: &str = "x-rustrovo-echo";

/// Quello che si è mandato, per riconoscere la risposta.
pub(super) struct Sent {
    pub(super) heads: [(&'static str, String); 4],
    from: String,
    path: String,
}

impl Sent {
    /// Ha risposto davvero lei.
    pub(super) fn by(&self, a: &Ally, h: &HeaderMap, body: &str) -> bool {
        let sign = h.get(ECHO).and_then(|v| B64.decode(v.as_bytes()).ok());
        let text = echo(&self.from, &a.host, &self.heads[2].1, &self.path, body);
        sign.zip(B64.decode(&a.key).ok())
            .is_some_and(|(s, k)| UnparsedPublicKey::new(&ED25519, k).verify(text.as_bytes(), &s).is_ok())
    }
}

impl Mind {
    /// Firma quello che si risponde a una richiesta già controllata.
    pub(super) fn answer(&self, h: &HeaderMap, here: &str, path: &str, body: &str) -> [(&'static str, String); 1] {
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("");
        let text = echo(get("x-rustrovo-from"), here, get("x-rustrovo-nonce"), path, body);
        [(ECHO, B64.encode(self.key.sign(text.as_bytes())))]
    }

    /// La chiave va tenuta: se cambia, le altre aziende devono aggiungerci di nuovo.
    pub fn new(cfg: &crate::Config, fed: &mut Fed) -> Option<Mind> {
        let here = cfg.federation.as_ref()?;
        cfg.oidc.as_ref()?;
        let off = |why: &str| eprintln!("federazione spenta: {why}");
        let Some((_, host)) = place(here, cfg.federation_private) else {
            off("PUBLIC_URL deve essere un indirizzo https con un nome");
            return None;
        };
        let Some(dir) = &cfg.data else {
            off("serve DATA, dove tenere la chiave");
            return None;
        };
        let file = dir.join("federation.key");
        let raw = match std::fs::read(&file) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let new = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).ok()?.as_ref().to_vec();
                if let Err(e) = crate::push::private(&file, &new) {
                    off(&format!("la chiave non si salva ({e})"));
                    return None;
                }
                new
            }
            Err(e) => {
                off(&format!("la chiave non si legge ({e})"));
                return None;
            }
        };
        let Ok(key) = Ed25519KeyPair::from_pkcs8(&raw) else {
            off("federation.key è rovinata: rimettila dalla copia di sicurezza");
            return None;
        };
        crate::client::tls();
        let mut http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(20));
        if !cfg.federation_private {
            http = http.dns_resolver(Arc::new(Outdoors));
        }
        (fed.here, fed.code) = (host, finger(&B64.encode(key.public_key().as_ref())));
        Some(Mind { key, http: http.build().ok()?, private: cfg.federation_private })
    }

    fn public(&self) -> String {
        B64.encode(self.key.public_key().as_ref())
    }

    /// Una richiesta firmata. `body` è l'impronta di quello che si manda.
    fn post(&self, a: &Ally, from: &str, path: &str, body: &str) -> (reqwest::RequestBuilder, Sent) {
        let r = self.http.post(format!("{}{path}", a.url));
        let sent = self.sign(a, from, path, body);
        (sent.heads.iter().fold(r, |r, (k, v)| r.header(*k, v)), sent)
    }

    pub(super) fn sign(&self, a: &Ally, from: &str, path: &str, body: &str) -> Sent {
        let (at, nonce) = (now(), secret());
        let sign = self.key.sign(words(&a.host, from, at, &nonce, path, body).as_bytes());
        let heads = [
            ("x-rustrovo-from", from.into()),
            ("x-rustrovo-at", at.to_string()),
            ("x-rustrovo-nonce", nonce),
            ("x-rustrovo-sign", B64.encode(sign)),
        ];
        Sent { heads, from: from.into(), path: path.into() }
    }

    /// Si collega al server di un'azienda, mai a qualcosa dentro la nostra rete.
    pub(super) async fn reach(&self, url: &str) -> Option<tokio::net::TcpStream> {
        let u = reqwest::Url::parse(url).ok()?;
        let host = u.host_str()?.trim_matches(['[', ']']).to_string();
        let all = tokio::net::lookup_host((host, u.port_or_known_default()?)).await.ok()?;
        let all: Vec<SocketAddr> = all.filter(|a| self.private || public(a.ip())).collect();
        tokio::net::TcpStream::connect(&all[..]).await.ok()
    }

    async fn hello(&self, url: &str) -> Option<Hello> {
        let r = self.http.get(format!("{url}/federation")).timeout(Duration::from_secs(15)).send().await.ok()?;
        let b = r.error_for_status().ok()?.text_limited(4096).await?;
        serde_json::from_str(&b).ok()
    }

    async fn send(&self, a: &Ally, from: &str, items: &[Item]) -> Result<Reply, Fail> {
        let body = serde_json::to_vec(items).unwrap();
        let sum = hex(digest(&SHA256, &body).as_ref());
        let (r, sent) = self.post(a, from, "/federation", &sum);
        let r = r.timeout(Duration::from_secs(20)).body(body).send().await.map_err(|_| Fail::Lost)?;
        fine(r.status())?;
        let head = r.headers().clone();
        let t = r.text_limited(256 * 1024).await.ok_or(Fail::Lost)?;
        if !sent.by(a, &head, &hex(digest(&SHA256, t.as_bytes()).as_ref())) {
            return Err(Fail::Doubt);
        }
        serde_json::from_str(&t).map_err(|_| Fail::Lost)
    }

    async fn file(&self, a: &Ally, from: &str, id: &str, path: &PathBuf) -> Result<(), Fail> {
        let Ok(f) = tokio::fs::File::open(path).await else { return Err(Fail::Never("il file non c'è più".into())) };
        let len = f.metadata().await.map_err(|_| Fail::Lost)?.len();
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f));
        let (r, _) = self.post(a, from, &format!("/federation/file/{id}"), &len.to_string());
        let r = r.timeout(Duration::from_secs(1800)).header("content-length", len).body(body).send().await;
        fine(r.map_err(|_| Fail::Lost)?.status())
    }
}

/// Una risposta troppo lunga non si legge tutta.
trait Limited {
    async fn text_limited(self, max: usize) -> Option<String>;
}

impl Limited for reqwest::Response {
    async fn text_limited(mut self, max: usize) -> Option<String> {
        let mut out = Vec::new();
        while let Some(b) = self.chunk().await.ok()? {
            out.extend_from_slice(&b);
            if out.len() > max {
                return None;
            }
        }
        String::from_utf8(out).ok()
    }
}

#[derive(Debug)]
pub(super) enum Fail {
    /// Si riprova.
    Lost,
    /// Non ci hanno aggiunto, o ci hanno tolto.
    Strangers,
    /// La chiave o l'orologio non tornano.
    Doubt,
    Never(String),
}

pub(super) fn fine(s: reqwest::StatusCode) -> Result<(), Fail> {
    match s.as_u16() {
        200..300 => Ok(()),
        403 => Err(Fail::Strangers),
        401 => Err(Fail::Doubt),
        400 | 409 | 413 => Err(Fail::Never("l'altra azienda non lo accetta".into())),
        _ => Err(Fail::Lost),
    }
}

impl Fed {
    pub(super) fn ally(&self, host: &str) -> Option<&Ally> {
        self.allies.iter().find(|a| a.host == host)
    }

    fn ally_mut(&mut self, host: &str) -> Option<&mut Ally> {
        self.allies.iter_mut().find(|a| a.host == host)
    }

    fn pair(&self, me: &str, far: &str) -> Option<&Pair> {
        self.bonds.iter().find(|b| b.me == me && b.far == far)
    }

    /// Una persona di fuori con cui non ci si parla ancora, o non più.
    pub(super) fn shy(&self, org: &str, me: &str, to: &str) -> bool {
        self.far(to).is_some() && (self.cut(org, me, to) || self.bond(me, to) != Some(Bond::Open))
    }

    /// Le due aziende non sono collegate, o `me` non può parlare con l'esterno.
    pub(super) fn cut(&self, org: &str, me: &str, to: &str) -> bool {
        !self.far(to).and_then(|f| self.ally(&f.host)).is_some_and(|a| a.both) || !self.may(org, me)
    }

    pub(super) fn bond(&self, me: &str, to: &str) -> Option<Bond> {
        self.pair(me, to).map(|p| p.bond)
    }

    pub(super) fn hosts(&self) -> impl Iterator<Item = String> + '_ {
        self.allies.iter().map(|a| a.host.clone())
    }

    /// Per dove parte un messaggio.
    pub(super) fn leaves(&self, host: &str) -> Result<Exit, String> {
        let a = self.ally(host).ok_or("le due aziende non sono più collegate")?;
        if !a.both {
            return Err("le due aziende non sono collegate".into());
        }
        Ok(Exit { queue: queue(host), max: a.max })
    }

    /// Una delle due la obbliga e l'altra la vieta: non c'è modo di scriversi.
    pub(super) fn agree(&self, ours: Rule, host: &str) -> Result<(), String> {
        let theirs = self.ally(host).map(|a| a.seal).unwrap_or_default();
        if matches!((ours, theirs), (Rule::On, Rule::Off) | (Rule::Off, Rule::On)) {
            return Err("le due aziende hanno regole opposte sulla cifratura: non potete scrivervi".into());
        }
        Ok(())
    }

    /// L'altra azienda obbliga la cifratura.
    pub(super) fn strict(&self, host: &str) -> bool {
        self.ally(host).is_some_and(|a| a.seal == Rule::On)
    }

    pub(super) fn far(&self, tag: &str) -> Option<&Far> {
        self.far.iter().find(|f| f.tag == tag)
    }

    pub(super) fn may(&self, org: &str, tag: &str) -> bool {
        !self.here.is_empty() && self.org == org && self.allow.only.as_ref().is_none_or(|o| o.iter().any(|t| t == tag))
    }

    pub(super) fn full_name(&self, f: &Far) -> String {
        match self.ally(&f.host) {
            Some(a) => format!("{} ({})", f.name, a.name),
            None => format!("{} ({})", f.name, f.host),
        }
    }

    /// Si parla con qualcuno di fuori. Uno dei due non è di questa azienda.
    pub fn knows(&self, org: &str, a: &str, b: &str) -> bool {
        self.org == org && (self.pair(a, b).is_some() || self.pair(b, a).is_some())
    }

    /// La cifratura la vuole l'altro, o la obbliga la sua azienda.
    pub fn sealed(&self, me: &str, to: &str) -> bool {
        let p = self.pair(me, to).or_else(|| self.pair(to, me));
        p.is_some_and(|p| {
            let rule = self.far(&p.far).and_then(|f| self.ally(&f.host)).map(|a| a.seal);
            p.seal || rule == Some(Rule::On)
        })
    }

    /// Le persone di fuori che questa conosce.
    pub fn outside(&self, org: &str, me: &str) -> Vec<Outside> {
        if self.org != org {
            return Vec::new();
        }
        let look = |p: &Pair| {
            let f = self.far(&p.far)?;
            let ally = self.ally(&f.host);
            let on = ally.is_some_and(|a| a.both) && self.may(org, me);
            let open = on && p.bond == Bond::Open;
            Some(Outside {
                name: self.full_name(f),
                company: ally.map_or(&f.host, |a| &a.name).clone(),
                address: format!("{}@{}", f.handle, f.host),
                bond: if on || p.bond == Bond::Blocked { p.bond } else { Bond::Cut },
                online: open && f.online,
                card: Card {
                    tag: f.tag.clone(),
                    status: if open { f.status } else { Status::Free },
                    note: String::new(),
                    key: f.key.clone(),
                },
            })
        };
        let mut all: Vec<Outside> = self.bonds.iter().filter(|p| p.me == me).filter_map(look).collect();
        all.sort_by_key(|o| (o.name.to_lowercase(), o.address.clone()));
        all
    }

    pub(super) fn neighbour(&self, tag: &str) -> Option<Outside> {
        let f = self.far(tag)?;
        Some(Outside {
            name: self.full_name(f),
            company: self.ally(&f.host).map_or(&f.host, |a| &a.name).clone(),
            address: format!("{}@{}", f.handle, f.host),
            bond: Bond::Room,
            online: false,
            card: Card { tag: f.tag.clone(), key: f.key.clone(), ..Card::default() },
        })
    }

    pub fn links(&self, org: &str) -> Option<Links> {
        if self.here.is_empty() || !(self.org == org || self.allies.is_empty()) {
            return None;
        }
        let look = |a: &Ally| Link {
            host: a.host.clone(),
            name: a.name.clone(),
            code: finger(&a.key),
            on: a.on,
            why: a.why.clone(),
        };
        Some(Links {
            here: self.here.clone(),
            code: self.code.clone(),
            all: self.allies.iter().map(look).collect(),
            allow: self.allow.clone(),
        })
    }

    pub(super) fn address(&self, h: &Home) -> String {
        if self.allies.is_empty() || h.handle.is_empty() || !self.may(&h.org, &h.tag) {
            return String::new();
        }
        format!("{}@{}", h.handle, self.here)
    }

    pub fn forget(&mut self, org: &str, tag: &str) {
        if self.org == org {
            self.bonds.retain(|b| b.me != tag);
        }
    }

    /// Come `check`, per un collegamento che resta aperto. Con chi è arriva anche la chiave della chiamata.
    pub(super) fn signed(&mut self, h: &HeaderMap, path: &str) -> Result<(String, String), StatusCode> {
        let key = h.get("x-rustrovo-key").and_then(|v| v.to_str().ok()).unwrap_or("");
        Ok((self.check(h, path, key)?, key.into()))
    }

    /// Controlla la firma e che non sia già passata.
    fn check(&mut self, h: &HeaderMap, path: &str, body: &str) -> Result<String, StatusCode> {
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let (from, nonce) = (get("x-rustrovo-from"), get("x-rustrovo-nonce"));
        let key = self.ally(&from).map(|a| a.key.clone()).ok_or(StatusCode::FORBIDDEN)?;
        let at: u64 = get("x-rustrovo-at").parse().map_err(|_| StatusCode::UNAUTHORIZED)?;
        let sign = B64.decode(get("x-rustrovo-sign")).map_err(|_| StatusCode::UNAUTHORIZED)?;
        let key = B64.decode(key).map_err(|_| StatusCode::UNAUTHORIZED)?;
        let text = words(&self.here, &from, at, &nonce, path, body);
        let good = UnparsedPublicKey::new(&ED25519, key).verify(text.as_bytes(), &sign).is_ok();
        if !good || nonce.len() != 32 || now().abs_diff(at) > DRIFT {
            return Err(StatusCode::UNAUTHORIZED);
        }
        while self.nonces.front().is_some_and(|n| now().saturating_sub(n.0) > 2 * DRIFT) {
            self.nonces.pop_front();
        }
        if self.nonces.iter().any(|n| n.1 == nonce) {
            return Err(StatusCode::CONFLICT);
        }
        if !self.afford(&from, 1.0) {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        self.nonces.push_back((now(), nonce));
        Ok(from)
    }

    /// Un'azienda sola non deve occupare tutto il server.
    fn afford(&mut self, host: &str, cost: f32) -> bool {
        let Some(a) = self.ally_mut(host) else { return false };
        let (left, at) = a.budget.unwrap_or((BURST, Instant::now()));
        let left = (left + at.elapsed().as_secs_f32() * PACE).min(BURST);
        let fits = left >= cost;
        a.budget = Some((if fits { left - cost } else { left }, Instant::now()));
        fits
    }

    /// Si ricorda solo chi qualcuno conosce, o è in una room.
    pub(super) fn prune<'a>(&mut self, inside: impl Iterator<Item = &'a String>) {
        let mut used: HashSet<&String> = inside.collect();
        used.extend(self.bonds.iter().map(|b| &b.far));
        self.far.retain(|f| used.contains(&f.tag));
    }

    /// Una persona di `host`. Un'azienda non può spacciare per sua una persona di un'altra.
    pub(super) fn meet(&mut self, host: &str, f: Found, homes: &[Home]) -> Option<String> {
        let tag = f.who.tag;
        if !plain_tag(&tag) || homes.iter().any(|h| h.tag == tag) {
            return None;
        }
        let (name, handle) = (clean(&f.who.name, 80), clean(&f.handle, 100));
        let key = if f.key.len() <= 86 { f.key } else { String::new() };
        let full = self.far.iter().filter(|f| f.host == host).count() >= MAX_FAR;
        match self.far.iter_mut().find(|x| x.tag == tag) {
            Some(x) if x.host != host => return None,
            Some(x) => (x.name, x.handle, x.key) = (name, handle, key),
            None if full || name.is_empty() => return None,
            None => {
                let host = host.into();
                self.far.push(Far { host, tag: tag.clone(), name, handle, key, ..Far::default() });
            }
        }
        Some(tag)
    }
}

/// Dove va un messaggio per una persona di fuori, e quanto può pesare un file.
pub struct Exit {
    pub queue: String,
    pub max: u64,
}

impl Inner {
    /// `mario.rossi`, diverso per ognuno e sempre uguale.
    pub(super) fn baptize(&mut self, org: &str, tag: &str) {
        let Some(at) = self.homes.iter().position(|h| h.org == org && h.tag == tag) else { return };
        if self.fed.here.is_empty() || !self.homes[at].handle.is_empty() || self.homes[at].name.is_empty() {
            return;
        }
        let low = self.homes[at].name.to_lowercase();
        let parts = low.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty());
        let base: String = parts.collect::<Vec<_>>().join(".").chars().take(60).collect();
        let base = if base.is_empty() { "persona".into() } else { base };
        let taken = |n: &String| self.homes.iter().any(|h| h.handle == *n);
        let all = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}{n}")));
        let free = all.into_iter().find(|n| !taken(n)).unwrap_or(base);
        self.homes[at].handle = free;
        self.dirty = true;
    }

    /// Prima di scrivere a qualcuno di fuori. None: è uno di qui.
    pub(super) fn exit(&mut self, org: &str, me: &str, to: &str, body: &Body) -> Result<Option<Exit>, String> {
        if is_group(to) {
            return self.exit_room(org, me, to, body);
        }
        let fed = &mut self.fed;
        let Some(f) = fed.far(to).filter(|_| fed.knows(org, me, to)) else { return Ok(None) };
        let host = f.host.clone();
        let exit = fed.leaves(&host)?;
        if !fed.may(org, me) {
            return Err("chi amministra non ti permette di parlare con altre aziende".into());
        }
        fed.agree(self.rules.seal, &host)?;
        let file = body.file().is_some();
        if file && !fed.allow.files {
            return Err("non si possono mandare file ad altre aziende".into());
        }
        let p = fed.bonds.iter_mut().find(|b| b.me == me && b.far == to).unwrap();
        let news = !matches!(body, Body::Seen { .. });
        match p.bond {
            Bond::Blocked => return Err("hai bloccato questa persona".into()),
            // Rispondere è accettare.
            Bond::Asking if body.letter() => p.bond = Bond::Open,
            Bond::Asking => return Err("prima accetta questa persona".into()),
            Bond::Asked if file => return Err("per mandare file aspetta che accetti".into()),
            // Anche una correzione porta del testo: conta come un messaggio.
            Bond::Asked if news => {
                if p.first >= FIRST {
                    return Err("non ha ancora accettato: aspetta che ti risponda".into());
                }
                p.first += 1;
            }
            _ => {}
        }
        self.dirty = true;
        Ok(Some(exit))
    }

    /// Quello che arriva da un'altra azienda. Il messaggio da consegnare, se va consegnato.
    fn arrive(&mut self, host: &str, said: &mut Said, key: String, handle: String) -> Result<bool, String> {
        proper(&said.id, &said.body)?;
        if is_group(&said.to) {
            return self.arrive_room(host, said, key, handle);
        }
        let org = self.fed.org.clone();
        let gone = "questa persona non c'è più";
        let me = said.to.clone();
        if !self.homes.iter().any(|h| h.org == org && h.tag == me) || !self.fed.may(&org, &me) {
            return Err(gone.into());
        }
        if !self.fed.allow.files && said.body.file().is_some() {
            return Err("la sua azienda non accetta file da fuori".into());
        }
        let found = Found { who: said.from.clone(), key, handle };
        let tag = self.fed.meet(host, found, &self.homes).ok_or("persona non riconosciuta")?;
        if self.fed.pair(&me, &tag).is_none() {
            let his = || self.fed.bonds.iter().filter(|b| b.me == me);
            let new = |b: &&Pair| b.bond != Bond::Open && self.fed.far(&b.far).is_some_and(|f| f.host == host);
            if his().count() >= MAX_BONDS || his().filter(new).count() >= MAX_ASKING {
                return Err(gone.into());
            }
            self.fed.bonds.push(Pair { me: me.clone(), far: tag.clone(), bond: Bond::Asking, ..Pair::default() });
        }
        let letter = said.body.letter();
        let p = self.fed.bonds.iter_mut().find(|b| b.me == me && b.far == tag).unwrap();
        let wait = || Err("aspetta che accetti".to_string());
        match p.bond {
            // Chi è bloccato non lo viene a sapere: gli si risponde come prima.
            Bond::Blocked if p.first == TALKED => return Ok(false),
            Bond::Asking | Bond::Blocked if matches!(said.body, Body::Seen { .. }) => return Ok(false),
            Bond::Asking | Bond::Blocked if said.body.file().is_some() || p.first >= FIRST => return wait(),
            Bond::Asking | Bond::Blocked => {
                p.first += 1;
                self.dirty = true;
                if p.bond == Bond::Blocked {
                    return Ok(false);
                }
            }
            Bond::Asked if letter => p.bond = Bond::Open,
            _ => {}
        }
        self.dirty = true;
        said.from.name = self.fed.far(&tag).map(|f| self.fed.full_name(f)).unwrap_or_default();
        // L'ora la decide il server di chi riceve, o un messaggio in ritardo sembrerebbe già letto.
        said.at = now();
        Ok(true)
    }

    /// Una persona di `host` ha cambiato qualcosa.
    fn looked(&mut self, host: &str, i: Item) {
        let Item::Look { from, to, online, status, key, handle, seal } = i else { return };
        let known = self.fed.pair(&to, &from.tag).is_some_and(|p| matches!(p.bond, Bond::Asked | Bond::Open));
        if !known || !self.fed.may(&self.fed.org, &to) {
            return;
        }
        let Some(tag) = self.fed.meet(host, Found { who: from, key, handle }, &self.homes) else { return };
        if let Some(f) = self.fed.far.iter_mut().find(|f| f.tag == tag) {
            (f.online, f.status) = (online, status);
        }
        if let Some(p) = self.fed.bonds.iter_mut().find(|b| b.me == to && b.far == tag) {
            self.dirty |= p.bond != Bond::Open || p.seal != seal;
            (p.bond, p.seal) = (Bond::Open, seal);
        }
    }

    /// Le mie persone che si vedono da `host`, come sono adesso.
    fn looks(&self, host: &str) -> HashMap<(String, String), Item> {
        let fed = &self.fed;
        let open = fed.bonds.iter().filter(|b| b.bond == Bond::Open && fed.may(&fed.org, &b.me));
        let look = |b: &Pair| {
            fed.far(&b.far).filter(|f| f.host == host)?;
            let h = self.homes.iter().find(|h| h.org == fed.org && h.tag == b.me)?;
            let i = Item::Look {
                from: Contact { tag: h.tag.clone(), name: h.name.clone() },
                to: b.far.clone(),
                online: self.sessions.values().any(|s| s.org == h.org && s.me.tag == h.tag && s.kind == Kind::Window),
                status: h.status,
                key: h.key.clone(),
                handle: h.handle.clone(),
                seal: h.wishes.seals(&b.far),
            };
            Some(((b.me.clone(), b.far.clone()), i))
        };
        open.filter_map(look).collect()
    }

    /// Il mio "sta scrivendo", per uno di fuori.
    pub(super) fn typing_out(&mut self, org: &str, me: &str, to: &str) {
        let fed = &mut self.fed;
        let host = if is_group(to) {
            self.circles
                .iter()
                .find(|c| c.org == org && c.group.id == to)
                .and_then(|c| c.partner(fed))
                .map(String::from)
        } else {
            fed.far(to).filter(|_| fed.bond(me, to) == Some(Bond::Open)).map(|f| f.host.clone())
        };
        let Some(host) = host.filter(|_| fed.may(org, me)) else { return };
        if let Some(a) = fed.ally_mut(&host).filter(|a| a.on && a.quick.len() < 50) {
            a.quick.push(Item::Typing { from: me.into(), to: to.into() });
        }
    }

    fn typing_in(&mut self, host: &str, from: &str, to: &str) {
        let Some(f) = self.fed.far(from).filter(|f| f.host == host) else { return };
        let room = is_group(to);
        let c = self.circle(&self.fed.org, from, to).filter(|c| c.partner(&self.fed) == Some(host));
        if if room { c.is_none() } else { !self.fed.may(&self.fed.org, to) || self.fed.shy(&self.fed.org, to, from) } {
            return;
        }
        let by = Contact { tag: from.into(), name: self.fed.full_name(f) };
        let m = text(&Tell::Typing { with: if room { to } else { from }.into(), by });
        let reads = |s: &&Session| c.map_or(s.me.tag == to, |c| c.group.has(&s.me.tag));
        for s in self.sessions.values().filter(|s| s.org == self.fed.org && s.chat.is_some()).filter(reads) {
            if s.kind == Kind::Window && s.tx.capacity() > QUEUE / 2 {
                let _ = s.tx.try_send(m.clone());
            }
        }
    }

    /// Accetta o blocca.
    pub(super) fn bond(&mut self, id: u64, tag: &str, yes: bool) {
        let Some(s) = self.sessions.get(&id).filter(|s| s.org == self.fed.org) else { return };
        let me = s.me.tag.clone();
        let Some(p) = self.fed.bonds.iter_mut().find(|b| b.me == me && b.far == tag) else { return };
        // Chi ho cercato io deve ancora dire di sì.
        if yes && p.bond == Bond::Asked {
            return;
        }
        if p.bond == Bond::Open {
            p.first = TALKED;
        }
        p.bond = if yes { Bond::Open } else { Bond::Blocked };
        self.evict();
        self.dirty = true;
        self.refresh();
    }

    /// Un messaggio già dato per spedito che l'altra azienda non ha voluto.
    fn returned(&mut self, said: &Said, why: &str) {
        let org = self.fed.org.clone();
        let here = |s: &&Session| s.org == org && s.me.tag == said.from.tag && s.kind == Kind::Window;
        let ids: Vec<u64> = self.sessions.iter().filter(|(_, s)| here(s)).map(|(id, _)| *id).collect();
        for id in ids {
            self.send(id, &Tell::Unsent { id: said.id.clone(), message: why.into() });
        }
    }

    /// Nel frattempo il permesso può essere stato tolto, o la persona bloccata.
    fn still(&self, host: &str, said: &Said) -> Result<(), String> {
        let (fed, me, to) = (&self.fed, &said.from.tag, &said.to);
        let there = if is_group(to) {
            self.circle(&fed.org, me, to).is_some_and(|c| c.partner(fed) == Some(host))
        } else {
            matches!(fed.bond(me, to), Some(Bond::Open | Bond::Asked))
        };
        if !there || !fed.may(&fed.org, me) {
            return Err("non puoi più scrivere a questa persona o in questa room".into());
        }
        if said.body.file().is_some() && !fed.allow.files {
            return Err("non si possono mandare file ad altre aziende".into());
        }
        let bare = !matches!(said.body, Body::Sealed(_) | Body::Seen { .. } | Body::Delete { .. } | Body::Pin { .. });
        if bare && fed.strict(host) {
            return Err("adesso l'altra azienda accetta solo messaggi cifrati: scrivilo di nuovo".into());
        }
        fed.agree(self.rules.seal, host)
    }

    fn silent(&mut self, host: &str) {
        self.fed.far.iter_mut().filter(|f| f.host == host).for_each(|f| f.online = false);
        self.fed.away.retain(|a| a.host() != host);
    }
}

fn mind(app: &App) -> Option<&Mind> {
    app.team.mind.as_ref()
}

pub async fn card(State(app): State<Arc<App>>) -> Response {
    let Some(m) = mind(&app) else { return StatusCode::NOT_FOUND.into_response() };
    let host = app.team.inner.lock().unwrap().fed.here.clone();
    Json(Hello { host, key: m.public() }).into_response()
}

/// Un'altra azienda ci dice qualcosa.
pub async fn hear(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Response {
    if mind(&app).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let sum = hex(digest(&SHA256, &body).as_ref());
    let host = match app.team.inner.lock().unwrap().fed.check(&headers, "/federation", &sum) {
        Ok(h) => h,
        Err(s) => return s.into_response(),
    };
    let Ok(items) = serde_json::from_slice::<Vec<Item>>(&body) else { return StatusCode::BAD_REQUEST.into_response() };
    let heavy =
        |i: &&Item| matches!(i, Item::Room { .. } | Item::Seats { .. } | Item::Rooms { .. } | Item::Rings { .. });
    if items.len() > MAX_ITEMS || items.iter().filter(heavy).count() > ROOMS + 2 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !app.team.inner.lock().unwrap().fed.afford(&host, items.len() as f32) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let (Some(r), Some(m)) = (app.team.told(&host, items).await, mind(&app)) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let here = app.team.inner.lock().unwrap().fed.here.clone();
    let body = json(&r);
    let sum = hex(digest(&SHA256, body.as_bytes()).as_ref());
    (m.answer(&headers, &here, "/federation", &sum), [("content-type", "application/json")], body).into_response()
}

/// Un allegato, che arriva sempre prima del suo messaggio.
pub async fn file(
    State(app): State<Arc<App>>,
    Route(id): Route<String>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> Response {
    if mind(&app).is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let len = headers.get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0);
    let host = {
        let mut i = app.team.inner.lock().unwrap();
        match i.fed.check(&headers, &format!("/federation/file/{id}"), &len.to_string()) {
            Ok(_) if !i.fed.allow.files => return StatusCode::CONFLICT.into_response(),
            Ok(h) => h,
            Err(s) => return s.into_response(),
        }
    };
    let files = &app.team.files;
    if files.size(&id).is_some() {
        // Già arrivato: si era persa la risposta.
        return if files.sent_by(&id, &queue(&host)) { StatusCode::OK } else { StatusCode::CONFLICT }.into_response();
    }
    match files.put_as(id, &queue(&host), body).await {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) if e.contains("pieno") => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Err(_) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    }
}

impl Team {
    /// None se qualcosa qui non va: chi ha scritto riproverà.
    async fn told(self: &Arc<Self>, host: &str, items: Vec<Item>) -> Option<Reply> {
        let mut out = Reply { boot: self.boot.clone(), max: self.files.max, ..Reply::default() };
        let mut letters = Vec::new();
        {
            let mut i = self.inner.lock().unwrap();
            out.seal = i.rules.seal;
            let org = i.fed.org.clone();
            let a = i.fed.ally_mut(host)?;
            a.heard = Some(Instant::now());
            for item in items {
                match item {
                    Item::Say { mut said, key, handle } => match i.arrive(host, &mut said, key, handle) {
                        Ok(true) => {
                            let id = said.id.clone();
                            match self.letter(&mut i, &org, &queue(host), said) {
                                Ok(l) => letters.push(l),
                                Err(e) => out.refused.push((id, e)),
                            }
                        }
                        Ok(false) => {}
                        Err(e) => out.refused.push((said.id, e)),
                    },
                    l @ Item::Look { .. } => i.looked(host, l),
                    Item::Typing { from, to } => i.typing_in(host, &from, &to),
                    Item::Find { handle } => {
                        let a = i.fed.ally_mut(host)?;
                        a.finds.retain(|t| t.elapsed() < Duration::from_secs(60));
                        if a.finds.len() < MAX_FINDS {
                            a.finds.push(Instant::now());
                            let h = i.homes.iter().find(|h| h.org == org && !h.handle.is_empty() && h.handle == handle);
                            out.found = h.filter(|h| i.fed.may(&org, &h.tag)).map(|h| Found {
                                who: Contact { tag: h.tag.clone(), name: h.name.clone() },
                                key: h.key.clone(),
                                handle,
                            });
                        }
                    }
                    Item::Rings { list } => i.rung(host, list),
                    Item::Room { room } => i.room_in(host, room),
                    Item::Rooms { ids } => i.rooms_in(host, &ids),
                    Item::Seats { seats } => i.seats_in(host, seats),
                    Item::Bye => {
                        i.silent(host);
                        let a = i.fed.ally_mut(host)?;
                        (a.on, a.both, a.why) = (false, false, "hanno interrotto il collegamento".into());
                        i.evict();
                    }
                    Item::New => {}
                }
            }
            i.refresh();
        }
        for l in letters {
            post(self, l).await.map_err(|e| eprintln!("federazione: {e}")).ok()?;
        }
        Some(out)
    }

    /// Cerca una persona di un'altra azienda.
    pub(super) async fn find(&self, id: u64, address: &str) -> Tell {
        let sorry = |m: &str| Tell::Notice { message: m.into() };
        let Some(mind) = &self.mind else { return sorry("questo server non è collegato ad altre aziende") };
        let Some((handle, host)) = video::ally::address(address) else {
            return sorry("serve l'indirizzo completo, come mario.rossi@chat.example.com");
        };
        let (org, me, here, ally) = {
            let mut i = self.inner.lock().unwrap();
            if !i.afford(id, 3.0) {
                return sorry("troppe richieste insieme: aspetta un momento");
            }
            let Some(s) = i.sessions.get(&id).filter(|s| s.chat.is_some()) else { return sorry(NOBODY) };
            let (org, me) = (s.org.clone(), s.me.tag.clone());
            if !i.fed.may(&org, &me) {
                return sorry("chi amministra non ti permette di parlare con altre aziende");
            }
            let Some(a) = i.fed.ally(&host).filter(|a| a.both) else {
                return sorry("la tua azienda non è collegata con questa");
            };
            (org, me, i.fed.here.clone(), a.clone())
        };
        let found = match mind.send(&ally, &here, &[Item::Find { handle }]).await {
            Ok(r) => r.found,
            Err(_) => return sorry(LOST),
        };
        let mut i = self.inner.lock().unwrap();
        let i = &mut *i;
        if i.fed.ally(&host).is_none_or(|a| a.turn != ally.turn) {
            return sorry(LOST);
        }
        let Some(tag) = found.and_then(|f| i.fed.meet(&host, f, &i.homes)) else { return sorry(NOBODY) };
        if i.fed.pair(&me, &tag).is_none() {
            if i.fed.bonds.iter().filter(|b| b.me == me).count() >= MAX_BONDS {
                return sorry("conosci già troppe persone di altre aziende");
            }
            i.fed.bonds.push(Pair { me, far: tag.clone(), bond: Bond::Asked, ..Pair::default() });
        }
        debug_assert_eq!(org, i.fed.org);
        i.dirty = true;
        i.refresh();
        Tell::Found { tag }
    }

    /// Una decisione di chi amministra. Prima si richiede chi è, come per le persone.
    pub(super) async fn deal(self: &Arc<Self>, id: u64, a: &Access, d: Deal) -> Result<String, String> {
        let Some(mind) = &self.mind else { return Err("La federazione è spenta su questo server.".into()) };
        let me = match a.verifier.user(&a.sub, a.expires, &a.token).await {
            Ok(u) if u.rank > Rank::Member => u,
            Ok(_) => return Err("Lo può fare solo chi amministra.".into()),
            Err(Denied::Login(m) | Denied::Role(m) | Denied::Unavailable(m)) => return Err(m),
        };
        {
            let mut i = self.inner.lock().unwrap();
            if !i.afford(id, 3.0) {
                return Err("Troppe richieste insieme: aspetta un momento.".into());
            }
            if i.fed.links(&me.org).is_none() {
                return Err("Su questo server la federazione la gestisce un'altra organizzazione.".into());
            }
        }
        let done = match d {
            Deal::Add { host, name } => self.ally(mind, &me.org, &host, &name).await,
            Deal::Remove { host } => {
                let gone = {
                    let mut i = self.inner.lock().unwrap();
                    i.silent(&host);
                    let at = i.fed.allies.iter().position(|a| a.host == host);
                    let gone = at.map(|n| (i.fed.allies.remove(n), i.fed.here.clone()));
                    i.evict();
                    gone
                };
                let Some((ally, here)) = gone else { return Err("Questa azienda non è collegata.".into()) };
                if let Err(e) = self.post.clear(&queue(&host)).await {
                    eprintln!("federazione: {e}");
                }
                // Se non lo sente fa lo stesso: da adesso qui non entra più nulla.
                let team = self.clone();
                tokio::spawn(async move {
                    if let Some(m) = &team.mind {
                        let _ = m.send(&ally, &here, &[Item::Bye]).await;
                    }
                });
                Ok("Collegamento interrotto.".into())
            }
            Deal::Allow { allow } => {
                let mut i = self.inner.lock().unwrap();
                if allow.only.as_ref().is_some_and(|o| o.len() > 5000 || o.iter().any(|t| !plain_tag(t))) {
                    return Err("Elenco non valido.".into());
                }
                i.fed.org.clone_from(&me.org);
                i.fed.allow = allow;
                i.evict();
                Ok("Salvato.".into())
            }
        };
        let mut i = self.inner.lock().unwrap();
        i.dirty = true;
        i.refresh();
        done
    }

    async fn ally(&self, mind: &Mind, org: &str, host: &str, name: &str) -> Result<String, String> {
        let name = clean(name, 60).replace(['(', ')'], "");
        if name.is_empty() {
            return Err("Scrivi il nome dell'azienda.".into());
        }
        let (url, host) = place(host, mind.private).ok_or("Serve un indirizzo https, come chat.example.com.")?;
        {
            let i = self.inner.lock().unwrap();
            if host == i.fed.here {
                return Err("Questo è il tuo server.".into());
            }
            if i.fed.allies.len() >= MAX_ALLIES {
                return Err("Ci sono già troppe aziende collegate.".into());
            }
        }
        let hello = mind.hello(&url).await;
        let hello = hello.ok_or("A questo indirizzo non risponde un server con la federazione accesa.")?;
        if hello.host != host {
            return Err(format!("Quel server si presenta come {}: usa quell'indirizzo.", clean(&hello.host, 200)));
        }
        if B64.decode(&hello.key).map(|k| k.len()) != Ok(32) {
            return Err("La chiave di quel server non è valida.".into());
        }
        let mut i = self.inner.lock().unwrap();
        if i.fed.ally(&host).is_some() {
            return Err("Questa azienda c'è già.".into());
        }
        // Mentre si aspettava la risposta può averlo fatto un altro.
        if i.fed.links(org).is_none() || i.fed.allies.len() >= MAX_ALLIES {
            return Err("Nel frattempo i collegamenti sono cambiati: riprova.".into());
        }
        i.fed.org = org.into();
        let (key, turn) = (hello.key, rand::random());
        i.fed.allies.push(Ally { host, url, name, key, turn, why: "in attesa".into(), ..Ally::default() });
        Ok("Aggiunta. Il collegamento parte quando anche loro aggiungono voi.".into())
    }

    /// Un compito per ogni azienda collegata.
    pub async fn federate(self: Arc<Self>) {
        if self.mind.is_none() {
            return;
        }
        let mut on: HashMap<String, (u64, Stop)> = HashMap::new();
        let mut tick = interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            let now: HashMap<String, u64> = {
                let i = self.inner.lock().unwrap();
                i.fed.allies.iter().map(|a| (a.host.clone(), a.turn)).collect()
            };
            on.retain(|h, (turn, t)| now.get(h) == Some(turn) && !t.0.is_finished());
            for (h, turn) in now {
                on.entry(h.clone()).or_insert_with(|| (turn, Stop(tokio::spawn(self.clone().tend(h)))));
            }
        }
    }

    /// Porta a un'altra azienda messaggi, presenze e avvisi, in ordine e finché non arrivano.
    async fn tend(self: Arc<Self>, host: String) {
        let Some(mind) = &self.mind else { return };
        let mut inbox: Option<Inbox> = None;
        let mut head: Option<(u64, Parcel)> = None;
        let mut said: HashMap<(String, String), Item> = HashMap::new();
        let mut rooms: HashMap<String, Item> = HashMap::new();
        let (mut last, mut boot): (Option<Instant>, String) = (None, String::new());
        let (mut wait, mut rung) = (Duration::ZERO, None);
        let nudge = self.inner.lock().unwrap().fed.nudge.clone();
        loop {
            tokio::time::sleep(wait).await;
            if inbox.is_none() {
                inbox = self.post.open(&queue(&host)).await.ok();
            }
            if head.is_none() {
                let came = tokio::select! {
                    m = next(&mut inbox) => Ok(m),
                    _ = nudge.notified() => Err(()),
                    _ = tokio::time::sleep(Duration::from_secs(1)) => Err(()),
                };
                match came {
                    Ok(Some((n, data))) => match parse::<Parcel>(&data) {
                        Ok(p) => head = Some((n, p)),
                        Err(_) => {
                            if let Some(b) = &mut inbox {
                                b.got(n).await;
                            }
                            continue;
                        }
                    },
                    Ok(None) => inbox = None,
                    Err(_) => {}
                }
            }
            let (ally, here, mut items) = {
                let mut i = self.inner.lock().unwrap();
                let here = i.fed.here.clone();
                let Some(a) = i.fed.ally_mut(&host) else { return };
                let quick = std::mem::take(&mut a.quick);
                let quiet = a.heard.is_some_and(|h| h.elapsed() > GONE);
                let ally = a.clone();
                if quiet && i.fed.far.iter().any(|f| f.host == host && f.online) {
                    i.silent(&host);
                    i.refresh();
                }
                (ally, here, quick)
            };
            let (looks, rings, common) = {
                let i = self.inner.lock().unwrap();
                (i.looks(&host), i.rings(&host), i.common(&host))
            };
            for (k, l) in &looks {
                if said.get(k) != Some(l) && items.len() < MAX_ITEMS - 20 {
                    items.push(l.clone());
                }
            }
            // Prima le room: messaggi e chiamate valgono per chi c'è dentro.
            let new: Vec<_> = common.iter().filter(|(k, v)| rooms.get(*k) != Some(v)).collect();
            // Messaggi e file partono solo dopo che ha risposto davvero lei.
            let ready = new.len() <= ROOMS && last.is_some() && ally.on;
            items.extend(new.into_iter().take(ROOMS).map(|(_, v)| v.clone()));
            if ready && rung.as_ref() != Some(&rings) {
                items.push(Item::Rings { list: rings.clone() });
            }
            // Chi non si vede più risulta assente, senza dire perché.
            for (k, l) in &said {
                if let Item::Look { from, to, key, handle, .. } = l {
                    if !looks.contains_key(k) && items.len() < MAX_ITEMS - 20 {
                        let (from, to, key, handle) = (from.clone(), to.clone(), key.clone(), handle.clone());
                        items.push(Item::Look {
                            from,
                            to,
                            online: false,
                            status: Status::Free,
                            key,
                            handle,
                            seal: false,
                        });
                    }
                }
            }
            let mut result = Ok(());
            if let Some((_, p)) = head.as_ref().filter(|_| ready) {
                let still = self.inner.lock().unwrap().still(&host, &p.said);
                if let Err(e) = still {
                    result = Err(Fail::Never(e));
                } else if let Some(f) = &p.file {
                    result = match self.files.path(f) {
                        Some(path) => mind.file(&ally, &here, f, &path).await,
                        None => Err(Fail::Never("il file non c'è più".into())),
                    };
                }
                let i = self.inner.lock().unwrap();
                let home = i.homes.iter().find(|h| h.org == i.fed.org && h.tag == p.said.from.tag);
                let (key, handle) = home.map(|h| (h.key.clone(), h.handle.clone())).unwrap_or_default();
                if result.is_ok() {
                    // Il messaggio è già qui: dire che lo sta scrivendo arriverebbe tardi.
                    let done = |f: &str, t: &str| f == p.said.from.tag && t == p.said.to;
                    items.retain(|i| !matches!(i, Item::Typing { from, to } if done(from, to)));
                    items.push(Item::Say { said: p.said.clone(), key, handle });
                }
            }
            if result.is_ok() && items.is_empty() && head.is_none() && last.is_some_and(|l| l.elapsed() < BEAT) {
                wait = Duration::ZERO;
                continue;
            }
            let mut refused = None;
            let result = match result {
                Ok(()) => mind.send(&ally, &here, &items).await,
                Err(e) => Err(e),
            };
            // Se non ci hanno aggiunto, il messaggio torna indietro senza essere partito.
            let tried = ready || matches!(result, Err(Fail::Strangers));
            let (on, why) = match &result {
                Ok(_) => (true, String::new()),
                // Riguarda questo messaggio, non il collegamento.
                Err(Fail::Never(e)) => {
                    refused = Some(e.clone());
                    (ally.on, ally.why.clone())
                }
                Err(Fail::Strangers) => {
                    refused = Some("l'altra azienda non è collegata con la tua".into());
                    (false, "aspettiamo che anche loro aggiungano voi".into())
                }
                Err(Fail::Doubt) => {
                    (false, "la chiave o l'orologio non tornano: toglietevi e aggiungetevi di nuovo".into())
                }
                Err(Fail::Lost) => (false, "non risponde".into()),
            };
            {
                let mut i = self.inner.lock().unwrap();
                let Some(a) = i.fed.ally_mut(&host).filter(|a| a.turn == ally.turn) else { return };
                let mut new = a.on != on || a.why != why;
                (a.on, a.why) = (on, why);
                let was = a.both;
                let both = result.is_ok() || a.both && !matches!(result, Err(Fail::Strangers));
                new |= a.both != both;
                a.both = both;
                if let Ok(r) = &result {
                    new |= a.seal != r.seal || a.max != r.max;
                    (a.seal, a.max) = (r.seal, r.max);
                }
                i.dirty |= new;
                if was && !both {
                    i.evict();
                }
                for s in items.iter().filter(|_| result.is_ok()) {
                    if let Item::Seats { seats } = s {
                        i.parted(&host, seats);
                    }
                }
                if let (Some((_, p)), Ok(r)) = (&head, &result) {
                    refused = r.refused.iter().find(|x| x.0 == p.said.id).map(|x| clean(&x.1, 200));
                }
                if let (Some((_, p)), Some(why)) = (head.as_ref().filter(|_| tried), &refused) {
                    i.returned(&p.said, why);
                }
                if new {
                    i.refresh();
                }
            }
            match &result {
                Ok(r) => {
                    last = Some(Instant::now());
                    // È ripartito: gli si ridice chi c'è.
                    rung = (boot == r.boot && ready).then_some(rings);
                    if boot == r.boot {
                        said.retain(|k, _| looks.contains_key(k));
                        said.extend(items.iter().filter_map(|i| match i {
                            Item::Look { from, to, .. } => Some(((from.tag.clone(), to.clone()), i.clone())),
                            _ => None,
                        }));
                        said.retain(|k, _| looks.contains_key(k));
                        rooms.retain(|k, _| common.contains_key(k));
                        rooms.extend(common.into_iter().filter(|(_, v)| items.contains(v)));
                    } else {
                        said.clear();
                        rooms.clear();
                    }
                    boot.clone_from(&r.boot);
                    wait = Duration::ZERO;
                }
                Err(Fail::Never(_)) => wait = Duration::ZERO,
                Err(_) => {
                    (rung, _, _) = (None, said.clear(), rooms.clear());
                    wait = (wait * 2).clamp(Duration::from_secs(1), Duration::from_secs(30));
                }
            }
            if tried && (result.is_ok() || refused.is_some()) {
                if let Some((n, p)) = head.take() {
                    if let Some(b) = &mut inbox {
                        b.got(n).await;
                    }
                    if let Some(f) = &p.file {
                        self.files.got(f, &queue(&host));
                    }
                }
            }
        }
    }

    /// Mette in partenza un messaggio per un'altra azienda.
    pub(super) async fn dispatch(&self, e: &Exit, said: &Said) -> Result<(), String> {
        let file = said.body.file().map(String::from);
        self.post.put(&e.queue, &json(&Parcel { said: said.clone(), file })).await
    }
}

/// Un compito che finisce con chi lo tiene.
struct Stop(JoinHandle<()>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_indirizzi_di_fuori() {
        for ok in ["chat.example.com", "https://chat.example.com/", "https://chat.example.com:8443"] {
            assert!(place(ok, false).is_some(), "{ok}");
        }
        for no in ["http://chat.example.com", "https://127.0.0.1", "https://[::1]", "localhost", "https://a@b.it"] {
            assert!(place(no, false).is_none(), "{no}");
        }
        assert_eq!(place("Chat.Example.com:443", false).unwrap().1, "chat.example.com");
        for no in
            ["10.1.2.3", "127.0.0.1", "169.254.169.254", "100.100.1.1", "::1", "fd00::1", "::ffff:10.0.0.1", "0.0.0.0"]
        {
            assert!(!public(no.parse().unwrap()), "{no}");
        }
        assert!(public("93.184.215.14".parse().unwrap()) && public("2606:4700::1".parse().unwrap()));
    }

    #[test]
    fn una_firma_vale_una_volta_e_solo_per_noi() {
        let key = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref());
        let key = key.unwrap();
        let ally = Ally { host: "b.it".into(), key: B64.encode(key.public_key().as_ref()), ..Ally::default() };
        let mut fed = Fed { here: "a.it".into(), allies: vec![ally], ..Fed::default() };
        let head = |to: &str, from: &str, at: u64, body: &str| {
            let nonce = secret();
            let sign = B64.encode(key.sign(words(to, from, at, &nonce, "/x", body).as_bytes()));
            let mut h = HeaderMap::new();
            for (k, v) in [("from", from.into()), ("at", at.to_string()), ("nonce", nonce), ("sign", sign)] {
                let k: axum::http::HeaderName = format!("x-rustrovo-{k}").parse().unwrap();
                h.insert(k, v.parse().unwrap());
            }
            h
        };
        let good = head("a.it", "b.it", now(), "ciao");
        assert_eq!(fed.check(&good, "/x", "ciao").as_deref(), Ok("b.it"));
        assert_eq!(fed.check(&good, "/x", "ciao"), Err(StatusCode::CONFLICT));
        let bad = StatusCode::UNAUTHORIZED;
        assert_eq!(fed.check(&head("a.it", "b.it", now(), "ciao"), "/x", "altro"), Err(bad));
        assert_eq!(fed.check(&head("a.it", "b.it", now(), "ciao"), "/y", "ciao"), Err(bad));
        assert_eq!(fed.check(&head("c.it", "b.it", now(), "ciao"), "/x", "ciao"), Err(bad));
        assert_eq!(fed.check(&head("a.it", "b.it", now() - DRIFT - 1000, "ciao"), "/x", "ciao"), Err(bad));
        assert_eq!(fed.check(&head("a.it", "c.it", now(), "ciao"), "/x", "ciao"), Err(StatusCode::FORBIDDEN));
        assert_eq!(fed.check(&HeaderMap::new(), "/x", ""), Err(StatusCode::FORBIDDEN));
    }

    #[test]
    fn nessuno_si_prende_una_persona_di_un_altro() {
        let mut fed = Fed::default();
        let homes = [Home { tag: "a".repeat(24), ..Home::default() }];
        let who = |tag: &str| Found {
            who: Contact { tag: tag.into(), name: "Luca".into() },
            key: String::new(),
            handle: "luca".into(),
        };
        assert!(fed.meet("b.it", who(&"a".repeat(24)), &homes).is_none(), "è uno dei nostri");
        assert!(fed.meet("b.it", who(&"b".repeat(24)), &homes).is_some());
        assert!(fed.meet("c.it", who(&"b".repeat(24)), &homes).is_none(), "è di un'altra azienda");
        for no in ["", EVERYONE, "ospite-1", &format!("g{}", "0".repeat(32)), &"G".repeat(24)] {
            assert!(fed.meet("b.it", who(no), &homes).is_none(), "{no}");
        }
    }

    #[test]
    fn risponde_solo_chi_ha_la_chiave() {
        let mind = || {
            let k = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
            let key = Ed25519KeyPair::from_pkcs8(k.as_ref()).unwrap();
            Mind { key, http: reqwest::Client::builder().no_proxy().build().unwrap(), private: false }
        };
        crate::client::tls();
        let (us, them, thief) = (mind(), mind(), mind());
        let ally = Ally { host: "b.it".into(), key: them.public(), ..Ally::default() };
        let heads = |a: &[(&'static str, String)]| -> HeaderMap {
            a.iter().map(|(k, v)| (axum::http::HeaderName::from_static(k), v.parse().unwrap())).collect()
        };
        let sent = us.sign(&ally, "a.it", "/x", "");
        let asked = heads(&sent.heads);
        assert!(sent.by(&ally, &heads(&them.answer(&asked, "b.it", "/x", "ok")), "ok"));
        assert!(!sent.by(&ally, &heads(&them.answer(&asked, "b.it", "/x", "ok")), "altro"));
        assert!(!sent.by(&ally, &heads(&thief.answer(&asked, "b.it", "/x", "ok")), "ok"));
        assert!(!sent.by(&ally, &HeaderMap::new(), "ok"));
        let other = us.sign(&ally, "a.it", "/x", "");
        assert!(!other.by(&ally, &heads(&them.answer(&asked, "b.it", "/x", "ok")), "ok"), "era per un'altra domanda");
    }

    #[test]
    fn un_azienda_sola_non_occupa_tutto() {
        let mut fed = Fed {
            allies: ["b.it", "c.it"].map(|h| Ally { host: h.into(), ..Ally::default() }).into(),
            ..Fed::default()
        };
        assert!(fed.afford("b.it", BURST) && !fed.afford("b.it", 100.0) && fed.afford("c.it", 100.0));
        for n in 0..MAX_FAR + 10 {
            let who = Contact { tag: format!("{n:024x}"), name: "x".into() };
            fed.meet("b.it", Found { who, key: String::new(), handle: String::new() }, &[]);
            fed.leave("b.it", "stanza", &format!("{n:024x}"));
        }
        let who = Contact { tag: "f".repeat(24), name: "x".into() };
        assert!(fed.meet("c.it", Found { who, key: String::new(), handle: String::new() }, &[]).is_some());
        fed.leave("c.it", "stanza", "uno");
        assert!(fed.left.iter().any(|l| l.host == "c.it") && fed.left.len() < 1010);
        fed.prune([].iter());
        assert!(fed.far.is_empty(), "chi non conosce nessuno si dimentica");
    }
}
