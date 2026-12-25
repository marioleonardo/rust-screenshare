//! Prove complete senza interfaccia: caster → relay incorporato → receiver.

use screenshare::caster::{self, Caster, Config};
use screenshare::receiver::{self, Receiver};
use screenshare::source::Target;
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::proto::{Shape, ShapeKind, State};
use video::synth::Scene;
use video::{Codec, Params};

fn quiet() -> screenshare::Notify {
    Arc::new(|| {})
}

fn wait<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(40);
    while Instant::now() < end {
        if let Some(t) = f() {
            return t;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("tempo scaduto: {what}");
}

/// Sotto quelle che il sistema dà da solo, o un'altra prova può prendersela nel frattempo.
fn free_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + ((std::process::id() % 1000 * 37) as u16 % 10_000) + n;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

fn config(codec: Codec, port: u16) -> Config {
    Config {
        target: Target::Test(Scene::Scroll),
        params: Params { codec, ..Params::default() },
        room: caster::LAN_ROOM.into(),
        pin: "1234".into(),
        server: None,
        key: String::new(),
        port,
        sound: false,
        camera: None,
    }
}

fn cast(c: Config) -> Caster {
    let c = Caster::start(c, quiet());
    wait("in onda", || match c.status().phase {
        caster::Phase::Live => Some(()),
        caster::Phase::Failed(e) => panic!("{e}"),
        _ => None,
    });
    c
}

fn watch(port: u16, pin: &str) -> Receiver {
    Receiver::start(format!("127.0.0.1:{port}"), caster::LAN_ROOM.into(), pin.into(), quiet())
}

fn frames(r: &Receiver, n: u64) {
    let from = r.status().version;
    wait("immagini", || (r.status().version >= from + n).then_some(()));
}

#[test]
fn ogni_modulo_arriva_a_destinazione() {
    std::thread::scope(|s| {
        for codec in [Codec::Tiles, Codec::H264, Codec::Mjpeg, Codec::H264Classic] {
            s.spawn(move || {
                let port = free_port();
                let c = cast(config(codec, port));
                let r = watch(port, "1234");
                frames(&r, 5);
                let st = r.status();
                assert_eq!((st.frame.width, st.frame.height), (1280, 720), "{codec:?}");
                assert_eq!(st.codec, Some(codec));
                wait("conteggio spettatori", || (c.status().viewers == 1).then_some(()));
            });
        }
    });
}

#[test]
fn pausa_oscura_riprendi() {
    let port = free_port();
    let c = cast(config(Codec::Tiles, port));
    let r = watch(port, "1234");
    frames(&r, 3);

    c.set_state(State::Paused);
    wait("pausa", || (r.status().state == State::Paused).then_some(()));
    std::thread::sleep(Duration::from_millis(300));
    // Chi entra durante la pausa vede comunque l'ultima immagine.
    let late = watch(port, "1234");
    frames(&late, 1);
    assert_eq!(late.status().state, State::Paused);

    c.set_state(State::Blank);
    let black = |r: &Receiver| r.status().frame.rgba.chunks(4).all(|p| p[..3] == [0; 3]);
    wait("schermo nero", || (r.status().state == State::Blank && black(&r)).then_some(()));
    std::thread::sleep(Duration::from_millis(500));
    assert!(black(&r), "dopo l'oscuramento non deve arrivare più nulla");

    c.set_state(State::Live);
    wait("ripresa", || (r.status().state == State::Live && !black(&r)).then_some(()));
}

#[test]
fn dopo_oscura_la_pausa_non_mostra_nulla_di_prima() {
    let port = free_port();
    let c = cast(config(Codec::Tiles, port));
    let r = watch(port, "1234");
    frames(&r, 2);
    let black = |r: &Receiver| r.status().frame.rgba.chunks(4).all(|p| p[..3] == [0; 3]);
    c.set_state(State::Blank);
    wait("nero", || black(&r).then_some(()));
    c.set_state(State::Paused);
    wait("pausa", || (r.status().state == State::Paused).then_some(()));
    let late = watch(port, "1234");
    frames(&late, 1);
    std::thread::sleep(Duration::from_millis(500));
    assert!(black(&r) && black(&late));
}

#[test]
fn si_registra_anche_a_schermo_fermo() {
    let port = free_port();
    let c = cast(config(Codec::Tiles, port));
    let r = watch(port, "1234");
    frames(&r, 2);
    c.set_state(State::Paused);
    wait("pausa", || (r.status().state == State::Paused).then_some(()));
    std::thread::sleep(Duration::from_millis(300));
    r.record(true);
    let path = wait("registrazione", || r.status().recording);
    std::thread::sleep(Duration::from_millis(700));
    r.record(false);
    wait("fine", || r.status().recording.is_none().then_some(()));
    let size = wait("file", || std::fs::metadata(&path).ok().map(|m| m.len()).filter(|n| *n > 1000));
    let _ = std::fs::remove_file(&path);
    assert!(size > 1000);
}

#[test]
fn un_server_che_non_legge_non_blocca_lo_stop() {
    use futures_util::{SinkExt, StreamExt};
    use relay::tokio_tungstenite::{accept_async, tungstenite::Message};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = l.local_addr().unwrap().to_string();
    rt.spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let mut ws = accept_async(s).await.unwrap();
        ws.next().await;
        ws.send(Message::text(video::proto::Msg::Welcome.json())).await.unwrap();
        std::future::pending::<()>().await
    });
    let mut cfg = Config { server: Some(addr), target: Target::Test(Scene::Video), ..config(Codec::Mjpeg, 0) };
    cfg.params.quality = 100;
    let c = cast(cfg);
    std::thread::sleep(Duration::from_secs(3));
    let t = Instant::now();
    drop(c);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    rt.shutdown_background();
}

