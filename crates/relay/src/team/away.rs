//! Chiamate tra aziende. La chiamata vive sul server di chi chiama; chi risponde resta sul suo, che
//! porta voce e schermi da una parte all'altra. Così nessuno si collega di persona a un'altra azienda.

use super::fed::{Ally, Fail, Mind};
use super::*;
use crate::client::Socket;
use crate::App;
use axum::extract::{Path as Route, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message as Far};
use video::proto::Msg;

/// La firma della risposta, se c'è.
fn signs(s: Option<[(&'static str, String); 1]>) -> HeaderMap {
    let one = |(k, v): (&'static str, String)| Some((axum::http::HeaderName::from_static(k), v.parse().ok()?));
    s.into_iter().flatten().filter_map(one).collect()
}

const MAX_RINGS: usize = 100;
/// Finita la chiamata, l'altro server chiude da sé: oltre questo tempo si chiude da qui.
const LATE: Duration = Duration::from_secs(10);

/// Una chiamata in cui è atteso qualcuno di un'altra azienda.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ring {
    id: String,
    /// Entra solo chi ce l'ha.
    key: String,
    to: String,
    by: Contact,
    title: String,
    /// Chi c'è già. Senza `tag` è un ospite.
    people: Vec<Contact>,
}

/// Una chiamata che arriva da un'altra azienda, per una persona di qui.
#[derive(Clone)]
pub struct Away {
    host: String,
    ring: Ring,
    /// Con questo i dispositivi di chi è chiamato ci arrivano.
    ticket: String,
    number: u32,
}

/// Qualcuno di fuori atteso in una chiamata di qui.
pub struct Asked {
    tag: String,
    host: String,
    key: String,
}

impl Away {
    pub(super) fn host(&self) -> &str {
        &self.host
    }
}

fn plain(k: &str) -> bool {
    k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Inner {
    /// Chi di questi è di un'altra azienda. Dice di no se non lo si può chiamare.
    pub(super) fn asked(&self, org: &str, me: &str, only: &[String]) -> Result<Vec<Asked>, String> {
        let fed = &self.fed;
        let mut all = Vec::new();
        // In una room chi non si può chiamare resta fuori, e gli altri si chiamano.
        let room = only.iter().filter(|t| *t != me).count() > 1;
        for f in only.iter().filter(|t| fed.knows(org, me, t) || self.mates(org, me, t)).filter_map(|t| fed.far(t)) {
            if room && (!fed.allow.calls || self.apart(org, me, &f.tag)) {
                continue;
            }
            if !fed.allow.calls {
                return Err("chi amministra non permette chiamate con altre aziende".into());
            }
            if self.apart(org, me, &f.tag) {
                return Err(format!("{} non ha ancora accettato di parlare con te", fed.full_name(f)));
            }
            all.push(Asked { tag: f.tag.clone(), host: f.host.clone(), key: secret() });
        }
        let here = only.iter().filter(|t| fed.far(t).is_none() && !fed.may(org, t));
        if let Some(h) = here.filter_map(|t| self.homes.iter().find(|h| h.tag == *t)).next().filter(|_| !all.is_empty())
        {
            return Err(format!("chi amministra non permette a {} di parlare con altre aziende", h.name));
        }
        Ok(all)
    }

    /// Le chiamate in cui è atteso qualcuno di `host`.
    pub(super) fn rings(&self, host: &str) -> Vec<Ring> {
        let mut all = Vec::new();
        let calls = self.shares.values().filter(|l| l.call && l.of.is_none() && self.fed.allow.calls);
        for l in calls {
            let Some(id) = &l.away else { continue };
            let by = &l.share.by;
            let mut people: Vec<Contact> = Vec::new();
            for g in self.family(l.share.id).flat_map(|l| &l.share.guests) {
                let Some(s) = self.sessions.values().find(|s| s.org == l.org && s.me.id == g.person) else { continue };
                let known = if guest_of(&s.me.tag).is_none() { s.me.tag.clone() } else { String::new() };
                let tag = s.outer.clone().unwrap_or(known);
                if !people.iter().any(|p| p.name == s.me.name && p.tag == tag) {
                    people.push(Contact { tag, name: s.me.name.clone() });
                }
            }
            for a in l.asked.iter().filter(|a| a.host == host && !self.apart(&l.org, &by.tag, &a.tag)) {
                all.push(Ring {
                    id: id.clone(),
                    key: a.key.clone(),
                    to: a.tag.clone(),
                    by: Contact { tag: by.tag.clone(), name: by.name.clone() },
                    title: l.share.title.clone(),
                    people: people.clone(),
                });
            }
        }
        all.sort_by(|a, b| (&a.id, &a.to).cmp(&(&b.id, &b.to)));
        all.truncate(MAX_RINGS);
        all
    }

    /// Tutte le chiamate di `host` che aspettano qualcuno di qui.
    pub(super) fn rung(&mut self, host: &str, list: Vec<Ring>) {
        let org = self.fed.org.clone();
        let (mut old, mut rest): (Vec<Away>, Vec<Away>) =
            std::mem::take(&mut self.fed.away).into_iter().partition(|a| a.host == host);
        for mut r in list.into_iter().take(MAX_RINGS) {
            let from = self.fed.far(&r.by.tag).is_some_and(|f| f.host == host);
            if !from || !plain(&r.id) || !plain(&r.key) || !self.fed.allow.calls || self.apart(&org, &r.to, &r.by.tag) {
                continue;
            }
            r.title = clean(&r.title, 120);
            r.people.truncate(50);
            match old.iter().position(|a| a.ring.id == r.id && a.ring.to == r.to) {
                Some(n) => rest.push(Away { ring: r, ..old.swap_remove(n) }),
                None => {
                    let name = self.fed.far(&r.by.tag).map(|f| self.fed.full_name(f)).unwrap_or_default();
                    let note = Note::new(name, "Ti sta chiamando", About::Call);
                    self.ring(&org, std::slice::from_ref(&r.to), &note, &r.by.tag);
                    rest.push(Away { host: host.into(), ring: r, ticket: secret(), number: self.number() });
                }
            }
        }
        self.fed.away = rest;
    }

    /// Le chiamate da fuori che questa persona può prendere.
    pub(super) fn away(&self, s: &Session) -> Vec<Call> {
        if s.level < 7 || s.org != self.fed.org {
            return Vec::new();
        }
        let look = |a: &Away| {
            let f = self.fed.far(&a.ring.by.tag)?;
            let company = self.fed.ally(&a.host).map_or(&a.host, |a| &a.name);
            let person = |c: &Contact| {
                let me = c.tag == s.me.tag;
                // Un'azienda sa chi sono i suoi. Degli altri si dice solo che lo dice lei.
                let name = match self.fed.far(&c.tag).filter(|f| f.host == a.host) {
                    _ if me => s.me.name.clone(),
                    Some(f) => self.fed.full_name(f),
                    None if c.tag.is_empty() => clean(&c.name, 80),
                    None => format!("{} ({company})", clean(&c.name, 80)),
                };
                let person = if me { s.me.id } else { 0 };
                let seat = Seat::default();
                let (mic, recording, hand, cam, captions) = Default::default();
                Caller { person, name, mic, recording, hand, cam, captions, seat }
            };
            Some(Call {
                id: a.number,
                title: a.ring.title.clone(),
                by: Person { id: 0, tag: f.tag.clone(), name: self.fed.full_name(f) },
                meeting: None,
                ring: true,
                of: None,
                people: a.ring.people.iter().map(person).collect(),
                direct: false,
                rule: false,
                away: Some(a.ticket.clone()),
            })
        };
        self.fed.away.iter().filter(|a| a.ring.to == s.me.tag).filter_map(look).collect()
    }

    /// Le chiamate con altre aziende che non si possono più fare finiscono subito.
    pub(super) fn evict(&mut self) {
        self.mend();
        // Restano solo le persone di qui che possono parlare con l'esterno.
        let calls: HashSet<u32> = self.shares.values().filter(|l| l.away.is_some()).map(|l| l.share.id).collect();
        for l in self.shares.values_mut() {
            if calls.contains(&l.share.id) || l.within.is_some_and(|w| calls.contains(&w)) {
                let (fed, by, org) = (&self.fed, &l.share.by.tag, &l.org);
                if !l.only.is_empty() {
                    l.only.retain(|t| t == by || fed.far(t).is_some() || fed.may(org, t));
                    // Vuoto vorrebbe dire tutti.
                    if l.only.is_empty() {
                        l.only.push(by.clone());
                    }
                }
            }
        }
        if !self.fed.allow.control {
            let outer: HashSet<u32> = self.sessions.values().filter(|s| s.outer.is_some()).map(|s| s.me.id).collect();
            self.shares.values_mut().for_each(|l| l.share.control.retain(|p| !outer.contains(p)));
        }
        let fits = |s: &Session| {
            let Some(o) = &s.outer else { return true };
            let of = guest_of(&s.me.tag);
            let call = self.shares.values().find(|l| l.call && l.of.is_none() && l.away.as_deref() == of);
            self.fed.allow.calls && call.is_some_and(|l| !self.apart(&l.org, &l.share.by.tag, o))
        };
        let out: Vec<u64> = self.sessions.iter().filter(|(_, s)| !fits(s)).map(|(id, _)| *id).collect();
        for id in out {
            let Some(s) = self.sessions.get(&id) else { continue };
            let (org, person) = (s.org.clone(), s.me.id);
            self.tickets.retain(|_, t| t.org != org || t.me.id != person);
            self.shares.retain(|_, l| l.call || l.org != org || l.share.by.id != person);
            self.forget(id);
        }
        let mut away = std::mem::take(&mut self.fed.away);
        away.retain(|a| self.fed.allow.calls && !self.apart(&self.fed.org, &a.ring.to, &a.ring.by.tag));
        self.fed.away = away;
        self.fed.nudge.notify_waiters();
    }

    /// Le persone a cui non si può dare il controllo: sono di un'altra azienda.
    pub(super) fn hands_off(&self, person: u32) -> bool {
        !self.fed.allow.control && self.sessions.values().any(|s| s.me.id == person && s.outer.is_some())
    }

    /// Si può ancora passare di qui.
    fn open(&self, ticket: &str) -> Option<(Ally, &Away)> {
        let a = self.fed.away.iter().find(|a| crate::room::same(&a.ticket, ticket))?;
        let ally = self.fed.ally(&a.host).filter(|_| self.fed.allow.calls)?;
        (!self.apart(&self.fed.org, &a.ring.to, &a.ring.by.tag)).then(|| (ally.clone(), a))
    }
}

/// Uno di un'altra azienda entra nella chiamata, tramite il suo server.
pub async fn call(
    State(app): State<Arc<App>>,
    Route(id): Route<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let team = app.team.clone();
    let path = format!("/federation/call/{id}");
    let (who, here) = {
        let mut i = team.inner.lock().unwrap();
        let (host, key) = match i.fed.signed(&headers, &path) {
            Ok(x) => x,
            Err(s) => return s.into_response(),
        };
        let main = i.shares.values().find(|l| l.call && l.of.is_none() && l.away.as_ref() == Some(&id));
        let right = |a: &&Asked| a.host == host && crate::room::same(&a.key, &key);
        let Some((l, a)) = main.and_then(|l| Some((l, l.asked.iter().find(right)?))) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if !i.fed.allow.calls || i.apart(&l.org, &l.share.by.tag, &a.tag) || i.room_for(&id).is_err() {
            return StatusCode::NOT_FOUND.into_response();
        }
        let name = i.fed.far(&a.tag).map(|f| i.fed.full_name(f)).unwrap_or_default();
        ((l.org.clone(), l.share.id, a.tag.clone(), name), i.fed.here.clone())
    };
    let sign = team.mind.as_ref().map(|m| m.answer(&headers, &here, &path, ""));
    let r = ws
        .max_message_size(video::team::MAX_TEXT)
        .max_frame_size(video::team::MAX_TEXT)
        .on_upgrade(move |socket| sit(team, id, who, socket));
    (signs(sign), r).into_response()
}

async fn sit(team: Arc<Team>, id: String, who: (String, u32, String, String), mut ws: WebSocket) {
    let hello = match timeout(Duration::from_secs(5), ws.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => parse(&t),
        _ => return,
    };
    let Ok(Ask::Guest { version: TEAM_VERSION, level, device, .. }) = hello else {
        return refuse(ws, "le due aziende hanno versioni troppo diverse: va aggiornato il server".into(), false).await;
    };
    let (org, share, outer, name) = who;
    let (tx, out) = channel(QUEUE);
    let u = User {
        sub: format!("{GUEST}{id}-{outer}"),
        name,
        org,
        org_name: String::new(),
        email: None,
        expires: 0,
        since: 0,
        rank: Rank::Member,
    };
    let device = if device.is_empty() || device.len() > 64 { secret() } else { device };
    let n = team.enter(u, Gadget { code: device, name: String::new(), web: true, level }, Kind::Window, tx);
    {
        let mut i = team.inner.lock().unwrap();
        if let Some(s) = i.sessions.get_mut(&n) {
            s.outer = Some(outer);
        }
        // Mentre si presentava il permesso può essere finito.
        i.evict();
        if !i.sessions.contains_key(&n) {
            drop(i);
            return team.leave(n);
        }
        i.enter_call(n, share);
        i.send(n, &Tell::Called { share });
        i.refresh();
    }
    talk(&team, n, None, ws, out).await;
    team.leave(n);
}

/// Il video della stessa chiamata: lo schermo di uno o dell'altro.
pub async fn video(
    State(app): State<Arc<App>>,
    Route(id): Route<String>,
    Query(q): Query<crate::As>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let publisher = q.role == "publisher";
    let path = format!("/federation/video/{id}");
    let here = app.team.inner.lock().unwrap().fed.here.clone();
    let pass = {
        let mut i = app.team.inner.lock().unwrap();
        let (host, key) = match i.fed.signed(&headers, &path) {
            Ok(x) => x,
            Err(s) => return s.into_response(),
        };
        let right = |a: &Asked| a.host == host && crate::room::same(&a.key, &key);
        if !i.shares.values().any(|l| l.away.as_ref() == Some(&id) && l.asked.iter().any(right)) {
            return StatusCode::NOT_FOUND.into_response();
        }
        // Un indirizzo inventato per azienda e chiamata: chi sbaglia lì non blocca gli altri.
        let ip = std::net::Ipv6Addr::from(u128::from_str_radix(&id, 16).unwrap_or(1) << 64).into();
        app.gate.enter(ip, publisher).map(|p| (ip, p))
    };
    let Some((ip, pass)) = pass else { return StatusCode::TOO_MANY_REQUESTS.into_response() };
    let sign = app.team.mind.as_ref().map(|m| m.answer(&headers, &here, &path, ""));
    (signs(sign), crate::screen(ws, app, ip, publisher, pass)).into_response()
}

/// Dalla mia azienda verso quella che chiama.
pub async fn team(state: State<Arc<App>>, ticket: Route<String>, ws: WebSocketUpgrade) -> Response {
    bridge(state, ticket, ws, "call", "", video::team::MAX_TEXT, 1 << 20).await
}

pub async fn screen(
    state: State<Arc<App>>,
    ticket: Route<String>,
    Query(q): Query<crate::As>,
    ws: WebSocketUpgrade,
) -> Response {
    let big = video::proto::MAX_MESSAGE;
    match q.role == "publisher" {
        true => bridge(state, ticket, ws, "video", "?role=publisher", big, 64 * 1024).await,
        false => bridge(state, ticket, ws, "video", "", 64 * 1024, big).await,
    }
}

async fn bridge(
    State(app): State<Arc<App>>,
    Route(ticket): Route<String>,
    ws: WebSocketUpgrade,
    what: &'static str,
    query: &'static str,
    out: usize,
    back: usize,
) -> Response {
    let team = app.team.clone();
    let found = team.inner.lock().unwrap().open(&ticket).map(|(a, w)| (a, w.ring.clone()));
    let there = |r: &(Ally, Ring)| team.crossing(&r.0.host, &r.1.to, &r.1.by.tag, &ticket).is_some();
    let Some((ally, ring)) = found.filter(there) else { return StatusCode::NOT_FOUND.into_response() };
    let here = team.inner.lock().unwrap().fed.here.clone();
    let Some(mind) = &team.mind else { return StatusCode::NOT_FOUND.into_response() };
    let far = match mind.dial(&ally, &here, &format!("/federation/{what}/{}", ring.id), query, &ring.key, back).await {
        Ok(far) => far,
        Err(Fail::Lost) => return StatusCode::BAD_GATEWAY.into_response(),
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    ws.max_message_size(out)
        .max_frame_size(out)
        .on_upgrade(move |near| carry(team, (ally.host, ring, ticket), near, far, what == "call"))
}

async fn carry(
    team: Arc<Team>,
    (host, ring, ticket): (String, Ring, String),
    near: WebSocket,
    far: Socket,
    words: bool,
) {
    let (mut near_out, mut near_in) = near.split();
    let (mut far_out, mut far_in) = far.split();
    let (say, mut said) = channel::<Message>(4);
    let up = async {
        while let Ok(Some(Ok(m))) = timeout(SILENCE, near_in.next()).await {
            let m = match m {
                Message::Text(t) => {
                    if words && team.held(&t) {
                        let message = "chi amministra non permette di dare il controllo ad altre aziende".into();
                        let _ = say.try_send(text(&Tell::Notice { message }));
                        continue;
                    }
                    Far::text(t.as_str())
                }
                Message::Binary(b) => Far::Binary(b),
                Message::Close(_) => break,
                // Le risposte ai segnali di vita le manda ogni tratto per conto suo.
                _ => continue,
            };
            if !matches!(timeout(SILENCE, far_out.send(m)).await, Ok(Ok(()))) {
                break;
            }
        }
        let _ = timeout(Duration::from_secs(1), far_out.close()).await;
    };
    let down = async {
        loop {
            let m = tokio::select! {
                m = timeout(SILENCE, far_in.next()) => match m {
                    Ok(Some(Ok(Far::Text(t)))) if words => match team.passes(&host, &ring.id, &t) {
                        Some(t) => Message::text(t),
                        None => continue,
                    },
                    // Chi amministra non vuole che ci si scambi l'indirizzo.
                    Ok(Some(Ok(Far::Text(t))))
                        if !team.near() && !matches!(Msg::parse(&t), Ok(m) if !matches!(m, Msg::Meet { .. } | Msg::Peer { .. })) => {
                            continue;
                        }
                    Ok(Some(Ok(Far::Text(t)))) => Message::text(t.as_str()),
                    Ok(Some(Ok(Far::Binary(b)))) => Message::Binary(b),
                    Ok(Some(Ok(Far::Ping(b)))) => Message::Ping(b),
                    Ok(Some(Ok(Far::Pong(_) | Far::Frame(_)))) => continue,
                    _ => break,
                },
                Some(m) = said.recv() => m,
            };
            if !matches!(timeout(SILENCE, near_out.send(m)).await, Ok(Ok(()))) {
                break;
            }
        }
        let _ = timeout(Duration::from_secs(1), near_out.close()).await;
    };
    // Se un'azienda interrompe, o chi amministra toglie il permesso, si esce subito.
    let shut = async {
        let mut late: Option<Instant> = None;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match team.crossing(&host, &ring.to, &ring.by.tag, &ticket) {
                Some(true) => late = None,
                Some(false) if late.get_or_insert_with(Instant::now).elapsed() < LATE => {}
                _ => break,
            }
        }
    };
    tokio::select! {
        _ = up => {}
        _ = down => {}
        _ = shut => {}
    }
}

impl Team {
    /// Vero: la chiamata c'è. Falso: è appena finita. None: qui non si può più passare.
    fn crossing(&self, host: &str, to: &str, by: &str, ticket: &str) -> Option<bool> {
        let i = self.inner.lock().unwrap();
        // Come per il video: chi ha perso l'accesso esce anche da qui.
        let known = i.tickets.values().any(|t| t.me.tag == to && t.valid(self.linger));
        let ours = known && i.fed.allow.calls && i.fed.ally(host).is_some() && !i.apart(&i.fed.org, to, by);
        ours.then(|| i.open(ticket).is_some())
    }

    /// Dall'altra azienda passa solo quello che serve a una chiamata, e di chi parla si vede dov'è.
    fn passes(&self, host: &str, ring: &str, t: &str) -> Option<String> {
        let mut m = parse::<Tell>(t).ok()?;
        let i = self.inner.lock().unwrap();
        let company = i.fed.ally(host).map_or(host, |a| &a.name);
        let named = |n: &mut String| {
            // I nostri che sono in questa chiamata tornano col nome che gli dà l'altra azienda.
            let ours = |a: &&Away| a.host == host && a.ring.id == ring;
            let ours = i.fed.away.iter().filter(ours).filter_map(|a| i.homes.iter().find(|h| h.tag == a.ring.to));
            let known = ours.into_iter().any(|h| n.strip_prefix(&h.name).is_some_and(|r| r.starts_with(" (")));
            *n = if known { clean(n, 160) } else { format!("{} ({company})", clean(n, 80)) };
        };
        match &mut m {
            Tell::Did { .. } if !i.fed.allow.control => return None,
            Tell::Meet { .. } | Tell::Peer { .. } if i.stun.is_none() => return None,
            Tell::Welcome { team, app, .. } => {
                *team = company.to_string();
                app.clear();
            }
            Tell::Error { cut, .. } => *cut = false,
            Tell::People { people } => people.iter_mut().for_each(|p| named(&mut p.name)),
            Tell::Shares { shares } => shares.iter_mut().for_each(|s| named(&mut s.by.name)),
            Tell::Calls { calls } => {
                for c in calls {
                    c.away = None;
                    named(&mut c.by.name);
                    c.people.iter_mut().for_each(|p| named(&mut p.name));
                }
            }
            Tell::ControlAsked { by, .. } | Tell::VoiceAsked { by, .. } => named(&mut by.name),
            Tell::Granted { .. }
            | Tell::Refused { .. }
            | Tell::Notice { .. }
            | Tell::Stop { .. }
            | Tell::Called { .. }
            | Tell::Board { .. }
            | Tell::Pointed { .. }
            | Tell::Drawn { .. }
            | Tell::Did { .. }
            | Tell::Cheered { .. }
            | Tell::Caption { .. }
            | Tell::Meet { .. }
            | Tell::Peer { .. }
            | Tell::Apart { .. } => {}
            _ => return None,
        }
        Some(json(&m))
    }

    /// Qui ci si può collegare senza passare dal server.
    fn near(&self) -> bool {
        self.inner.lock().unwrap().stun.is_some()
    }

    /// Sta dando il controllo a un'altra azienda, e non si può.
    fn held(&self, t: &str) -> bool {
        let gives = matches!(parse(t), Ok(Ask::LetControl { people, .. }) if !people.is_empty());
        gives && !self.inner.lock().unwrap().fed.allow.control
    }
}

impl Mind {
    /// Un collegamento firmato con l'altro server, che resta aperto.
    async fn dial(&self, a: &Ally, from: &str, path: &str, query: &str, key: &str, max: usize) -> Result<Socket, Fail> {
        let lost = |_| Fail::Lost;
        let url = format!("ws{}{path}{query}", a.url.trim_start_matches("http"));
        let mut r = url.into_client_request().map_err(|_| Fail::Lost)?;
        let sent = self.sign(a, from, path, key);
        for (k, v) in &sent.heads {
            r.headers_mut().insert(*k, v.parse().map_err(|_| Fail::Lost)?);
        }
        r.headers_mut().insert("x-rustrovo-key", key.parse().map_err(|_| Fail::Lost)?);
        let tcp = timeout(Duration::from_secs(10), self.reach(&a.url)).await.map_err(lost)?.ok_or(Fail::Lost)?;
        let _ = tcp.set_nodelay(true);
        let cfg = WebSocketConfig::default().max_message_size(Some(max)).max_frame_size(Some(max));
        let tls = Some(tokio_tungstenite::Connector::Rustls(crate::client::tls()));
        let open = tokio_tungstenite::client_async_tls_with_config(r, tcp, Some(cfg), tls);
        match timeout(Duration::from_secs(10), open).await {
            Ok(Ok((ws, r))) if sent.by(a, r.headers(), "") => Ok(ws),
            Ok(Ok(_)) => Err(Fail::Doubt),
            Ok(Err(tungstenite::Error::Http(r))) => Err(super::fed::fine(r.status()).err().unwrap_or(Fail::Lost)),
            _ => Err(Fail::Lost),
        }
    }
}
