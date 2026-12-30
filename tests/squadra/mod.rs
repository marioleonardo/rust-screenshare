//! Un server col suo provider, Anna entrata dall'app e Bruno collegato a mano.
#![allow(dead_code)]

use futures_util::{SinkExt, StreamExt};
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use screenshare::login::{self, Prefs};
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

pub async fn hear<T>(ws: &mut Socket, f: impl Fn(Tell) -> Option<T>) -> T {
    let find = async {
        loop {
            if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
                if let Some(v) = parse(&t).ok().and_then(&f) {
                    return v;
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), find).await.expect("messaggio mai arrivato")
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
            history: Rule::Choice,
            encryption: Rule::Choice,
            zitadel: Some(relay::admin::Zitadel {
                token: relay::Secret(fakeoidc::zitadel::TOKEN.into()),
                project: fakeoidc::zitadel::PROJECT.into(),
            }),
            ..Default::default()
        };
        tokio::spawn(relay::serve(l, cfg, std::future::pending()));
        let browser = |url: &str| {
            let url = format!("{url}&login_hint=anna");
            tokio::spawn(async move {
                relay::client::tls();
                reqwest::Client::builder().no_proxy().build().unwrap().get(url).send().await.unwrap();
            });
            Ok(())
        };
        login::sign_in(&addr, None, browser).await.unwrap();
        Prefs { server: addr.clone(), signed_in: true, ..Prefs::load() }.save().unwrap();
        let (id_token, access_token) = fake.login("bruno", "app");
        let mut ws = dial(&format!("{}/team", addr.replace("http", "ws")), 1 << 20).await.unwrap();
        let (version, kind) = (TEAM_VERSION, Kind::Window);
        say(&mut ws, Ask::Hello { version, level: LEVEL, id_token, access_token, device: "b".into(), kind }).await;
        (addr, ws, fake)
    });
    Team { rt, addr, bruno, fake, dir }
}
