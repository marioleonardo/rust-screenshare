//! Due app in chiamata, collegate senza passare dal server.

use relay::oidc::Oidc;
use screenshare::login;
use screenshare::team::{Lobby, Phase, State};
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::team::*;

async fn sign_in(addr: &str, who: &str) {
    let who = who.to_string();
    let browser = move |url: &str| {
        let url = format!("{url}&login_hint={who}");
        tokio::spawn(async move {
            relay::client::tls();
            reqwest::Client::builder().no_proxy().build().unwrap().get(url).send().await.unwrap();
        });
        Ok(())
    };
    login::sign_in(addr, None, false, browser).await.unwrap();
}

fn until<T>(l: &Lobby, what: &str, ok: impl Fn(&State) -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        let s = l.state();
        if let Some(v) = ok(&s) {
            return v;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "mai: {what} ({:?}, {:?})", s.phase, s.notice);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn sees(l: &Lobby, call: u32, what: &str) {
    let other = until(l, "l'altro", |s| {
        let me = s.me.as_ref()?.id;
        s.calls.iter().find(|c| c.id == call)?.people.iter().find(|p| p.person != me).map(|p| p.seat())
    });
    moves(l, call, other, what);
}

/// Le immagini continuano ad arrivare.
fn moves(l: &Lobby, call: u32, other: u32, what: &str) {
    let start = Instant::now();
    let mut first = None;
    loop {
        let now = l.shot(call, other).map(|s| s.seq);
        first = first.or(now);
        if now.zip(first).is_some_and(|(n, f)| n.wrapping_sub(f) >= 5) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "non si muove: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn due_app_parlano_senza_il_server() {
    let dir = std::env::temp_dir().join(format!("proj-diretta-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("PROJ_HOME", &dir);
    let (rt, server) = (tokio::runtime::Runtime::new().unwrap(), tokio::runtime::Runtime::new().unwrap());
    let (addr, _fake) = server.block_on(async {
        let fake = fakeoidc::Fake::start(0).await;
        let (issuer, client_id, web_client_id) = (fake.issuer.clone(), "app".into(), "web".into());
        let oidc = Oidc { issuer, client_id, web_client_id, ..Default::default() };
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let cfg = relay::Config { oidc: Some(oidc), direct: true, max_file: 1 << 20, ..Default::default() };
        tokio::spawn(relay::serve(l, cfg, std::future::pending()));
        (addr, fake)
    });
    let mut both = Vec::new();
    for who in ["anna", "bruno"] {
        rt.block_on(sign_in(&addr, who));
        let l = Lobby::start(addr.clone(), format!("pc-{who}"), Kind::Window, Arc::new(|| {}));
        until(&l, "collegato", |s| (s.phase == Phase::Online && s.post.is_some()).then_some(()));
        both.push(l);
    }
    let (anna, bruno) = (&both[0], &both[1]);
    anna.call("Prova".into(), vec![], None);
    let call = until(anna, "chiamata", |s| s.call);
    until(bruno, "la chiamata", |s| s.calls.iter().any(|c| c.id == call).then_some(()));
    bruno.enter(call);
    anna.camera(Some("prova"));
    sees(bruno, call, "dal server");
    assert!(anna.near(call).is_none() && bruno.near(call).is_none(), "parte spenta");

    // La accende chi ha chiamato, a chiamata aperta.
    assert!(until(bruno, "", |s| s.in_call().map(|c| !c.rule && !c.direct)));
    anna.ask(Ask::Direct { share: call, on: true });
    let start = Instant::now();
    while anna.near(call).is_none() || bruno.near(call).is_none() {
        assert!(start.elapsed() < Duration::from_secs(15), "non si sono trovati");
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("collegati in {:?}: {:?}", start.elapsed(), anna.near(call));
    sees(bruno, call, "diretta");

    // Un file più grande di quanto permette il server.
    let file = dir.join("grande.bin");
    std::fs::write(&file, vec![9u8; 5 << 20]).unwrap();
    let tag = until(anna, "", |s| s.people.iter().find(|p| p.name.starts_with("Bruno")).map(|p| p.tag.clone()));
    anna.send_file(&tag, file).unwrap();
    until(bruno, "il file", |_| {
        let with = until(anna, "", |s| s.me.as_ref().map(|m| m.tag.clone()));
        bruno.book(|b| {
            let t = b.thread(&with)?;
            let found = t.messages.iter().find_map(|m| match &m.content {
                screenshare::chat::Content::File { path: Some(p), .. } => Some(p.clone()),
                _ => None,
            })?;
            (std::fs::metadata(found).ok()?.len() == 5 << 20).then_some(())
        })?
    });

    // Spenta a metà chiamata: si torna dal server e non si ferma nulla.
    anna.ask(Ask::Direct { share: call, on: false });
    until(bruno, "", |_| bruno.near(call).is_none().then_some(()));
    sees(bruno, call, "di nuovo dal server");
    anna.ask(Ask::Direct { share: call, on: true });
    until(bruno, "di nuovo diretta", |_| (anna.near(call).is_some() && bruno.near(call).is_some()).then_some(()));

    // Il server cade: i due continuano a vedersi.
    let other = until(bruno, "", |s| {
        let me = s.me.as_ref()?.id;
        s.in_call()?.people.iter().find(|p| p.person != me).map(|p| p.seat())
    });
    server.shutdown_background();
    until(bruno, "server caduto", |s| matches!(s.phase, Phase::Offline(_)).then_some(()));
    moves(bruno, call, other, "senza server");
    drop(both);
    let _ = std::fs::remove_dir_all(&dir);
}
