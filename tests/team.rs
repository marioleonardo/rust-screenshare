//! Dal login alla voce, con il server vero e uno Zitadel finto.

use fakeoidc::Fake;
use futures_util::{SinkExt, StreamExt};
use relay::client::{connect, dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use screenshare::login::{self, Failure};
use screenshare::team::{Lobby, Phase, Remote, State, Wants};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use video::proto::Role;
use video::team::*;

/// La cartella delle preferenze è una per processo: una prova alla volta.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn server() -> (String, Arc<Fake>) {
    let dir = std::env::temp_dir().join(format!("proj-prove-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("PROJ_HOME", &dir);
    let fake = Fake::start(0).await;
    let oidc = Oidc {
        issuer: fake.issuer.clone(),
        client_id: "app".into(),
        web_client_id: "web".into(),
        ..Default::default()
    };
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let grace = Duration::from_millis(300);
    let cfg = relay::Config { oidc: Some(oidc), grace, recheck: Duration::from_secs(1), ..Default::default() };
    tokio::spawn(relay::serve(l, cfg, std::future::pending()));
    (addr, fake)
}

/// Il browser di chi accede.
fn browser(who: &str) -> impl FnOnce(&str) -> Result<(), String> {
    let who = who.to_string();
    move |url| {
        let url = format!("{url}&login_hint={who}");
        tokio::spawn(async move {
            relay::client::tls();
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            http.get(url).send().await.unwrap().error_for_status().unwrap();
        });
        Ok(())
    }
}

fn lobby(addr: &str, kind: Kind) -> Lobby {
    Lobby::start(addr.into(), "pc".into(), kind, Arc::new(|| {}))
}

async fn until(l: &Lobby, what: &str, ok: impl Fn(&State) -> bool) -> State {
    let start = Instant::now();
    loop {
        let s = l.state();
        if ok(&s) {
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(8), "{what}: {:?}", s.phase);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Un collega senza app: solo il protocollo.
async fn peer(addr: &str, fake: &Fake, who: &str) -> Socket {
    let (id_token, access_token) = fake.login(who, "app");
    let mut ws = dial(&format!("{}/team", addr.replace("http", "ws")), 1 << 20).await.unwrap();
    let kind = Kind::Window;
    let h = Ask::Hello {
        version: TEAM_VERSION,
        level: LEVEL,
        id_token,
        access_token,
        device: who.into(),
        kind,
        name: "portatile".into(),
        web: false,
    };
    ws.send(Message::text(json(&h))).await.unwrap();
    ws
}

async fn say(ws: &mut Socket, a: Ask) {
    ws.send(Message::text(json(&a))).await.unwrap();
}

async fn hear<T>(ws: &mut Socket, f: impl Fn(Tell) -> Option<T>) -> T {
    let find = async {
        loop {
            if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
                if let Some(v) = parse(&t).ok().and_then(&f) {
                    return v;
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), find).await.expect("messaggio mai arrivato")
}

/// Dove sta il token salvato.
fn secret() -> std::path::PathBuf {
    let mut all = std::fs::read_dir(login::folder()).unwrap().flatten();
    all.find(|f| f.file_name().to_string_lossy().starts_with("accesso-")).unwrap().path()
}

#[tokio::test(flavor = "multi_thread")]
async fn accesso_rinnovo_e_uscita() {
    let _one = ONE.lock().await;
    let (addr, fake) = server().await;
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
    login::sign_in(&addr, None, false, browser("anna")).await.unwrap();
    // Finestra e agente si rinnovano insieme, con un token che vale una volta sola.
    let all = (0..6).map(|_| {
        let a = addr.clone();
        tokio::spawn(async move { login::refresh(&a).await.map(|t| t.fresh()) })
    });
    for t in all.collect::<Vec<_>>() {
        assert_eq!(t.await.unwrap(), Ok(true));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(secret()).unwrap().permissions().mode();
        assert_eq!(m & 0o077, 0, "il segreto è leggibile da altri");
    }
    fake.revoke("anna");
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
    login::sign_in(&addr, None, false, browser("anna")).await.unwrap();
    // Un provider diverso da quello scelto non apre nemmeno il browser.
    let never = |_: &str| panic!("browser aperto");
    assert!(login::sign_in(&addr, Some(("https://altrove.example", "app")), false, never).await.is_err());
    let never = |_: &str| panic!("browser aperto");
    assert!(login::sign_in(&addr, Some((&fake.issuer, "altra")), false, never).await.is_err());
    assert_eq!(login::ask(&addr).await.unwrap(), (fake.issuer.clone(), "app".to_string()));
    // Se il server indica un altro Zitadel, il token salvato non parte.
    let file = secret();
    let mine = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, mine.replace(&fake.issuer, "https://altrove.example")).unwrap();
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
    std::fs::write(&file, &mine).unwrap();
    assert!(login::refresh(&addr).await.is_ok(), "il token era stato usato");
    let mine = std::fs::read_to_string(&file).unwrap();
    login::sign_out(&addr);
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
    // Uscire annulla l'accesso anche in Zitadel, non solo qui.
    tokio::time::sleep(Duration::from_millis(500)).await;
    std::fs::write(&file, mine).unwrap();
    assert_eq!(login::refresh(&addr).await.err(), Some(Failure::Login));
    // Un token non deve mai viaggiare in chiaro.
    assert!(login::base("http://esempio.it").is_err());
    assert_eq!(login::base("esempio.it/").unwrap(), "https://esempio.it");
}

#[tokio::test(flavor = "multi_thread")]
async fn il_microfono_non_si_apre_da_solo() {
    let _one = ONE.lock().await;
    let (addr, fake) = server().await;
    login::sign_in(&addr, None, false, browser("anna")).await.unwrap();
    let anna = lobby(&addr, Kind::Window);
    let me = until(&anna, "collegata", |s| s.phase == Phase::Online).await.me.unwrap();
    let mut bruno = peer(&addr, &fake, "bruno").await;
    say(&mut bruno, Ask::Share { title: "Codice".into(), only: vec![], group: None }).await;
    let (share, room, pin, key) = hear(&mut bruno, |t| match t {
        Tell::Granted { share, room, pin, key } => Some((share, room, pin, key)),
        _ => None,
    })
    .await;
    let _video = connect(&addr, Role::Publisher, &room, &pin, &key).await.unwrap();
    until(&anna, "schermo in elenco", |s| s.shares.len() == 1).await;
    say(&mut bruno, Ask::Join { share }).await;
    anna.join(share, true);

    // Bruno parla: ad Anna arriva, e si vede chi è.
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    until(&anna, "entrata", |s| s.shares[0].guests.len() == 2).await;
    say(&mut bruno, Ask::Mic { share, on: true }).await;
    for seq in 0..20 {
        let p = enc.encode_vec_float(&[0.1; SAMPLES], MAX_VOICE).unwrap();
        bruno.send(Message::binary(pack_voice(Voice { seq, share, by: 0 }, &p))).await.unwrap();
    }
    let s = until(&anna, "voce", |s| !s.talking.is_empty()).await;
    assert_eq!(s.name(s.talking.keys().next().unwrap().1), "Bruno Prova");

    // L'invito a parlare è solo una domanda.
    say(&mut bruno, Ask::AskVoice { share, person: me.id }).await;
    let s = until(&anna, "invito", |s| !s.requests.is_empty()).await;
    assert_eq!(s.requests[0].wants, Wants::Voice);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(anna.state().mic, None);
    assert!(!anna.voice_status().mic);
    let open = |s: &Share| s.guests.iter().any(|g| g.person == me.id && g.mic);
    assert!(!anna.state().shares.iter().any(open));

    anna.mic(Some(share));
    anna.answered(&s.requests[0]);
    until(&anna, "microfono", |s| s.shares.iter().any(open) && s.requests.is_empty()).await;
    anna.mic(None);
    until(&anna, "microfono chiuso", |s| !s.shares.iter().any(open)).await;
    // Se mi tolgono l'accesso il microfono non resta aperto.
    anna.mic(Some(share));
    fake.revoke("anna");
    until(&anna, "fuori", |s| s.phase == Phase::Login && s.mic.is_none()).await;
    let start = Instant::now();
    while anna.voice_status().mic {
        assert!(start.elapsed() < Duration::from_secs(3), "microfono ancora aperto");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn comandi_solo_dopo_il_mio_permesso() {
    let _one = ONE.lock().await;
    let (addr, fake) = server().await;
    login::sign_in(&addr, None, false, browser("anna")).await.unwrap();
    let anna = lobby(&addr, Kind::Window);
    until(&anna, "collegata", |s| s.phase == Phase::Online).await;
    anna.ask(Ask::Share { title: "x".into(), only: vec![], group: None });
    let g = until(&anna, "permesso", |s| s.granted.is_some()).await.granted.unwrap();
    let _video = connect(&addr, Role::Publisher, &g.room, &g.pin, &g.key).await.unwrap();
    let got = Arc::new(Mutex::new(0));
    let n = got.clone();
    anna.handle(Some((
        g.share,
        Box::new(move |r| {
            if matches!(r, Remote::Input(..)) {
                *n.lock().unwrap() += 1;
            }
        }),
    )));
    let mut bruno = peer(&addr, &fake, "bruno").await;
    let b = hear(&mut bruno, |t| match t {
        Tell::Welcome { me, .. } => Some(me.id),
        _ => None,
    })
    .await;
    say(&mut bruno, Ask::Join { share: g.share }).await;
    let input = Input::Scroll { x: 0, y: 1 };
    say(&mut bruno, Ask::Input { share: g.share, input: input.clone() }).await;
    say(&mut bruno, Ask::AskControl { share: g.share }).await;
    until(&anna, "richiesta", |s| s.requests.iter().any(|r| r.wants == Wants::Control)).await;
    assert_eq!(*got.lock().unwrap(), 0);
    // Se il permesso non l'ho dato io da qui, non vale nemmeno se lo dice il server.
    anna.ask(Ask::LetControl { share: g.share, people: vec![b] });
    until(&anna, "controllo", |s| s.shares.iter().any(|x| x.control == [b])).await;
    say(&mut bruno, Ask::Input { share: g.share, input: input.clone() }).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*got.lock().unwrap(), 0);
    // Il mio permesso vale per una persona sola, qualunque cosa dica il server.
    anna.let_control(g.share, b + 1000, true);
    anna.ask(Ask::LetControl { share: g.share, people: vec![b] });
    let open = anna.control_open(g.share);
    tokio::time::sleep(Duration::from_millis(200)).await;
    say(&mut bruno, Ask::Input { share: g.share, input: input.clone() }).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(*got.lock().unwrap(), 0);
    anna.let_control(g.share, b + 1000, false);
    assert!(!open(b));
    until(&anna, "revoca", |s| s.shares.iter().all(|x| x.control.is_empty())).await;
    anna.let_control(g.share, b, true);
    assert!(open(b) && !open(b + 1));
    tokio::time::sleep(Duration::from_millis(200)).await;
    say(&mut bruno, Ask::Input { share: g.share, input }).await;
    let start = Instant::now();
    while *got.lock().unwrap() == 0 {
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn si_ricollega_e_si_ferma_se_revocato() {
    let _one = ONE.lock().await;
    let (addr, fake) = server().await;
    login::sign_in(&addr, None, false, browser("anna")).await.unwrap();
    *fake.ttl.lock().unwrap() = 2;
    let anna = lobby(&addr, Kind::Agent);
    until(&anna, "collegata", |s| s.phase == Phase::Online).await;
    // Scade l'accesso: si rinnova da sé.
    until(&anna, "scollegata", |s| s.phase != Phase::Online).await;
    *fake.ttl.lock().unwrap() = 3600;
    until(&anna, "di nuovo collegata", |s| s.phase == Phase::Online).await;
    drop(anna);
    fake.revoke("anna");
    let anna = lobby(&addr, Kind::Agent);
    until(&anna, "fuori", |s| s.phase == Phase::Login).await;
}
