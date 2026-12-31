use fakeoidc::Fake;
use futures_util::{SinkExt, StreamExt};
use relay::client::{connect, dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use relay::Config;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::time::timeout;
use video::proto::{Role, Shape, ShapeKind};
use video::team::*;

const APP: &str = "app";

async fn start(role: Option<&str>) -> (String, Arc<Fake>) {
    server(role, Config::default()).await
}

async fn server(role: Option<&str>, cfg: Config) -> (String, Arc<Fake>) {
    generic(Oidc { role: role.map(String::from), ..Default::default() }, cfg).await
}

/// Con i campi di un provider qualsiasi.
async fn generic(oidc: Oidc, cfg: Config) -> (String, Arc<Fake>) {
    let fake = Fake::start(0).await;
    let oidc = Oidc { issuer: fake.issuer.clone(), client_id: APP.into(), web_client_id: "web".into(), ..oidc };
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let cfg = Config { oidc: Some(oidc), grace: Duration::from_millis(300), ..cfg };
    tokio::spawn(relay::serve(l, cfg, std::future::pending()));
    (addr, fake)
}

async fn hello(addr: &str, (id_token, access_token): (String, String), device: &str, kind: Kind) -> Socket {
    let mut ws = dial(&format!("ws://{addr}/team"), 1 << 20).await.unwrap();
    let h = Ask::Hello {
        version: TEAM_VERSION,
        level: LEVEL,
        id_token,
        access_token,
        device: device.into(),
        kind,
        name: "portatile".into(),
        web: false,
    };
    ask(&mut ws, h).await;
    ws
}

async fn window(addr: &str, fake: &Fake, who: &str) -> (Socket, u32) {
    let mut ws = hello(addr, fake.login(who, APP), who, Kind::Window).await;
    match tell(&mut ws, |m| matches!(m, Tell::Welcome { .. })).await {
        Tell::Welcome { me, .. } => (ws, me.id),
        _ => unreachable!(),
    }
}

async fn ask(ws: &mut Socket, a: Ask) {
    ws.send(Message::text(json(&a))).await.unwrap();
}

async fn tell(ws: &mut Socket, want: impl Fn(&Tell) -> bool) -> Tell {
    timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await.expect("chiuso").unwrap() {
                Message::Text(t) => {
                    let m: Tell = parse(&t).unwrap();
                    if want(&m) {
                        return m;
                    }
                }
                Message::Close(_) => panic!("chiuso"),
                _ => {}
            }
        }
    })
    .await
    .expect("messaggio mai arrivato")
}

async fn shares(ws: &mut Socket, want: impl Fn(&[Share]) -> bool) -> Vec<Share> {
    match tell(ws, |m| matches!(m, Tell::Shares { shares } if want(shares))).await {
        Tell::Shares { shares } => shares,
        _ => unreachable!(),
    }
}

/// Niente di `want` entro poco.
async fn silent(ws: &mut Socket, want: impl Fn(&Message) -> bool) {
    let r = timeout(Duration::from_millis(400), async {
        loop {
            let m = ws.next().await.unwrap().unwrap();
            if want(&m) {
                return m;
            }
        }
    });
    if let Ok(m) = r.await {
        panic!("non doveva arrivare: {m:?}");
    }
}

/// Chiede di trasmettere e apre davvero la stanza.
async fn go_live(addr: &str, ws: &mut Socket, only: Vec<String>) -> (u32, Socket) {
    ask(ws, Ask::Share { title: "Schermo".into(), only, group: None }).await;
    let Tell::Granted { share, room, pin, key } = tell(ws, |m| matches!(m, Tell::Granted { .. })).await else {
        unreachable!()
    };
    let video = connect(addr, Role::Publisher, &room, &pin, &key).await.unwrap();
    shares(ws, |s| s.iter().any(|s| s.id == share)).await;
    (share, video)
}

