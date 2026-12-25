use futures_util::{SinkExt, StreamExt};
use relay::client::{connect, ws_url, Socket};
use relay::tokio_tungstenite::tungstenite::Message;
use relay::Config;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::timeout;
use video::proto::{pack, pack_sound, unpack, unpack_sound, Msg, Role, State};
use video::synth::{frame, Scene};
use video::{decoder, encoder, Codec, Encoded, Frame, Params};

async fn start(cfg: Config) -> (String, oneshot::Sender<()>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(relay::serve(l, cfg, async {
        let _ = rx.await;
    }));
    (addr, tx)
}

fn quick() -> Config {
    Config { grace: Duration::from_millis(600), ..Config::default() }
}

fn packet(seq: u32, key: bool, size: usize) -> Message {
    let e = Encoded { key, width: 64, height: 64, data: vec![seq as u8; size] };
    Message::binary(pack(Codec::Tiles, seq, 0, &e))
}

async fn next(ws: &mut Socket) -> Message {
    loop {
        match timeout(Duration::from_secs(5), ws.next()).await.expect("nessun messaggio").unwrap().unwrap() {
            Message::Ping(_) | Message::Pong(_) => {}
            m => return m,
        }
    }
}

async fn next_video(ws: &mut Socket) -> (u32, bool) {
    loop {
        if let Message::Binary(b) = next(ws).await {
            let h = unpack(&b).unwrap().0;
            return (h.seq, h.key);
        }
    }
}

async fn wait_msg(ws: &mut Socket, want: impl Fn(&Msg) -> bool) -> Msg {
    loop {
        if let Message::Text(t) = next(ws).await {
            let m = Msg::parse(&t).unwrap();
            if want(&m) {
                return m;
            }
        }
    }
}

#[tokio::test]
async fn dal_caster_allo_spettatore_con_un_codec_vero() {
    let (addr, _stop) = start(quick()).await;
    let mut p = connect(&addr, Role::Publisher, "aula", "42", "").await.unwrap();
    let mut v = connect(&addr, Role::Viewer, "aula", "42", "").await.unwrap();
    let mut enc = encoder(&Params::default()).unwrap();
    let mut dec = decoder(Codec::Tiles).unwrap();
    let mut out = Frame::default();
    for i in 0..10 {
        let f = frame(Scene::Scroll, 640, 360, i);
        for e in enc.encode(&f, i == 0).unwrap() {
            p.send(Message::binary(pack(Codec::Tiles, i, 0, &e))).await.unwrap();
        }
        let b = loop {
            if let Message::Binary(b) = next(&mut v).await {
                break b;
            }
        };
        let (h, data) = unpack(&b).unwrap();
        dec.decode(data, h.width, h.height, &mut out).unwrap();
        assert!(out == f, "frame {i}");
    }
}

