use crate::gate::Pass;
use crate::room::{same, Out, Room};
use crate::{edge, App};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use std::net::IpAddr;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{interval, sleep, timeout};
use video::proto::{unpack, unpack_sound, Msg, Role, State, VERSION};

/// Oltre questo ritardo uno spettatore salta alla prossima immagine completa.
const MAX_QUEUE: usize = 12;
/// Con l'audio ci sono 50 messaggi in più al secondo.
const WITH_SOUND: usize = 32;
const PING: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(30);

async fn refuse(mut ws: WebSocket, message: &str) {
    let _ = ws.send(Message::text(Msg::Error { message: message.into() }.json())).await;
    farewell(ws).await;
}

/// Chiudendo subito, l'ultimo messaggio può andare perso prima che l'altro lo legga: su Windows succede.
pub async fn farewell(mut ws: WebSocket) {
    let _ = ws.send(Message::Close(None)).await;
    let _ = timeout(Duration::from_secs(1), async { while let Some(Ok(_)) = ws.recv().await {} }).await;
}

/// Ogni quanto si ricontrolla che chi guarda o trasmette nel team possa ancora farlo.
const ACCESS: Duration = Duration::from_secs(3);

pub async fn run(app: Arc<App>, mut ws: WebSocket, ip: IpAddr, publishing: bool, pass: Pass) {
    let hello = match timeout(Duration::from_secs(5), ws.recv()).await {
        Ok(Some(Ok(Message::Text(t)))) => Msg::parse(&t),
        _ => return,
    };
    let Ok(Msg::Hello { version, role, room, pin, key, owner, web }) = hello else {
        return refuse(ws, "primo messaggio non valido").await;
    };
    drop(pass);
    if version != VERSION {
        return refuse(ws, "versione diversa: aggiorna l'app").await;
    }
    let valid = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if room.is_empty() || room.len() > 64 || owner.len() > 64 || pin.len() > 64 || !room.chars().all(valid) {
        return refuse(ws, "nome stanza non valido").await;
    }
    let trusted = app.cfg.publish_key.as_ref().is_some_and(|k| same(k, &key));
    if !trusted && app.gate.locked(ip) {
        return refuse(ws, "troppi tentativi, riprova tra un minuto").await;
    }
    match role {
        Role::Publisher => {
            let granted = app.team.granted(&room, &pin, &key);
            let closed = app.cfg.publish_key.is_some() || app.team.verifier.is_some();
            if !publishing || closed && !trusted && !granted {
                app.gate.failed(ip);
                return refuse(ws, "chiave di trasmissione errata").await;
            }
            match app.rooms.publish(&room, &pin, &owner, app.cfg.max_rooms) {
                Ok((r, turn)) => {
                    r.web.store(web, Relaxed);
                    if granted {
                        app.team.started(&room);
                    }
                    publisher(&app, ws, &room, r, turn, granted).await;
                    if granted && app.rooms.get(&room).is_none() {
                        app.team.ended(&room);
                    }
                }
                Err(e) => refuse(ws, e).await,
            }
        }
        Role::Viewer => {
            let found = match app.rooms.get(&room) {
                Some(r) => Some(r),
                None if app.cfg.upstream.is_some() => {
                    let turn = app.gate.turn(ip);
                    let _turn = turn.lock().await;
                    if app.gate.locked(ip) {
                        return refuse(ws, "troppi tentativi, riprova tra un minuto").await;
                    }
                    let r = edge::open(&app, &room, &pin).await;
                    if r.is_none() {
                        app.gate.failed(ip);
                    }
                    r
                }
                None => None,
            };
            let Some(r) = found else {
                return refuse(ws, "nessuna trasmissione con questo nome").await;
            };
            let member = app.team.admits(&room, &pin);
            let guest = member.is_none() && app.team.welcomes(&room, &pin);
            if app.team.owns(&room) && member.is_none() && !guest {
                // Il PIN qui è un segreto lungo: non serve bloccare chi arriva con uno scaduto.
                return refuse(ws, "non hai accesso a questo schermo").await;
            }
            if member.is_none() && !guest && !same(&r.pin, &pin) {
                if !trusted {
                    app.gate.failed(ip);
                }
                return refuse(ws, "PIN errato").await;
            }
            if app.metrics.viewers.fetch_add(1, Relaxed) >= app.cfg.max_viewers {
                refuse(ws, "server pieno").await;
            } else {
                r.web_viewers.fetch_add(web as usize, Relaxed);
                r.viewers.fetch_add(1, Relaxed);
                r.changed.notify_one();
                if let Some(p) = member {
                    app.team.watching(&room, p, true);
                }
                let lost = async {
                    while match guest {
                        true => app.team.welcomes(&room, &pin),
                        false => member.is_none() || app.team.admits(&room, &pin).is_some(),
                    } {
                        sleep(ACCESS).await;
                    }
                };
                tokio::select! {
                    _ = viewer(&app, ws, &r) => {}
                    _ = lost => {}
                }
                if let Some(p) = member {
                    app.team.watching(&room, p, false);
                }
                r.viewers.fetch_sub(1, Relaxed);
                r.web_viewers.fetch_sub(web as usize, Relaxed);
                r.changed.notify_one();
            }
            app.metrics.viewers.fetch_sub(1, Relaxed);
        }
    }
}