#[tokio::test]
async fn chi_trasmette_compare_a_tutti_e_sparisce_alla_fine() {
    let (addr, fake) = start(None).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut bruno, _) = window(&addr, &fake, "bruno").await;
    let (mut dario, _) = window(&addr, &fake, "dario").await;
    tell(&mut anna, |m| matches!(m, Tell::People { people } if people.len() == 2)).await;

    let (id, video) = go_live(&addr, &mut anna, vec![]).await;
    let s = shares(&mut bruno, |s| !s.is_empty()).await;
    assert_eq!((s[0].id, s[0].by.name.as_str()), (id, "Anna Prova"));
    connect(&addr, Role::Viewer, &s[0].room, &s[0].pin, "").await.unwrap();
    // Un'altra organizzazione non vede né persone né schermi.
    silent(&mut dario, |m| m.to_string().contains("Anna") || m.to_string().contains("team-")).await;

    drop(video);
    shares(&mut bruno, |s| s.is_empty()).await;
}

#[tokio::test]
async fn accessi_falsi_respinti() {
    let (addr, fake) = start(Some("schermo")).await;
    let ok = fake.login("anna", APP);
    let head = json!({ "alg": "RS256", "kid": "k1" });
    let with = |k: &str, v: serde_json::Value| {
        let mut c = fake.claims("anna", APP);
        c[k] = v;
        (fake.sign(head.clone(), c), ok.1.clone())
    };
    let body = ok.0.split('.').nth(1).unwrap();
    let none = format!("eyJhbGciOiJub25lIn0.{body}.");
    let mut broken = ok.0.clone();
    broken.replace_range(broken.len() - 20..broken.len() - 10, "AAAAAAAAAA");
    for (what, tokens, again) in [
        ("altra app", fake.login("anna", "altra-app"), true),
        ("scaduto", with("exp", json!(1000)), true),
        ("emittente", with("iss", json!("https://male.example")), true),
        ("azp", with("azp", json!("altra-app")), true),
        ("senza firma", (none, ok.1.clone()), true),
        ("firma rotta", (broken, ok.1.clone()), true),
        ("utente diverso", (ok.0.clone(), fake.login("bruno", APP).1), true),
        ("access token inventato", (ok.0.clone(), "x".into()), true),
        ("ruolo mancante", fake.login("carla", APP), false),
    ] {
        let mut ws = hello(&addr, tokens, "d", Kind::Window).await;
        match tell(&mut ws, |_| true).await {
            Tell::Error { again: a, .. } => assert_eq!(a, again, "{what}"),
            m => panic!("{what}: {m:?}"),
        }
    }
    window(&addr, &fake, "anna").await;
}

#[tokio::test]
async fn senza_permesso_non_si_trasmette() {
    let (addr, fake) = start(None).await;
    assert!(connect(&addr, Role::Publisher, "mia", "1", "").await.is_err());
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    ask(&mut anna, Ask::Share { title: "x".into(), only: vec![], group: None }).await;
    let Tell::Granted { room, pin, key, .. } = tell(&mut anna, |m| matches!(m, Tell::Granted { .. })).await else {
        unreachable!()
    };
    assert!(connect(&addr, Role::Publisher, "altra", &pin, &key).await.is_err());
    assert!(connect(&addr, Role::Publisher, &room, &pin, "sbagliata").await.is_err());
    connect(&addr, Role::Publisher, &room, &pin, &key).await.unwrap();
}

#[tokio::test]
async fn schermo_solo_per_alcuni() {
    let (addr, fake) = start(None).await;
    let (mut anna, me) = window(&addr, &fake, "anna").await;
    let mut bruno = hello(&addr, fake.login("bruno", APP), "bruno", Kind::Window).await;
    let Tell::Welcome { me: b, .. } = tell(&mut bruno, |m| matches!(m, Tell::Welcome { .. })).await else {
        unreachable!()
    };
    let (mut carla, _) = window(&addr, &fake, "carla").await;
    // Bruno esce prima dell'inizio: la scelta resta "solo Bruno", non diventa "tutti".
    drop(bruno);
    let (id, _video) = go_live(&addr, &mut anna, vec![b.tag]).await;
    silent(&mut carla, |m| m.to_string().contains("team-")).await;
    let (mut bruno, b) = window(&addr, &fake, "bruno").await;
    shares(&mut bruno, |s| s.len() == 1).await;
    // Nemmeno provando a entrare a caso.
    ask(&mut carla, Ask::Join { share: id }).await;
    silent(&mut carla, |m| m.to_string().contains("team-")).await;
    assert_ne!(me, b);
}