#[tokio::test]
async fn l_audio_passa_anche_senza_immagini() {
    let (addr, _stop) = start(quick()).await;
    let mut p = connect(&addr, Role::Publisher, "suono", "", "").await.unwrap();
    let mut v = connect(&addr, Role::Viewer, "suono", "", "").await.unwrap();
    for i in 0..20 {
        p.send(Message::binary(pack_sound(i, &[7; 200]))).await.unwrap();
        // Al passo di una trasmissione vera: chi riceve tutto insieme ne salta.
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for i in 0..20 {
        let b = loop {
            if let Message::Binary(b) = next(&mut v).await {
                break b;
            }
        };
        assert_eq!(unpack_sound(&b), Some((i, &[7u8; 200][..])));
    }
}

#[tokio::test]
async fn chi_entra_tardi_parte_da_una_immagine_completa() {
    let (addr, _stop) = start(quick()).await;
    let mut p = connect(&addr, Role::Publisher, "r", "", "").await.unwrap();
    p.send(packet(0, true, 10)).await.unwrap();
    p.send(packet(1, false, 10)).await.unwrap();
    let mut v = connect(&addr, Role::Viewer, "r", "", "").await.unwrap();
    // I due avvisi possono arrivare in qualsiasi ordine.
    let (mut key, mut count) = (false, false);
    while !(key && count) {
        match wait_msg(&mut p, |_| true).await {
            Msg::NeedKey => key = true,
            Msg::Viewers { count: 1 } => count = true,
            _ => {}
        }
    }
    p.send(packet(2, false, 10)).await.unwrap();
    p.send(packet(3, true, 10)).await.unwrap();
    p.send(packet(4, false, 10)).await.unwrap();
    assert_eq!(next_video(&mut v).await, (3, true));
    assert_eq!(next_video(&mut v).await, (4, false));
}

#[tokio::test]
async fn pin_chiave_e_nomi_controllati() {
    let (addr, _stop) = start(Config { publish_key: Some("segreta".into()), ..quick() }).await;
    let err = |r: Result<Socket, String>| r.err().unwrap();
    assert!(err(connect(&addr, Role::Publisher, "r", "1", "sbagliata").await).contains("chiave"));
    let _p = connect(&addr, Role::Publisher, "r", "1", "segreta").await.unwrap();
    assert!(err(connect(&addr, Role::Publisher, "r", "1", "segreta").await).contains("in uso"));
    assert!(err(connect(&addr, Role::Viewer, "r", "2", "").await).contains("PIN"));
    assert!(err(connect(&addr, Role::Viewer, "altra", "1", "").await).contains("nessuna"));
    assert!(err(connect(&addr, Role::Viewer, "../x", "1", "").await).contains("nome"));
    connect(&addr, Role::Viewer, "r", "1", "").await.unwrap();
    // Chi prova i PIN a caso viene fermato, anche se poi indovina.
    for _ in 0..10 {
        let _ = connect(&addr, Role::Viewer, "r", "0", "").await;
    }
    assert!(err(connect(&addr, Role::Viewer, "r", "1", "").await).contains("tentativi"));
}

#[tokio::test]
async fn uno_spettatore_fermo_non_blocca_gli_altri() {
    let (addr, _stop) = start(quick()).await;
    let mut p = connect(&addr, Role::Publisher, "r", "", "").await.unwrap();
    let _stuck = connect(&addr, Role::Viewer, "r", "", "").await.unwrap(); // non legge mai
    let mut v = connect(&addr, Role::Viewer, "r", "", "").await.unwrap();
    let reader = tokio::spawn(async move {
        let mut last = 0;
        while last < 149 {
            last = next_video(&mut v).await.0;
        }
        last
    });
    for i in 0..150 {
        p.send(packet(i, i % 5 == 0, 300_000)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(4)).await;
    }
    // L'ultimo potrebbe essere stato saltato: ne manda altri finché arriva.
    for i in 150..170 {
        p.send(packet(i, true, 1000)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(timeout(Duration::from_secs(5), reader).await.unwrap().unwrap() >= 149);
}

#[tokio::test]
async fn il_caster_cade_e_rientra() {
    let (addr, _stop) = start(quick()).await;
    let mut p = connect(&addr, Role::Publisher, "r", "9", "").await.unwrap();
    let mut v = connect(&addr, Role::Viewer, "r", "9", "").await.unwrap();
    p.send(packet(0, true, 10)).await.unwrap();
    next_video(&mut v).await;
    drop(p);
    wait_msg(&mut v, |m| *m == Msg::Status { state: State::Paused }).await;
    assert!(connect(&addr, Role::Publisher, "r", "altro", "").await.is_err());
    let mut p = connect(&addr, Role::Publisher, "r", "9", "").await.unwrap();
    tokio::time::sleep(Duration::from_millis(900)).await; // oltre l'attesa: la stanza resta
    p.send(packet(5, true, 10)).await.unwrap();
    assert_eq!(next_video(&mut v).await.0, 5);
    p.send(Message::text(Msg::Status { state: State::Ended }.json())).await.unwrap();
    wait_msg(&mut v, |m| *m == Msg::Status { state: State::Ended }).await;
    assert!(connect(&addr, Role::Viewer, "r", "9", "").await.is_err());
}

#[tokio::test]
async fn stato_e_annotazioni_arrivano_anche_a_chi_entra_dopo() {
    let (addr, _stop) = start(quick()).await;
    let mut p = connect(&addr, Role::Publisher, "r", "", "").await.unwrap();
    p.send(Message::text(Msg::Status { state: State::Blank }.json())).await.unwrap();
    p.send(Message::text(Msg::Shapes { shapes: vec![] }.json())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut v = connect(&addr, Role::Viewer, "r", "", "").await.unwrap();
    wait_msg(&mut v, |m| *m == Msg::Status { state: State::Blank }).await;
    wait_msg(&mut v, |m| matches!(m, Msg::Shapes { .. })).await;
}

#[tokio::test]
async fn porta_libera_dopo_lo_stop() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let server = tokio::spawn(relay::serve(l, quick(), async {
        let _ = rx.await;
    }));
    connect(&addr.to_string(), Role::Publisher, "r", "", "").await.unwrap();
    tx.send(()).unwrap();
    server.await.unwrap().unwrap();
    TcpListener::bind(addr).await.unwrap();
}

#[tokio::test]
async fn due_relay_in_cascata() {
    let key = Some("k".to_string());
    let (origin, _s1) = start(Config { publish_key: key.clone(), ..quick() }).await;
    let (edge, _s2) = start(Config { publish_key: key, upstream: Some(origin.clone()), ..quick() }).await;
    let mut p = connect(&origin, Role::Publisher, "r", "7", "k").await.unwrap();
    assert!(connect(&edge, Role::Viewer, "r", "8", "").await.is_err());
    let mut a = connect(&edge, Role::Viewer, "r", "7", "").await.unwrap();
    let mut b = connect(&edge, Role::Viewer, "r", "7", "").await.unwrap();
    // A monte risulta un solo collegamento.
    wait_msg(&mut p, |m| *m == Msg::Viewers { count: 1 }).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    p.send(packet(1, true, 10)).await.unwrap();
    assert_eq!(next_video(&mut a).await, (1, true));
    assert_eq!(next_video(&mut b).await, (1, true));
    p.send(Message::text(Msg::Status { state: State::Ended }.json())).await.unwrap();
    wait_msg(&mut a, |m| *m == Msg::Status { state: State::Ended }).await;
}

#[tokio::test]
async fn messaggi_a_caso_non_fanno_danni() {
    let (addr, _stop) = start(quick()).await;
    for m in [Message::text("{}"), Message::binary(vec![1, 2, 3]), Message::text("x".repeat(100_000))] {
        let (mut ws, _) = relay::tokio_tungstenite::connect_async(ws_url(&addr)).await.unwrap();
        ws.send(m).await.unwrap();
        while let Ok(Some(Ok(_))) = timeout(Duration::from_secs(2), ws.next()).await {}
    }
    let mut p = connect(&addr, Role::Publisher, "r", "", "").await.unwrap();
    p.send(Message::binary(vec![9; 50])).await.unwrap();
    p.send(Message::text("boh")).await.unwrap();
    let mut v = connect(&addr, Role::Viewer, "r", "", "").await.unwrap();
    p.send(packet(1, true, 5)).await.unwrap();
    assert_eq!(next_video(&mut v).await, (1, true));
}

#[test]
fn indirizzi_scritti_in_modi_diversi() {
    assert_eq!(ws_url("192.168.1.5"), "ws://192.168.1.5:7878/ws");
    assert_eq!(ws_url(" 192.168.1.5:9000 "), "ws://192.168.1.5:9000/ws");
    assert_eq!(ws_url("https://example.com/"), "wss://example.com/ws");
    assert_eq!(ws_url("ws://localhost:7878/ws"), "ws://localhost:7878/ws");
    assert_eq!(ws_url("[::1]"), "ws://[::1]:7878/ws");
}

/// Lo stesso percorso di un server vero: HTTPS davanti, relay dietro.
#[tokio::test]
async fn attraverso_tls() {
    use relay::tokio_tungstenite::Connector;
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    let (addr, _stop) = start(quick()).await;
    let cert = rcgen::generate_simple_self_signed(["localhost".into()]).unwrap();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
    // Il certificato di prova non è nell'archivio di sistema: il client vero deve rifiutarlo…
    relay::client::tls();
    let cfg =
        rustls::ServerConfig::builder_with_provider(rustls::crypto::CryptoProvider::get_default().unwrap().clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key)
            .unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(cfg));
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            let (acceptor, addr) = (acceptor.clone(), addr.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                let mut inner = tokio::net::TcpStream::connect(addr).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut inner).await;
            });
        }
    });
    let e = connect(&format!("https://localhost:{port}"), Role::Viewer, "a", "1", "").await.unwrap_err();
    assert!(e.contains("certificate") || e.contains("Certificate"), "{e}");
    // …e accettarlo quando invece è fidato.
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.cert.der().clone()).unwrap();
    let client =
        rustls::ClientConfig::builder_with_provider(rustls::crypto::CryptoProvider::get_default().unwrap().clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    let url = format!("wss://localhost:{port}/ws?role=publisher");
    let c = Some(Connector::Rustls(std::sync::Arc::new(client)));
    let (mut ws, _) = relay::tokio_tungstenite::connect_async_tls_with_config(url, None, true, c).await.unwrap();
    let hello = Msg::Hello {
        version: video::proto::VERSION,
        role: Role::Publisher,
        room: "a".into(),
        pin: "1".into(),
        key: String::new(),
        owner: String::new(),
    };
    ws.send(Message::text(hello.json())).await.unwrap();
    wait_msg(&mut ws, |m| *m == Msg::Welcome).await;
}