#[test]
fn stop_libera_la_porta_e_avvisa() {
    let port = free_port();
    for _ in 0..3 {
        let c = cast(config(Codec::Tiles, port));
        let r = watch(port, "1234");
        frames(&r, 1);
        let t = Instant::now();
        drop(c);
        assert!(t.elapsed() < Duration::from_secs(3));
        wait("fine", || (r.status().phase == receiver::Phase::Ended).then_some(()));
    }
}

#[test]
fn errori_chiari() {
    let port = free_port();
    let _c = cast(config(Codec::Tiles, port));
    let r = watch(port, "9999");
    wait("PIN rifiutato", || (r.status().phase == receiver::Phase::Failed("PIN errato".into())).then_some(()));

    let second = Caster::start(config(Codec::Tiles, port), quiet());
    let failed = |p| matches!(p, caster::Phase::Failed(e) if e.contains("porta"));
    wait("porta occupata", || failed(second.status().phase).then_some(()));

    let gone = Caster::start(Config { target: Target::Monitor(424242), ..config(Codec::Tiles, free_port()) }, quiet());
    wait("monitor inesistente", || matches!(gone.status().phase, caster::Phase::Failed(_)).then_some(()));
}

#[test]
fn ritaglio_e_annotazioni() {
    let port = free_port();
    let c = cast(config(Codec::H264, port));
    let r = watch(port, "1234");
    frames(&r, 2);
    c.set_crop([0.25, 0.25, 0.5, 0.5]);
    wait("ritaglio", || (r.status().frame.width == 640 && r.status().frame.height == 360).then_some(()));
    // Anche un ritaglio assurdo non deve far cadere la trasmissione.
    c.set_crop([0.999, 0.999, 0.0, 5.0]);
    wait("ritaglio minimo", || (c.status().preview.width == 160).then_some(()));
    // E deve reggere nel tempo, non solo per un attimo.
    wait("ritaglio minimo ricevuto", || (r.status().frame.width == 160).then_some(()));
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(c.status().phase, caster::Phase::Live);
    c.set_crop(caster::FULL);
    wait("intero", || (r.status().frame.width == 1280).then_some(()));

    let shape =
        Shape { kind: ShapeKind::Text, from: [0.1, 0.2], to: [0.1, 0.2], color: [1, 2, 3, 255], text: "è qui".into() };
    c.set_shapes(vec![shape.clone()]);
    wait("annotazioni", || (r.status().shapes == [shape.clone()]).then_some(()));
    let late = watch(port, "1234");
    wait("annotazioni a chi entra dopo", || (late.status().shapes == [shape.clone()]).then_some(()));
}