#[tokio::test]
async fn voce_solo_con_il_microfono_aperto() {
    let (addr, fake) = start(None).await;
    let (mut anna, a) = window(&addr, &fake, "anna").await;
    let (mut bruno, b) = window(&addr, &fake, "bruno").await;
    let (mut carla, _) = window(&addr, &fake, "carla").await;
    let (id, _video) = go_live(&addr, &mut anna, vec![]).await;
    for ws in [&mut anna, &mut bruno] {
        ask(ws, Ask::Join { share: id }).await;
    }
    shares(&mut anna, |s| s[0].guests.len() == 2).await;
    let packet = |by| Message::binary(pack_voice(Voice { seq: 7, share: id, by }, &[1, 2, 3]));

    bruno.send(packet(b)).await.unwrap();
    silent(&mut anna, |m| m.is_binary()).await;

    ask(&mut anna, Ask::AskVoice { share: id, person: b }).await;
    tell(&mut bruno, |m| matches!(m, Tell::VoiceAsked { by, .. } if by.id == a)).await;
    ask(&mut bruno, Ask::Mic { share: id, on: true }).await;
    shares(&mut anna, |s| s[0].guests.iter().any(|g| g.person == b && g.mic)).await;
    // Spacciarsi per Anna non serve: il mittente lo scrive il server.
    bruno.send(packet(a)).await.unwrap();
    let got = timeout(Duration::from_secs(3), async {
        loop {
            if let Message::Binary(d) = anna.next().await.unwrap().unwrap() {
                return d;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(unpack_voice(&got).unwrap(), (Voice { seq: 7, share: id, by: b }, &[1u8, 2, 3][..]));
    silent(&mut carla, |m| m.is_binary()).await;
}

#[tokio::test]
async fn controllo_solo_se_concesso() {
    let (addr, fake) = start(None).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut bruno, b) = window(&addr, &fake, "bruno").await;
    let (id, _video) = go_live(&addr, &mut anna, vec![]).await;
    shares(&mut bruno, |s| !s.is_empty()).await;
    ask(&mut bruno, Ask::Join { share: id }).await;
    let input = Input::Text { text: "ciao".into() };
    let act = Ask::Input { share: id, input: input.clone() };
    ask(&mut bruno, act.clone()).await;
    // Non può nemmeno concederselo da solo.
    ask(&mut bruno, Ask::LetControl { share: id, people: vec![b] }).await;
    ask(&mut bruno, act.clone()).await;
    silent(&mut anna, |m| m.to_string().contains("\"did\"")).await;

    ask(&mut bruno, Ask::AskControl { share: id }).await;
    tell(&mut anna, |m| matches!(m, Tell::ControlAsked { by, .. } if by.id == b)).await;
    ask(&mut anna, Ask::LetControl { share: id, people: vec![b] }).await;
    shares(&mut bruno, |s| s[0].control == [b]).await;
    ask(&mut bruno, act.clone()).await;
    assert_eq!(tell(&mut anna, |m| matches!(m, Tell::Did { .. })).await, Tell::Did { share: id, by: b, input });
    // Puntatore e disegni invece sono liberi per chi guarda.
    ask(&mut anna, Ask::Join { share: id }).await;
    shares(&mut anna, |s| s[0].guests.len() == 2).await;
    ask(&mut bruno, Ask::Point { share: id, at: [0.5, 0.5] }).await;
    tell(&mut anna, |m| matches!(m, Tell::Pointed { .. })).await;
    let shape = Shape { kind: ShapeKind::Line, from: [0.0; 2], to: [1.0; 2], color: [255; 4], text: String::new() };
    ask(&mut bruno, Ask::Draw { share: id, shape }).await;
    tell(&mut anna, |m| matches!(m, Tell::Drawn { .. })).await;

    // In più di uno insieme: ognuno vede il puntatore dell'altro, e può rinunciare solo per sé.
    let (mut elena, e) = window(&addr, &fake, "elena").await;
    ask(&mut elena, Ask::Join { share: id }).await;
    shares(&mut anna, |s| s[0].guests.len() == 3).await;
    ask(&mut anna, Ask::LetControl { share: id, people: vec![b, e] }).await;
    shares(&mut elena, |s| s[0].control == [b, e]).await;
    let go = Input::Move { at: [0.2, 0.3] };
    ask(&mut elena, Ask::Input { share: id, input: go.clone() }).await;
    let seen = tell(&mut bruno, |m| matches!(m, Tell::Pointed { .. })).await;
    assert_eq!(seen, Tell::Pointed { share: id, by: e, at: [0.2, 0.3] });
    assert_eq!(tell(&mut anna, |m| matches!(m, Tell::Did { .. })).await, Tell::Did { share: id, by: e, input: go });
    ask(&mut elena, Ask::LetControl { share: id, people: vec![] }).await;
    shares(&mut bruno, |s| s[0].control == [b]).await;
    ask(&mut elena, act.clone()).await;
    silent(&mut anna, |m| m.to_string().contains("\"did\"")).await;

    ask(&mut anna, Ask::LetControl { share: id, people: vec![] }).await;
    shares(&mut bruno, |s| s[0].control.is_empty()).await;
    ask(&mut bruno, act).await;
    silent(&mut anna, |m| m.to_string().contains("\"did\"")).await;
}

#[tokio::test]
async fn agente_riceve_solo_il_necessario() {
    let (addr, fake) = start(None).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let mut agent = hello(&addr, fake.login("bruno", APP), "pc", Kind::Agent).await;
    tell(&mut agent, |m| matches!(m, Tell::Window { open: false })).await;
    let (id, _video) = go_live(&addr, &mut anna, vec![]).await;
    shares(&mut agent, |s| s.len() == 1).await;
    // Chi entra, chi parla: all'agente non interessa.
    ask(&mut anna, Ask::Join { share: id }).await;
    let _carla = window(&addr, &fake, "carla").await;
    silent(&mut agent, |m| m.is_text()).await;
    // La finestra dello stesso computer lo mette a riposo, quella di un altro no.
    let _altrove = hello(&addr, fake.login("bruno", APP), "portatile", Kind::Window).await;
    silent(&mut agent, |m| m.is_text()).await;
    let _qui = hello(&addr, fake.login("bruno", APP), "pc", Kind::Window).await;
    tell(&mut agent, |m| matches!(m, Tell::Window { open: true })).await;
}

#[tokio::test]
async fn accesso_scaduto_scollega() {
    let (addr, fake) = start(None).await;
    *fake.ttl.lock().unwrap() = 1;
    let mut ws = hello(&addr, fake.login("anna", APP), "pc", Kind::Agent).await;
    tell(&mut ws, |m| matches!(m, Tell::Error { again: true, .. })).await;
    fake.revoke("bruno");
}

async fn closes(mut ws: Socket, what: &str) {
    let end = async { while matches!(ws.next().await, Some(Ok(m)) if !m.is_close()) {} };
    timeout(Duration::from_secs(8), end).await.unwrap_or_else(|_| panic!("ancora aperto: {what}"));
}

#[tokio::test]
async fn chi_perde_l_accesso_perde_anche_il_video() {
    let short = Duration::from_millis(400);
    let (addr, fake) = server(None, Config { recheck: short, linger: short, ..Config::default() }).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut bruno, b) = window(&addr, &fake, "bruno").await;
    let (_, video) = go_live(&addr, &mut anna, vec![]).await;
    let s = shares(&mut bruno, |s| !s.is_empty()).await.remove(0);
    // Chi guarda senza dirlo compare lo stesso.
    let watching = connect(&addr, Role::Viewer, &s.room, &s.pin, "").await.unwrap();
    shares(&mut anna, |s| s[0].guests.iter().any(|g| g.person == b)).await;
    fake.revoke("bruno");
    closes(watching, "chi guarda").await;
    assert!(connect(&addr, Role::Viewer, &s.room, &s.pin, "").await.is_err());
    fake.revoke("anna");
    closes(video, "chi trasmette").await;
}

#[tokio::test]
async fn il_pin_di_uno_non_vale_per_una_stanza_che_non_vede() {
    let (addr, fake) = start(None).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut dario, _) = window(&addr, &fake, "dario").await;
    let (_, _a) = go_live(&addr, &mut anna, vec![]).await;
    let (_, _d) = go_live(&addr, &mut dario, vec![]).await;
    ask(&mut anna, Ask::Share { title: "x".into(), only: vec!["nessuno".into()], group: None }).await;
    let Tell::Granted { room, pin, .. } = tell(&mut anna, |m| matches!(m, Tell::Granted { .. })).await else {
        unreachable!()
    };
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut dario, _) = window(&addr, &fake, "dario").await;
    let a = shares(&mut anna, |s| !s.is_empty()).await.remove(0);
    let d = shares(&mut dario, |s| !s.is_empty()).await.remove(0);
    assert!(connect(&addr, Role::Viewer, &a.room, &d.pin, "").await.is_err());
    assert!(connect(&addr, Role::Viewer, &room, &pin, "").await.is_err());
    connect(&addr, Role::Viewer, &a.room, &a.pin, "").await.unwrap();
    // I numeri sono casuali: dopo un riavvio non indicano lo schermo di un altro.
    assert_ne!(a.id.abs_diff(d.id), 1);
}