#[tokio::test]
async fn la_stanza_si_riprende_solo_col_suo_segreto() {
    let (addr, _stop) = start(quick()).await;
    let hello = |owner: &str| Msg::Hello {
        version: video::proto::VERSION,
        role: Role::Publisher,
        room: "a".into(),
        pin: "1".into(),
        key: String::new(),
        owner: owner.into(),
    };
    drop(relay::client::open(&addr, &hello("mio")).await.unwrap());
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Conoscere il PIN non basta: è quello di chi guarda.
    assert!(relay::client::open(&addr, &hello("altro")).await.is_err());
    relay::client::open(&addr, &hello("mio")).await.unwrap();
}

#[tokio::test]
async fn pin_a_raffica_attraverso_la_cascata() {
    let (up, _s1) = start(Config { publish_key: Some("k".into()), ..quick() }).await;
    let edge = Config { upstream: Some(format!("ws://{up}")), publish_key: Some("k".into()), ..quick() };
    let (edge, _s2) = start(edge).await;
    let _p = connect(&up, Role::Publisher, "a", "0042", "k").await.unwrap();
    let tries = (0..200).map(|i| {
        let edge = edge.clone();
        tokio::spawn(async move { connect(&edge, Role::Viewer, "a", &format!("9{i:03}"), "").await.unwrap_err() })
    });
    let mut real = 0;
    for t in tries.collect::<Vec<_>>() {
        real += !t.await.unwrap().contains("troppi") as u32;
    }
    assert!(real <= 10, "{real} tentativi passati");
}

