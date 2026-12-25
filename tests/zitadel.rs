//! Accesso con uno Zitadel vero. Si lancia con `sh tests/zitadel/prova.sh`.

use relay::client::connect;
use relay::oidc::Oidc;
use screenshare::login::{self, Failure};
use screenshare::team::{Lobby, Phase, State};
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::proto::Role;
use video::team::*;

fn var(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("manca {k}: usa tests/zitadel/prova.sh"))
}

/// Ognuno ha la sua cartella, come su computer diversi.
fn computer(who: &str) {
    std::env::set_var("PROJ_HOME", std::env::temp_dir().join(format!("proj-zitadel-{}-{who}", std::process::id())));
}

async fn enter(addr: &str, who: &str) {
    computer(who);
    let who = who.to_string();
    let browse = move |url: &str| {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/zitadel/accedi.mjs");
        std::process::Command::new("node").args([script, url, &who]).spawn().map(drop).map_err(|e| e.to_string())
    };
    login::sign_in(addr, None, browse).await.unwrap();
}

async fn until(l: &Lobby, what: &str, ok: impl Fn(&State) -> bool) -> State {
    let start = Instant::now();
    loop {
        let s = l.state();
        if ok(&s) {
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{what}: {:?}", s.phase);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn lobby(addr: &str, who: &str) -> Lobby {
    Lobby::start(addr.into(), who.into(), Kind::Window, Arc::new(|| {}))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "serve Zitadel"]
async fn con_zitadel_vero() {
    let oidc = Oidc {
        issuer: var("ZITADEL_ISSUER"),
        client_id: var("ZITADEL_APP"),
        web_client_id: var("ZITADEL_WEB"),
        role: Some("schermo".into()),
        ..Default::default()
    };
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let short = Duration::from_secs(1);
    let cfg = relay::Config { oidc: Some(oidc), recheck: short, linger: short, ..Default::default() };
    tokio::spawn(relay::serve(l, cfg, std::future::pending()));

    enter(&addr, "anna").await;
    // Il token di rinnovo vale una volta sola: il secondo giro prova che si salva quello nuovo.
    assert!(login::refresh(&addr).await.unwrap().fresh());
    assert!(login::refresh(&addr).await.unwrap().fresh());
    let anna = lobby(&addr, "anna");
    let s = until(&anna, "anna", |s| s.phase == Phase::Online).await;
    assert_eq!(s.me.unwrap().name, "Anna Prova");
    assert!(!s.team.is_empty(), "nome del team assente");

    enter(&addr, "bruno").await;
    let bruno = lobby(&addr, "bruno");
    until(&bruno, "bruno", |s| s.people.len() == 2).await;
    enter(&addr, "dario").await;
    let dario = lobby(&addr, "dario");
    until(&dario, "dario", |s| s.phase == Phase::Online && s.listed).await;

    anna.ask(Ask::Share { title: "Codice".into(), only: vec![] });
    let g = until(&anna, "permesso", |s| s.granted.is_some()).await.granted.unwrap();
    let _video = connect(&addr, Role::Publisher, &g.room, &g.pin, &g.key).await.unwrap();
    let seen = until(&bruno, "schermo di anna", |s| s.shares.len() == 1).await.shares.remove(0);
    connect(&addr, Role::Viewer, &seen.room, &seen.pin, "").await.unwrap();
    let s = dario.state();
    assert!(s.shares.is_empty() && s.people.len() == 1, "un'altra azienda vede il team");

    enter(&addr, "carla").await;
    let carla = lobby(&addr, "carla");
    let s = until(&carla, "senza ruolo", |s| matches!(s.phase, Phase::Denied(_))).await;
    assert!(matches!(s.phase, Phase::Denied(m) if m.contains("ruolo")));

    // Disattivato in Zitadel: fuori dal team, e il suo PIN del video non vale più.
    computer("bruno");
    let url = format!("{}/management/v1/users/{}/_deactivate", var("ZITADEL_ISSUER"), var("ZITADEL_BRUNO"));
    let pat = std::fs::read_to_string(var("ZITADEL_PAT")).unwrap();
    let r = relay::oidc::http().post(url).bearer_auth(pat.trim()).header("content-type", "application/json");
    r.body("{}").send().await.unwrap().error_for_status().unwrap();
    until(&bruno, "bruno disattivato", |s| s.phase == Phase::Login).await;
    until(&anna, "anna resta sola", |s| s.people.len() == 1).await;
    tokio::time::sleep(short * 2).await;
    assert!(connect(&addr, Role::Viewer, &seen.room, &seen.pin, "").await.is_err());

    // Uscire annulla davvero il token in Zitadel.
    computer("dario");
    let file = login::folder().join("accesso");
    let old = std::fs::read(&file).unwrap();
    login::sign_out(&addr);
    tokio::time::sleep(Duration::from_secs(2)).await;
    std::fs::write(&file, old).unwrap();
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
}