/// Chi trasmette e l'unico che guarda possono collegarsi senza passare da qui.
/// Un browser non ha l'impostazione per dire di no: solo se lo decide chi gestisce la room.
fn direct(app: &App, name: &str, room: &Room) -> bool {
    app.cfg.direct && app.team.direct(name).unwrap_or(!room.mixed())
}

async fn publisher(app: &App, ws: WebSocket, name: &str, room: Arc<Room>, owner: u64, team: bool) {
    let (mut tx, mut rx) = ws.split();
    let mut ended = false;
    let mut ping = interval(PING);
    let mut access = interval(ACCESS);
    let mut inbox = room.to_publisher.subscribe();
    let (mut met, mut near) = (Instant::now(), direct(app, name, &room));
    let mut heard = Instant::now();
    if tx.send(Message::text(Msg::Welcome.json())).await.is_ok() {
        room.text(&Msg::Status { state: State::Live });
        room.changed.notify_one();
        let wanted = room.wait_key_request();
        tokio::pin!(wanted);
        loop {
            let reply = tokio::select! {
                m = rx.next() => {
                    heard = Instant::now();
                    match m {
                        Some(Ok(Message::Binary(b))) => { forward(app, &room, b); continue }
                        Some(Ok(Message::Text(t))) => {
                            match Msg::parse(&t) {
                                Ok(Msg::Status { state: State::Ended }) => { ended = true; break }
                                Ok(m @ (Msg::Status { .. } | Msg::Shapes { .. })) => room.text(&m),
                                Ok(m) if room.fits(&m, t.len()) => { let _ = room.tx.send(Out::Text(t)); }
                                Ok(Msg::Again) if direct(app, name, &room) && met.elapsed() > Duration::from_secs(3)
                                    && room.viewers.load(Relaxed) == 1 => {
                                    met = Instant::now();
                                    let m = Message::Text(room.introduce(app.stun(), app.team.direct(name).is_some()));
                                    if tx.send(m).await.is_err() { break }
                                }
                                _ => {}
                            }
                            continue
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        _ => break,
                    }
                }
                _ = &mut wanted => {
                    wanted.set(room.wait_key_request());
                    app.metrics.key_requests.fetch_add(1, Relaxed);
                    Message::text(Msg::NeedKey.json())
                }
                _ = access.tick(), if team => {
                    if !app.team.allowed(name) {
                        ended = true;
                        break
                    }
                    // Chi gestisce la room può aver cambiato idea.
                    if direct(app, name, &room) != near {
                        near = !near;
                        room.changed.notify_one();
                    }
                    continue
                }
                _ = room.changed.notified() => {
                    let count = room.viewers.load(Relaxed);
                    let m = Message::text(Msg::Viewers { count }.json());
                    if count != 1 {
                        m
                    } else if !direct(app, name, &room) {
                        // Per chi trasmette, due conti di fila chiudono il collegamento diretto che c'era.
                        let zero = Message::text(Msg::Viewers { count: 0 }.json());
                        if !matches!(timeout(SILENCE, tx.send(zero)).await, Ok(Ok(()))) { break }
                        m
                    } else {
                        if !matches!(timeout(SILENCE, tx.send(m)).await, Ok(Ok(()))) { break }
                        met = Instant::now();
                        Message::Text(room.introduce(app.stun(), app.team.direct(name).is_some()))
                    }
                }
                Ok(m) = inbox.recv() => Message::Text(m),
                _ = ping.tick() => {
                    if heard.elapsed() > SILENCE { break }
                    Message::Ping(Bytes::new())
                }
            };
            if !matches!(timeout(SILENCE, tx.send(reply)).await, Ok(Ok(()))) {
                break;
            }
        }
    }
    room.live.store(false, Relaxed);
    if !ended {
        room.text(&Msg::Status { state: State::Paused });
        sleep(app.cfg.grace).await;
    }
    app.rooms.close(name, &room, owner);
}

pub(crate) fn forward(app: &App, room: &Room, data: Bytes) {
    if let Ok((head, _)) = unpack(&data) {
        app.metrics.bytes_in.fetch_add(data.len() as u64, Relaxed);
        let _ = room.tx.send(Out::Video { key: head.key, data });
    } else if unpack_sound(&data).is_some() {
        app.metrics.bytes_in.fetch_add(data.len() as u64, Relaxed);
        let _ = room.tx.send(Out::Sound(data));
    }
}

async fn viewer(app: &App, ws: WebSocket, room: &Room) {
    let (mut frames, first) = room.join();
    let (mut tx, mut rx) = ws.split();
    if tx.send(Message::text(Msg::Welcome.json())).await.is_err() {
        return;
    }
    for t in first {
        if tx.send(Message::Text(t)).await.is_err() {
            return;
        }
    }
    room.key_wanted.notify_one();
    let mut waiting = true;
    let mut sound: Option<Instant> = None;
    let mut ping = interval(PING);
    let mut heard = Instant::now();
    // Chi resta sempre indietro chiede sempre meno, per non pesare sugli altri.
    let mut patience = Duration::from_secs(1);
    let mut asked = Instant::now();
    // Quante volte ha detto dove si trova, per ogni incontro.
    let mut said = (String::new(), 0);
    loop {
        let limit = if sound.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) { WITH_SOUND } else { MAX_QUEUE };
        let message = tokio::select! {
            f = frames.recv() => match f {
                Ok(Out::Video { key, data }) => {
                    if !waiting && frames.len() > limit {
                        waiting = true;
                    }
                    if waiting && !(key && frames.len() <= limit) {
                        app.metrics.skipped.fetch_add(1, Relaxed);
                        if asked.elapsed() > patience {
                            room.key_wanted.notify_one();
                            asked = Instant::now();
                            patience = (patience * 2).min(Duration::from_secs(16));
                        }
                        continue;
                    }
                    waiting = false;
                    app.metrics.frames_out.fetch_add(1, Relaxed);
                    app.metrics.bytes_out.fetch_add(data.len() as u64, Relaxed);
                    Message::Binary(data)
                }
                Ok(Out::Sound(data)) => {
                    sound = Some(Instant::now());
                    if frames.len() > limit { continue }
                    app.metrics.bytes_out.fetch_add(data.len() as u64, Relaxed);
                    Message::Binary(data)
                }
                Ok(Out::Text(t)) => Message::Text(t),
                Err(RecvError::Lagged(n)) => {
                    app.metrics.skipped.fetch_add(n, Relaxed);
                    // Può essersi perso anche uno stato: rimanda l'ultimo.
                    let (fresh, texts) = room.join();
                    frames = fresh;
                    waiting = true;
                    room.key_wanted.notify_one();
                    let mut ok = true;
                    for t in texts {
                        ok &= tx.send(Message::Text(t)).await.is_ok();
                    }
                    if ok { continue } else { break }
                }
                Ok(Out::End) | Err(RecvError::Closed) => {
                    let _ = tx.send(Message::Close(None)).await;
                    break
                }
            },
            m = rx.next() => {
                heard = Instant::now();
                match m {
                    Some(Ok(Message::Text(t))) => {
                        // Il decoder dello spettatore si è inceppato, o dietro c'è un altro relay.
                        match Msg::parse(&t) {
                            Ok(Msg::NeedKey) => room.key_wanted.notify_one(),
                            Ok(m) if room.fits(&m, t.len()) => {
                                let now = room.meet.lock().unwrap().clone();
                                said = if said.0 == now { (now, said.1 + 1) } else { (now, 1) };
                                if said.1 <= 8 { let _ = room.to_publisher.send(t); }
                            }
                            _ => {}
                        }
                        continue
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    _ => break,
                }
            }
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE { break }
                Message::Ping(Bytes::new())
            }
        };
        if !matches!(timeout(SILENCE, tx.send(message)).await, Ok(Ok(()))) {
            break;
        }
    }
}