#[tokio::test]
async fn la_caduta_del_relay_a_monte_non_manda_via_nessuno() {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up = l.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let first = tokio::spawn(relay::serve(l, quick(), async {
        let _ = rx.await;
    }));
    let cfg = Config { upstream: Some(format!("ws://{up}")), grace: Duration::from_secs(8), ..Config::default() };
    let (edge, _s) = start(cfg).await;
    let p = connect(&up.to_string(), Role::Publisher, "a", "1", "").await.unwrap();
    let mut v = connect(&edge, Role::Viewer, "a", "1", "").await.unwrap();
    wait_msg(&mut v, |m| matches!(m, Msg::Status { state: State::Live })).await;
    drop(p);
    let _ = tx.send(());
    let _ = first.await;
    wait_msg(&mut v, |m| matches!(m, Msg::Status { state: State::Paused })).await;
}

/// Prima di presentarsi non si può occupare memoria.
#[tokio::test]
async fn messaggi_enormi_solo_da_chi_trasmette() {
    let (addr, _stop) = start(quick()).await;
    let mut ws = relay::client::dial(&format!("ws://{addr}/ws"), 1 << 20).await.unwrap();
    let _ = ws.send(Message::binary(vec![0u8; 200_000])).await;
    let end = timeout(Duration::from_secs(3), ws.next()).await.unwrap();
    assert!(!matches!(end, Some(Ok(Message::Text(_)))));
    let mut waiting = Vec::new();
    for _ in 0..4 {
        waiting.push(relay::client::dial(&format!("ws://{addr}/ws?role=publisher"), 1024).await.unwrap());
    }
    assert!(relay::client::dial(&format!("ws://{addr}/ws?role=publisher"), 1024).await.is_err());
}
