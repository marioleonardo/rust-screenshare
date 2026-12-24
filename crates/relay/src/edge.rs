//! Relay in cascata: se la stanza non è qui la prende dal relay a monte, una volta sola per tutti.

use crate::room::Room;
use crate::{client, session::forward, App};
use futures_util::{SinkExt, StreamExt};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::time::{interval, sleep};
use tokio_tungstenite::tungstenite::Message;
use video::proto::{Msg, Role, State};

pub async fn open(app: &Arc<App>, name: &str, pin: &str) -> Option<Arc<Room>> {
    let url = app.cfg.upstream.as_deref()?;
    // Con la chiave il relay a monte non ci blocca per i PIN sbagliati dei nostri spettatori.
    let key = app.cfg.publish_key.as_deref().unwrap_or("");
    let ws = client::connect(url, Role::Viewer, name, pin, key).await.ok()?;
    // Se intanto l'ha aperta un altro spettatore si usa la sua.
    // Il segreto è casuale: nessun altro può prendere il posto del relay a monte.
    let secret = format!("{:032x}", rand::random::<u128>());
    let (room, owner) = match app.rooms.publish(name, pin, &secret, app.cfg.max_rooms) {
        Ok(r) => r,
        Err(_) => return app.rooms.get(name),
    };
    let (app, shared) = (app.clone(), room.clone());
    let (url, name, pin, key) = (url.to_string(), name.to_string(), pin.to_string(), key.to_string());
    tokio::spawn(async move {
        let mut ws = Some(ws);
        while let Some(w) = ws.take() {
            if pass(&app, &room, w).await {
                break;
            }
            // Caduta la linea verso monte: chi guarda aspetta, non viene mandato via.
            room.text(&Msg::Status { state: State::Paused });
            let lost = Instant::now();
            while ws.is_none() && lost.elapsed() < app.cfg.grace {
                sleep(Duration::from_millis(500)).await;
                ws = client::connect(&url, Role::Viewer, &name, &pin, &key).await.ok();
            }
            room.key_wanted.notify_one();
        }
        room.live.store(false, Relaxed);
        app.rooms.close(&name, &room, owner);
    });
    Some(shared)
}

/// Vero se la trasmissione è finita, o qui non la guarda più nessuno.
async fn pass(app: &App, room: &Room, ws: client::Socket) -> bool {
    let (mut tx, mut rx) = ws.split();
    let mut idle = interval(Duration::from_secs(10));
    idle.tick().await;
    let mut empty = false;
    let mut heard = Instant::now();
    let wanted = room.wait_key_request();
    tokio::pin!(wanted);
    loop {
        tokio::select! {
            m = rx.next() => {
                heard = Instant::now();
                match m {
                    Some(Ok(Message::Binary(b))) => forward(app, room, b),
                    Some(Ok(Message::Text(t))) => match Msg::parse(&t) {
                        Ok(Msg::Status { state: State::Ended }) => return true,
                        Ok(m @ (Msg::Status { .. } | Msg::Shapes { .. })) => room.text(&m),
                        _ => {}
                    },
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return false,
                }
            }
            _ = &mut wanted => {
                wanted.set(room.wait_key_request());
                if tx.send(Message::text(Msg::NeedKey.json())).await.is_err() { return false }
            }
            _ = idle.tick() => {
                if heard.elapsed() > client::SILENCE { return false }
                let none = room.viewers.load(Relaxed) == 0;
                if none && empty { return true }
                empty = none;
            }
        }
    }
}