#[tokio::test]
async fn uno_solo_non_inonda_tutti() {
    let (addr, fake) = start(None).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut bruno, _) = window(&addr, &fake, "bruno").await;
    let (id, _video) = go_live(&addr, &mut anna, vec![]).await;
    shares(&mut bruno, |s| !s.is_empty()).await;
    for _ in 0..150 {
        ask(&mut bruno, Ask::Join { share: id }).await;
        ask(&mut bruno, Ask::Leave { share: id }).await;
    }
    let mut n = 0;
    let _ = timeout(Duration::from_secs(1), async {
        while anna.next().await.is_some() {
            n += 1;
        }
    })
    .await;
    assert!((1..160).contains(&n), "{n} messaggi");
}

#[tokio::test]
async fn un_provider_che_non_e_zitadel() {
    let oidc = |team: &str, role: &str| Oidc {
        role: Some(role.into()),
        role_claim: Some("groups".into()),
        team_claim: Some(team.into()),
        ..Default::default()
    };
    let (addr, fake) = generic(oidc("tenant", "tutti"), Config::default()).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (_bruno, _) = window(&addr, &fake, "bruno").await;
    let (_dario, _) = window(&addr, &fake, "dario").await;
    tell(&mut anna, |m| matches!(m, Tell::People { people } if people.len() == 2)).await;
    silent(&mut anna, |m| m.to_string().contains("Dario")).await;

    let (addr, fake) = generic(oidc("*", "tutti"), Config::default()).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (_dario, _) = window(&addr, &fake, "dario").await;
    tell(&mut anna, |m| matches!(m, Tell::People { people } if people.len() == 2)).await;

    // Gruppo mancante, o campo del team che non esiste: non si entra.
    for (team, role) in [("tenant", "capi"), ("inesistente", "tutti")] {
        let (addr, fake) = generic(oidc(team, role), Config::default()).await;
        let mut ws = hello(&addr, fake.login("anna", APP), "pc", Kind::Window).await;
        tell(&mut ws, |m| matches!(m, Tell::Error { again: false, .. })).await;
    }
}

