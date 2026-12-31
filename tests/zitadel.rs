//! Accesso con uno Zitadel vero. Si lancia con `sh tests/zitadel/prova.sh`.

use relay::client::connect;
use relay::oidc::Oidc;
use screenshare::login::{self, Failure};
use screenshare::team::{Lobby, Phase, State};
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::admin::{Act, Desk};
use video::proto::Role;
use video::team::*;

fn var(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("manca {k}: usa tests/zitadel/prova.sh"))
}

/// Ognuno ha la sua cartella, come su computer diversi.
fn computer(who: &str) {
    std::env::set_var("PROJ_HOME", std::env::temp_dir().join(format!("proj-zitadel-{}-{who}", std::process::id())));
}

fn moment(token: &str) -> u64 {
    use base64::prelude::*;
    let claims = BASE64_URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap();
    serde_json::from_slice::<serde_json::Value>(&claims).unwrap()["auth_time"].as_u64().unwrap_or(0)
}

async fn enter(addr: &str, who: &str) {
    computer(who);
    let who = who.to_string();
    let browse = move |url: &str| {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/zitadel/accedi.mjs");
        std::process::Command::new("node").args([script, url, &who]).spawn().map(drop).map_err(|e| e.to_string())
    };
    login::sign_in(addr, None, false, browse).await.unwrap();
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

async fn act(l: &Lobby, act: Act) -> Desk {
    let (desk, message, ok) = answer(l, act.clone()).await;
    assert!(ok, "{act:?}: {message}");
    desk.unwrap()
}

async fn answer(l: &Lobby, act: Act) -> (Option<Desk>, String, bool) {
    l.forget_ruled();
    l.ask(Ask::Admin { act });
    let s = until(l, "amministrazione", |s| s.ruled.is_some()).await;
    let (message, ok) = s.ruled.unwrap();
    (s.desk, message, ok)
}

/// Le organizzazioni, con le API vere e un account di servizio che può solo quello.
async fn persone(anna: &Lobby, dario: &Lobby) {
    let own = String::new;
    until(anna, "anna amministra", |s| s.office.admin).await;
    let d = act(anna, Act::List { org: own() }).await;
    assert!(d.owner && d.companies.len() == 2, "{d:?}");
    let other = d.companies.iter().find(|c| !c.main).unwrap().id.clone();
    // L'amministratore di Zitadel non si tocca da qui.
    assert!(d.people.iter().any(|p| p.locked && p.id != var("ZITADEL_ANNA")), "{d:?}");
    assert!(!answer(dario, Act::List { org: own() }).await.2);

    let on = true;
    act(anna, Act::SetAdmin { org: other, user: var("ZITADEL_DARIO"), on }).await;
    until(dario, "dario amministra", |s| s.office.admin).await;
    let new = |org, email: &str| Act::AddPerson {
        org,
        name: "Gina".into(),
        surname: "Nuova".into(),
        email: email.into(),
        admin: true,
    };
    let d = act(dario, new(own(), "gina@example.com")).await;
    assert!(!d.owner && d.people.len() == 2, "{d:?}");
    let gina = d.people.iter().find(|p| p.name == "Gina Nuova").unwrap().clone();
    assert!(gina.admin && gina.enters && gina.waiting && gina.active, "{gina:?}");
    assert!(answer(dario, new(own(), "gina@example.com")).await.1.contains("c'è già"));
    let theft = Act::Active { org: own(), user: var("ZITADEL_BRUNO"), on: false };
    assert!(answer(dario, theft).await.1.contains("non è nella tua"));
    let user = || gina.id.clone();
    act(dario, Act::Invite { org: own(), user: user() }).await;
    let d = act(dario, Act::SetAdmin { org: own(), user: user(), on: false }).await;
    assert!(d.people.iter().any(|p| p.id == gina.id && !p.admin && p.enters));
    let d = act(dario, Act::Active { org: own(), user: user(), on: false }).await;
    assert!(d.people.iter().any(|p| p.id == gina.id && !p.active));
    act(dario, Act::Active { org: own(), user: user(), on: true }).await;
    let d = act(dario, Act::Remove { org: own(), user: user(), confirm: gina.name.clone() }).await;
    assert_eq!(d.people.len(), 1);

    let d = act(anna, Act::AddCompany { name: "Terza azienda".into() }).await;
    let third = d.companies.iter().find(|c| c.name == "Terza azienda").unwrap().id.clone();
    let d = act(anna, new(third.clone(), "primo@example.com")).await;
    assert!(d.org == third && d.people.len() == 1 && d.people[0].admin);
    let d = act(anna, Act::RemoveCompany { org: third, confirm: "Terza azienda".into() }).await;
    assert_eq!(d.companies.len(), 2);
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
    let token = relay::Secret(var("ZITADEL_SERVICE"));
    let zitadel = Some(relay::admin::Zitadel { token, project: var("ZITADEL_PROJECT") });
    let cfg = relay::Config { zitadel, oidc: Some(oidc), recheck: short, linger: short, ..Default::default() };
    tokio::spawn(relay::serve(l, cfg, std::future::pending()));

    enter(&addr, "anna").await;
    // Il token di rinnovo vale una volta sola: il secondo giro prova che si salva quello nuovo.
    let (one, two) = (login::refresh(&addr).await.unwrap(), login::refresh(&addr).await.unwrap());
    assert!(one.fresh() && two.fresh());
    // Il momento dell'accesso resta lo stesso ai rinnovi: serve a scollegare un dispositivo perso.
    assert!(moment(&one.id) > 0 && moment(&one.id) == moment(&two.id));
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

    anna.ask(Ask::Share { title: "Codice".into(), only: vec![], group: None });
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

    persone(&anna, &dario).await;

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
    let mut all = std::fs::read_dir(login::folder()).unwrap().flatten();
    let file = all.find(|f| f.file_name().to_string_lossy().starts_with("accesso-")).unwrap().path();
    let old = std::fs::read(&file).unwrap();
    login::sign_out(&addr);
    tokio::time::sleep(Duration::from_secs(2)).await;
    std::fs::write(&file, old).unwrap();
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
}