#[test]
fn passa_da_un_server_remoto_e_si_ricollega() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let port = free_port();
    let start = || {
        let cfg = relay::Config { publish_key: Some("chiave".into()), ..Default::default() };
        rt.spawn(async move {
            let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
            let _ = relay::serve(l, cfg, std::future::pending()).await;
        })
    };
    let first = start();
    std::thread::sleep(Duration::from_millis(200));
    let remote =
        |key: &str| Config { server: Some(format!("127.0.0.1:{port}")), key: key.into(), ..config(Codec::Tiles, 0) };
    let bad = Caster::start(remote("sbagliata"), quiet());
    wait("chiave rifiutata", || matches!(bad.status().phase, caster::Phase::Failed(_)).then_some(()));

    let c = cast(remote("chiave"));
    let r = watch(port, "1234");
    frames(&r, 2);
    // Il server cade: axum lascia vive le connessioni, quindi si chiude tutto il runtime.
    first.abort();
    rt.shutdown_background();
    wait("caduta", || matches!(c.status().phase, caster::Phase::Retrying(_)).then_some(()));
    let rt2 = tokio::runtime::Runtime::new().unwrap();
    rt2.spawn(async move {
        let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let _ = relay::serve(l, relay::Config::default(), std::future::pending()).await;
    });
    wait("ricollegato", || (c.status().phase == caster::Phase::Live).then_some(()));
    frames(&r, 2);
}

#[test]
fn registra_un_mp4_valido() {
    let dir = std::env::temp_dir().join(format!("screenshare-{}", std::process::id()));
    let mut rec = screenshare::recorder::Recorder::create(Some(dir.clone())).unwrap();
    for n in 0..45 {
        rec.add(&video::synth::frame(Scene::Scroll, 640, 360, n)).unwrap();
        std::thread::sleep(Duration::from_millis(33));
    }
    let path = rec.finish().unwrap();
    let head = std::fs::read(&path).unwrap();
    assert_eq!(&head[4..8], b"ftyp");
    // Con ffprobe a disposizione si controlla anche che un lettore vero lo apra.
    let probe = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-show_entries", "stream=width,height,nb_read_frames"])
        .args(["-of", "csv=p=0"])
        .arg(&path)
        .output();
    if let Ok(o) = probe {
        assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
        let text = String::from_utf8_lossy(&o.stdout);
        let v: Vec<u32> = text.trim().split(',').filter_map(|x| x.parse().ok()).collect();
        assert_eq!(v[..2], [640, 360]);
        assert!(v[2] > 20, "{text}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// In due il video va diretto, il terzo riporta tutti sul server, e poi si torna diretti.
#[test]
fn in_due_senza_server() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let l = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = l.local_addr().unwrap().to_string();
    rt.spawn(relay::serve(l, relay::Config { direct: true, ..Default::default() }, std::future::pending()));
    let bytes = || {
        let text = rt.block_on(async { reqwest::get(format!("http://{addr}/metrics")).await.unwrap().text().await });
        let text = text.unwrap();
        let line = text.lines().find(|l| l.starts_with("relay_bytes_in")).unwrap_or_else(|| panic!("{text}"));
        line.rsplit(' ').next().unwrap().parse::<u64>().unwrap()
    };
    let c = cast(Config { server: Some(addr.clone()), ..config(Codec::H264, 0) });
    let join = || Receiver::start(addr.clone(), caster::LAN_ROOM.into(), "1234".into(), quiet());
    let r = join();
    wait("diretto", || (r.status().direct.is_some() && c.status().direct.is_some()).then_some(()));
    frames(&r, 5);
    let before = bytes();
    frames(&r, 20);
    assert_eq!(bytes(), before, "il video passa ancora dal server");

    let r2 = join();
    wait("sul server", || (r.status().direct.is_none() && c.status().direct.is_none()).then_some(()));
    frames(&r, 10);
    frames(&r2, 10);
    assert!(bytes() > before);
    drop(r);
    wait("di nuovo diretto", || r2.status().direct.is_some().then_some(()));
    frames(&r2, 10);
}

/// La webcam compare nell'angolo, si spegne, e da sola riempie lo schermo.
#[test]
fn webcam_sopra_lo_schermo() {
    let port = free_port();
    let c = cast(Config { camera: Some(screenshare::camera::FAKE.into()), ..config(Codec::Tiles, port) });
    let r = watch(port, "1234");
    // Nell'angolo il testo è fermo su sfondo scuro: con la webcam cambia di continuo.
    let corner = |f: &video::Frame| f.crop(1100, 580, 100, 80).rgba;
    let moves = || {
        let a = corner(&r.status().frame);
        std::thread::sleep(Duration::from_millis(400));
        corner(&r.status().frame) != a
    };
    frames(&r, 5);
    wait("webcam", || moves().then_some(()));
    let with = corner(&r.status().frame);
    c.set_camera(None);
    frames(&r, 5);
    assert_ne!(corner(&r.status().frame), with);
    c.set_camera(Some("non-esiste".into()));
    wait("avviso", || c.status().notice);
    assert_eq!(c.camera(), None);
}