#[tokio::test]
async fn link_aperto_a_tutti_finche_chi_trasmette_vuole() {
    let (addr, fake) = start(None).await;
    let (mut anna, _) = window(&addr, &fake, "anna").await;
    let (mut bruno, _) = window(&addr, &fake, "bruno").await;
    let (share, _video) = go_live(&addr, &mut anna, vec![]).await;
    let room = shares(&mut bruno, |s| !s.is_empty()).await[0].room.clone();
    let pin = async |ws: &mut Socket, on: bool| {
        ask(ws, Ask::OpenLink { share, on }).await;
        match tell(ws, |m| matches!(m, Tell::Link { .. })).await {
            Tell::Link { pin, .. } => pin,
            _ => unreachable!(),
        }
    };
    assert!(connect(&addr, Role::Viewer, &room, "", "").await.is_err());

    // Solo chi trasmette può aprirlo, e gli altri non lo ricevono.
    ask(&mut bruno, Ask::OpenLink { share, on: true }).await;
    silent(&mut bruno, |m| m.to_string().contains("link")).await;
    let first = pin(&mut anna, true).await.unwrap();
    assert_eq!(pin(&mut anna, true).await.as_ref(), Some(&first));
    let guest = connect(&addr, Role::Viewer, &room, &first, "").await.unwrap();
    // Il link fa guardare, non trasmettere.
    assert!(connect(&addr, Role::Publisher, &room, &first, "").await.is_err());

    assert_eq!(pin(&mut anna, false).await, None);
    closes(guest, "chi guarda dal link").await;
    assert!(connect(&addr, Role::Viewer, &room, &first, "").await.is_err());
    let second = pin(&mut anna, true).await.unwrap();
    assert_ne!(first, second);
    assert!(connect(&addr, Role::Viewer, &room, &first, "").await.is_err());
    connect(&addr, Role::Viewer, &room, &second, "").await.unwrap();
}

