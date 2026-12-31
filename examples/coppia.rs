//! Trasmette o guarda senza finestra, e racconta che strada fa il video. Serve alle prove di rete.
//! Con AUDIO=1 trasmette anche quello che il computer suona, con WEBCAM=prova una webcam finta,
//! con MODULO=riquadri cambia compressione.
//! «chiama» entra nel team come Anna, chiama Bruno in diretta e gli mostra webcam, schermo e un file.
//! Uso: coppia trasmetti|guarda|chiama <server> <secondi>

use screenshare::caster::{Caster, Config};
use screenshare::chat::Content;
use screenshare::login;
use screenshare::receiver::Receiver;
use screenshare::source::Target;
use screenshare::team::{Lobby, State};
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::team::{Ask, Kind};
use video::{synth::Scene, Codec, Params};

fn main() {
    env_logger::init();
    let a: Vec<String> = std::env::args().collect();
    let [_, what, server, secs] = &a[..] else { panic!("coppia trasmetti|guarda|chiama <server> <secondi>") };
    let end = Instant::now() + Duration::from_secs(secs.parse().expect("secondi"));
    if what == "chiama" {
        return call(server, end);
    }
    if what == "trasmetti" {
        let webcam = std::env::var("WEBCAM").ok();
        let tiles = std::env::var("MODULO").is_ok_and(|m| m == "riquadri");
        let codec = if tiles { Codec::Tiles } else { Codec::H264 };
        let c = Caster::start(
            Config {
                target: Target::Test(if webcam.is_some() { Scene::Typing } else { Scene::Scroll }),
                params: Params { codec, ..Params::default() },
                room: "prova".into(),
                pin: "1234".into(),
                server: Some(server.clone()),
                key: String::new(),
                port: 0,
                sound: std::env::var_os("AUDIO").is_some(),
                camera: webcam,
            },
            Arc::new(|| {}),
        );
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        let s = c.status();
        println!("trasmetti: {:?} {:?} {}", s.phase, s.direct, s.notice.unwrap_or_default());
        return;
    }
    let r = Receiver::start(server.clone(), "prova".into(), "1234".into(), Arc::new(|| {}));
    let began = Instant::now();
    let (mut found, mut delays, mut seen) = (None, Vec::new(), 0);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
        let s = r.status();
        if found.is_none() && s.direct.is_some() {
            found = Some(began.elapsed().as_millis());
            delays.clear();
        }
        if s.version != seen {
            seen = s.version;
            delays.push(s.delay_ms);
        }
    }
    delays.sort_by(f32::total_cmp);
    let at = |p: usize| delays.get(delays.len() * p / 100).copied().unwrap_or(f32::NAN);
    let s = r.status();
    match (s.direct, found) {
        (Some((kind, rtt)), Some(ms)) => {
            println!("diretto via {kind} dopo {ms} ms, giro {:.1} ms", rtt.as_secs_f32() * 1e3)
        }
        _ => println!("dal server ({:?})", s.phase),
    }
    println!("immagini {}, ritardo p50 {:.0} ms, p99 {:.0} ms, {:.2} Mbps", delays.len(), at(50), at(99), s.rates.mbps);
}

fn call(server: &str, end: Instant) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let browser = |url: &str| {
        let url = format!("{url}&login_hint=anna");
        tokio::spawn(async move { reqwest::Client::builder().no_proxy().build().unwrap().get(url).send().await });
        Ok(())
    };
    relay::client::tls();
    rt.block_on(login::sign_in(server, None, false, browser)).unwrap();
    let l = Lobby::start(server.into(), "pc-anna".into(), Kind::Window, Arc::new(|| {}));
    let until = |what: &str, ok: &dyn Fn(&State) -> bool| {
        while !ok(&l.state()) {
            assert!(Instant::now() < end, "mai: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
        l.state()
    };
    let s = until("Bruno", &|s| s.post.is_some() && s.people.iter().any(|p| p.name.starts_with("Bruno")));
    let bruno = s.people.iter().find(|p| p.name.starts_with("Bruno")).unwrap().tag.clone();
    l.call("Prova".into(), vec![], None);
    let id = until("la chiamata", &|s| s.call.is_some()).call.unwrap();
    l.camera(Some("prova"));
    l.ask(Ask::Direct { share: id, on: true });
    let start = Instant::now();
    until("la diretta", &|_| l.near(id).is_some());
    println!("diretti con {:?} dopo {} ms", l.near(id), start.elapsed().as_millis());

    let file = std::env::temp_dir().join("dall'app.bin");
    std::fs::write(&file, vec![7u8; 30 << 20]).unwrap();
    l.send_file(&bruno, file).unwrap();

    l.ask(Ask::Share { title: "Prova".into(), only: vec![], group: None });
    until("il permesso", &|s| s.granted.is_some());
    let g = l.take(|s| &mut s.granted).unwrap();
    let c = Caster::start(
        Config {
            target: Target::Test(Scene::Scroll),
            params: Params::default(),
            room: g.room,
            pin: g.pin,
            server: Some(server.into()),
            key: g.key,
            port: 0,
            sound: false,
            camera: None,
        },
        Arc::new(|| {}),
    );
    let mut told = false;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        if let (false, Some(d)) = (told, c.status().direct) {
            told = true;
            println!("schermo diretto con {d:?}");
        }
        let got = l.book(|b| {
            let t = b.thread(&bruno)?;
            t.messages.iter().find_map(|m| match &m.content {
                Content::File { path: Some(p), .. } if !m.mine => Some(p.clone()),
                _ => None,
            })
        });
        if let Some(p) = got.flatten() {
            println!("ricevuto un file di {} byte", std::fs::metadata(p).unwrap().len());
            std::thread::sleep(Duration::from_secs(2));
            return;
        }
    }
    panic!("nessun file da Bruno");
}
