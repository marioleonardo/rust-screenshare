//! Un server col suo provider, Anna entrata dall'app e Bruno collegato a mano.
#![allow(dead_code)]

use futures_util::{SinkExt, StreamExt};
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use screenshare::caster::{Caster, Config};
use screenshare::login::{self, Prefs};
use screenshare::source::Target;
use std::future::Future;
use std::time::Duration;
use video::chat::*;
use video::team::*;

pub struct Team {
    pub rt: tokio::runtime::Runtime,
    pub addr: String,
    pub bruno: Socket,
    pub fake: std::sync::Arc<fakeoidc::Fake>,
    pub dir: std::path::PathBuf,
}

pub async fn say(ws: &mut Socket, a: Ask) {
    ws.send(Message::text(json(&a))).await.unwrap();
}

#[track_caller]
pub fn hear<'a, T: 'a>(
    ws: &'a mut Socket,
    f: impl Fn(Tell) -> Option<T> + 'a,
) -> std::pin::Pin<Box<dyn Future<Output = T> + 'a>> {
    let from = std::panic::Location::caller();
    let find = async move {
        loop {
            if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
                if let Some(v) = parse(&t).ok().and_then(&f) {
                    return v;
                }
            }
        }
    };
    let found = async { tokio::time::timeout(Duration::from_secs(10), find).await };
    Box::pin(async move { found.await.unwrap_or_else(|_| panic!("messaggio mai arrivato: {from}")) })
}

/// Anna entra dall'app in questo server, che diventa quello che si guarda.
pub async fn enter(addr: &str) {
    let browser = |url: &str| {
        let url = format!("{url}&login_hint=anna");
        tokio::spawn(async move {
            relay::client::tls();
            reqwest::Client::builder().no_proxy().build().unwrap().get(url).send().await.unwrap();
        });
        Ok(())
    };
    login::sign_in(addr, None, false, browser).await.unwrap();
    let mut p = Prefs::load();
    p.add();
    (p.site.server, p.site.signed_in) = (addr.into(), true);
    p.save().unwrap();
}

/// Una persona collegata a mano.
pub async fn join(addr: &str, fake: &fakeoidc::Fake, who: &str, device: &str) -> Socket {
    join_with(addr, fake.login(who, "app"), device).await
}

pub async fn join_with(addr: &str, (id_token, access_token): (String, String), device: &str) -> Socket {
    let mut ws = dial(&format!("{}/team", addr.replace("http", "ws")), 1 << 20).await.unwrap();
    let hello = Ask::Hello {
        version: TEAM_VERSION,
        level: LEVEL,
        id_token,
        access_token,
        device: device.into(),
        kind: Kind::Window,
        name: "portatile".into(),
        web: false,
    };
    say(&mut ws, hello).await;
    ws
}

/// Trasmette davvero uno schermo di prova al team, o a una room.
pub fn cast(
    t: &tokio::runtime::Runtime,
    ws: &mut Socket,
    addr: &str,
    title: &str,
    group: Option<&str>,
) -> (u32, Caster) {
    let (share, room, pin, key) = t.block_on(async {
        say(ws, Ask::Share { title: title.into(), only: vec![], group: group.map(String::from) }).await;
        hear(ws, |t| match t {
            Tell::Granted { share, room, pin, key } => Some((share, room, pin, key)),
            _ => None,
        })
        .await
    });
    let cfg = Config {
        target: Target::Test(video::synth::Scene::Scroll),
        params: Default::default(),
        room,
        pin,
        server: Some(addr.into()),
        key,
        port: 0,
        sound: false,
        camera: None,
    };
    (share, Caster::start(cfg, std::sync::Arc::new(|| {})))
}

/// Un'altra azienda, col suo server e il suo provider. Il server vive per conto suo, così può cadere.
pub struct Other {
    pub addr: String,
    pub fake: std::sync::Arc<fakeoidc::Fake>,
    pub server: tokio::runtime::Runtime,
}

pub async fn other() -> Other {
    let o = company("").await;
    enter(&o.addr).await;
    o
}

/// Con un nome, il server può parlare con quelli di altre aziende.
pub async fn company(name: &str) -> Other {
    let fake = fakeoidc::Fake::start(0).await;
    let (issuer, client_id, web_client_id) = (fake.issuer.clone(), "app".into(), "web".into());
    let oidc = Oidc { issuer, client_id, web_client_id, ..Default::default() };
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let mut cfg = relay::Config { oidc: Some(oidc), ..Default::default() };
    if !name.is_empty() {
        let data = std::env::temp_dir().join(format!("proj-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        (cfg.data, cfg.federation, cfg.federation_private) = (Some(data), Some(addr.clone()), true);
        for who in ["anna", "dario"] {
            fake.store.lock().unwrap().person(who).unwrap().roles = vec!["schermo".into(), "admin".into()];
        }
    }
    let server = tokio::runtime::Runtime::new().unwrap();
    server.spawn(async {
        relay::serve(tokio::net::TcpListener::from_std(l).unwrap(), cfg, std::future::pending()).await
    });
    Other { addr, fake, server }
}

pub fn team() -> Team {
    let dir = std::env::temp_dir().join(format!("proj-squadra-{}", std::process::id()));
    std::env::set_var("PROJ_HOME", &dir);
    std::env::set_var("PROJ_FAKE_CAMERA", "1");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (addr, bruno, fake) = rt.block_on(async {
        let fake = fakeoidc::Fake::start(0).await;
        let oidc = Oidc {
            issuer: fake.issuer.clone(),
            client_id: "app".into(),
            web_client_id: "web".into(),
            ..Default::default()
        };
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        // Una release finta, da offrire a chi si collega.
        let apps = dir.join("release");
        std::fs::create_dir_all(&apps).unwrap();
        let name = "proj-linux-amd64.tar.gz";
        let sums = format!("{}  {name}\n", "0".repeat(64));
        for (n, t) in [(name, "app"), ("versione.txt", "99.0.0"), ("SHA256SUMS", &sums)] {
            std::fs::write(apps.join(n), t).unwrap();
        }
        let cfg = relay::Config {
            apps: Some(apps),
            oidc: Some(oidc),
            guests: true,
            direct: true,
            history: Rule::Choice,
            encryption: Rule::Choice,
            zitadel: Some(relay::admin::Zitadel {
                token: relay::Secret(fakeoidc::zitadel::TOKEN.into()),
                project: fakeoidc::zitadel::PROJECT.into(),
            }),
            ..Default::default()
        };
        tokio::spawn(relay::serve(l, cfg, std::future::pending()));
        enter(&addr).await;
        let ws = join(&addr, &fake, "bruno", "b").await;
        (addr, ws, fake)
    });
    Team { rt, addr, bruno, fake, dir }
}