/// Le app della 0.3 non dicono il livello, e possono arrivare messaggi di versioni future.
#[tokio::test]
async fn versioni_diverse_si_capiscono() {
    let (addr, fake) = start(None).await;
    let first = |version: u32, extra: &str| {
        let (id, access) = fake.login("anna", APP);
        format!(
            r#"{{"t":"hello","version":{version},"id_token":"{id}","access_token":"{access}","device":"a","kind":"window"{extra}}}"#
        )
    };
    for extra in ["", r#","level":99,"novita":{"a":[1]}"#] {
        let mut ws = dial(&format!("ws://{addr}/team"), 1 << 20).await.unwrap();
        ws.send(Message::text(first(TEAM_VERSION, extra))).await.unwrap();
        let w = tell(&mut ws, |m| matches!(m, Tell::Welcome { .. })).await;
        assert!(matches!(w, Tell::Welcome { level: LEVEL, .. }));
        // Una richiesta sconosciuta si ignora, quella dopo funziona.
        ws.send(Message::text(r#"{"t":"teletrasporto","dove":1}"#)).await.unwrap();
        ask(&mut ws, Ask::Share { title: "Schermo".into(), only: vec![], group: None }).await;
        tell(&mut ws, |m| matches!(m, Tell::Granted { .. })).await;
    }
    for (version, who) in [(TEAM_VERSION - 1, "app è troppo vecchia"), (TEAM_VERSION + 1, "server è troppo vecchio")]
    {
        let mut ws = dial(&format!("ws://{addr}/team"), 1 << 20).await.unwrap();
        ws.send(Message::text(first(version, ""))).await.unwrap();
        let e = tell(&mut ws, |m| matches!(m, Tell::Error { .. })).await;
        assert!(matches!(&e, Tell::Error { message, again: false, .. } if message.contains(who)), "{e:?}");
    }
    // Un tipo di messaggio nuovo non fa perdere quello che lo contiene.
    let new = r#"{"t":"said","n":7,"said":{"id":"x","from":{"tag":"a","name":"A"},"to":"b","at":1,"body":{"k":"ologramma","dati":[1,2]}}}"#;
    let Ok(Tell::Said { n: 7, said }) = parse(new) else { panic!("non si legge") };
    assert_eq!(said.body, video::chat::Body::New);
}

#[tokio::test]
async fn l_app_si_scarica_dal_server() {
    let dir = std::env::temp_dir().join(format!("rustrovo-app-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (addr, fake) = server(None, Config { apps: Some(dir.clone()), ..Config::default() }).await;
    let get = async |p: &str| {
        let r = relay::oidc::http().get(format!("http://{addr}{p}")).send().await.unwrap();
        (r.status().as_u16(), r.text().await.unwrap())
    };
    assert_eq!(get("/app").await.0, 404);
    let name = "proj-linux-amd64.tar.gz";
    std::fs::write(dir.join(name), "programma").unwrap();
    std::fs::write(dir.join("segreto"), "no").unwrap();
    std::fs::write(dir.join("SHA256SUMS"), format!("{}  {name}\n", "0f".repeat(32))).unwrap();
    std::fs::write(dir.join("versione.txt"), "v9.8.7").unwrap();
    let (code, page) = get("/app").await;
    assert!(code == 200 && page.contains("Rustrovo 9.8.7") && page.contains(&"0f".repeat(32)), "{page}");
    assert_eq!(get(&format!("/app/{name}")).await, (200, "programma".into()));
    for p in ["/app/segreto", "/app/SHA256SUMS", "/app/..%2Fsegreto", "/app/proj-win-amd64.zip"] {
        assert_eq!(get(p).await.0, 404, "{p}");
    }
    let mut ws = hello(&addr, fake.login("anna", APP), "a", Kind::Window).await;
    tell(&mut ws, |m| matches!(m, Tell::Welcome { app, .. } if app == "9.8.7")).await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Entra da un dispositivo e apre la posta: da lì arriva l'elenco dei dispositivi.
async fn plug(addr: &str, login: (String, String), device: &str) -> Socket {
    let mut ws = hello(addr, login, device, Kind::Window).await;
    tell(&mut ws, |m| matches!(m, Tell::Welcome { .. })).await;
    ask(&mut ws, Ask::Inbox { keeps: false }).await;
    ws
}

async fn devices(ws: &mut Socket, want: impl Fn(&[video::chat::Device]) -> bool) -> Vec<video::chat::Device> {
    match tell(ws, |m| matches!(m, Tell::Office { office } if want(&office.devices))).await {
        Tell::Office { office } => office.devices,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn un_dispositivo_perso_non_rientra() {
    let (addr, fake) = start(None).await;
    let (mut casa, mut perso) = (
        plug(&addr, fake.login_at("anna", APP, 10), "casa").await,
        plug(&addr, fake.login_at("anna", APP, 20), "perso").await,
    );
    let all = devices(&mut casa, |d| d.len() == 2 && d.iter().all(|d| d.online)).await;
    assert!(all[0].here && !all[1].here && all[0].name.ends_with("-portatile"), "{all:?}");
    let lost = all[1].id.clone();

    ask(&mut casa, Ask::Rename { device: lost.clone(), name: "ufficio".into() }).await;
    devices(&mut casa, |d| d.iter().any(|d| d.name == "ufficio")).await;
    // Un altro non può toccarlo, e il proprio non si stacca da qui.
    let mut bruno = plug(&addr, fake.login("bruno", APP), "b").await;
    ask(&mut bruno, Ask::Unplug { device: lost.clone() }).await;
    ask(&mut casa, Ask::Unplug { device: all[0].id.clone() }).await;
    tell(&mut casa, |m| matches!(m, Tell::Notice { .. })).await;
    silent(&mut perso, |m| matches!(m, Message::Text(t) if t.contains("\"cut\":true"))).await;

    let (share, _video) = go_live(&addr, &mut perso, vec![]).await;
    shares(&mut casa, |s| s.iter().any(|s| s.id == share)).await;
    ask(&mut casa, Ask::Unplug { device: lost }).await;
    tell(&mut perso, |m| matches!(m, Tell::Error { cut: true, again: false, .. })).await;
    // L'elenco dei dispositivi arriva prima di quello degli schermi.
    devices(&mut casa, |d| d.len() == 1).await;
    shares(&mut casa, |s| s.is_empty()).await;

    // Né col suo codice, né con un altro ma con lo stesso accesso rinnovato.
    for (device, since) in [("perso", 20), ("perso", 30), ("finto", 20)] {
        let mut ws = hello(&addr, fake.login_at("anna", APP, since), device, Kind::Window).await;
        tell(&mut ws, |m| matches!(m, Tell::Error { cut: true, .. })).await;
    }
    // Con la password e un codice nuovo sì.
    plug(&addr, fake.login_at("anna", APP, 40), "nuovo").await;
    devices(&mut casa, |d| d.len() == 2).await;
}

#[tokio::test]
async fn la_stessa_persona_in_chiamata_con_due_dispositivi() {
    let (addr, fake) = start(None).await;
    let mut pc = plug(&addr, fake.login("anna", APP), "pc").await;
    let mut tel = plug(&addr, fake.login("anna", APP), "tel").await;
    let mut bruno = plug(&addr, fake.login("bruno", APP), "b").await;
    async fn call(ws: &mut Socket, n: usize) -> video::chat::Call {
        let full = |m: &Tell| matches!(m, Tell::Calls { calls } if calls.first().is_some_and(|c| c.people.len() == n));
        match tell(ws, full).await {
            Tell::Calls { calls } => calls[0].clone(),
            _ => unreachable!(),
        }
    }
    ask(&mut pc, Ask::Call { title: "Prova".into(), only: vec![], meeting: None }).await;
    let one = call(&mut bruno, 1).await;
    assert_eq!((one.people[0].seat(), one.people[0].label()), (one.people[0].person, one.people[0].name.clone()));
    ask(&mut tel, Ask::Join { share: one.id }).await;
    ask(&mut bruno, Ask::Join { share: one.id }).await;
    let (p, t, b) = (call(&mut pc, 3).await, call(&mut tel, 3).await, call(&mut bruno, 3).await);
    let mine = |c: &video::chat::Call| {
        let all: Vec<u32> = c.people.iter().filter(|p| p.seat.mine).map(|p| p.seat()).collect();
        assert_eq!(all.len(), 1);
        all[0]
    };
    let (p, t, b) = (mine(&p), mine(&t), (mine(&b), b));
    assert!(p != t && t != b.0 && p == one.people[0].person);
    assert!(b.1.people.iter().filter(|x| x.person == p).all(|x| x.label().contains(" · ")));

    // Ognuno ha il suo microfono, e si sente da che posto parla.
    ask(&mut tel, Ask::Mic { share: one.id, on: true }).await;
    let heard = tell(&mut bruno, |m| matches!(m, Tell::Calls { calls } if calls[0].people.iter().any(|p| p.mic))).await;
    let Tell::Calls { calls } = heard else { unreachable!() };
    assert_eq!(calls[0].people.iter().filter(|p| p.mic).map(|p| p.seat()).collect::<Vec<_>>(), [t]);
    let packet = pack_voice(Voice { seq: 1, share: one.id, by: 0 }, &[1, 2, 3]);
    tel.send(Message::binary(packet)).await.unwrap();
    for ws in [&mut bruno, &mut pc] {
        let v = timeout(Duration::from_secs(5), async {
            loop {
                if let Message::Binary(b) = ws.next().await.unwrap().unwrap() {
                    return unpack_voice(&b).unwrap().0.by;
                }
            }
        });
        assert_eq!(v.await.unwrap(), t);
    }
    // Chi rientra dallo stesso computer riprende il suo posto, senza lasciarne uno vuoto.
    let mut again = plug(&addr, fake.login("anna", APP), "tel").await;
    ask(&mut again, Ask::Join { share: one.id }).await;
    let seated = |m: &Tell| matches!(m, Tell::Calls { calls } if calls[0].people.iter().any(|p| p.seat.mine));
    let Tell::Calls { calls } = tell(&mut again, seated).await else { unreachable!() };
    assert!(mine(&calls[0]) != p && calls[0].people.len() == 3);
}
