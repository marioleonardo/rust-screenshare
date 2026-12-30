//! Il team visto dalla finestra: un collega trasmette e lo schermo si apre da solo.

mod mano;

use futures_util::{SinkExt, StreamExt};
use mano::Hand;
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use screenshare::caster::{Caster, Config};
use screenshare::login::{self, Prefs};
use screenshare::source::Target;
use std::sync::Arc;
use std::time::Duration;
use video::board::{Op, Stroke};
use video::chat::*;
use video::team::*;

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
    tokio::time::timeout(Duration::from_secs(10), find).await.expect("messaggio mai arrivato")
}

fn webcam_lavagna_e_stanze(h: &mut Hand, rt: &tokio::runtime::Runtime, bruno: &mut Socket, call: u32) {
    h.click("Webcam");
    h.sees("La tua webcam è accesa");
    let seen = async {
        loop {
            if let Message::Binary(b) = bruno.next().await.unwrap().unwrap() {
                if let Ok((_, jpeg)) = unpack_camera(&b) {
                    return video::jpeg(jpeg).unwrap();
                }
            }
        }
    };
    let f = rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), seen).await.expect("niente webcam") });
    assert_eq!(f.height, 360);
    let face = video::camera(&video::synth::frame(video::synth::Scene::Video, 640, 360, 9), 360).unwrap();
    rt.block_on(async {
        say(bruno, Ask::Camera { share: call, on: true }).await;
        bruno.send(Message::binary(pack_camera(Voice { seq: 1, share: call, by: 0 }, &face))).await.unwrap();
    });
    h.sees("Webcam di Bruno Prova");
    h.shot("webcam");

    h.click("Lavagna");
    let stroke = |color, points| Stroke { color, points, ..Stroke::default() };
    let line = |y: u16| (0..60u16).map(|i| [2000 + i * 200, y + (i * 37) % 700]).collect();
    rt.block_on(async {
        for op in [
            Op::Add { stroke: stroke(2, line(2000)) },
            Op::Add { stroke: stroke(5, line(5000)) },
            Op::Add { stroke: Stroke { text: "Da fare entro venerdì".into(), ..stroke(1, vec![[2500, 900]]) } },
        ] {
            say(bruno, Ask::Board { share: call, op }).await;
        }
    });
    let paper = h.find("Foglio della lavagna").unwrap().bounds();
    let at = |x: f32, y: f32| {
        [(paper.left() + paper.size.width * x).as_f32(), (paper.top() + paper.size.height * y).as_f32()]
    };
    h.drag(at(0.2, 0.8), at(0.7, 0.6));
    let mine = rt.block_on(hear(bruno, |t| match t {
        Tell::Board { op: Op::Add { stroke }, .. } if stroke.color == 0 => Some(stroke),
        _ => None,
    }));
    assert!(mine.points.len() > 5, "{mine:?}");
    h.shot("lavagna");
    h.click("Annulla l'ultimo");
    rt.block_on(hear(bruno, |t| match t {
        Tell::Board { op: Op::Undo { n }, .. } if n == mine.n => Some(()),
        _ => None,
    }));
    h.click("Salva");
    h.sees("Salvata: lavagna-");
    h.click("Chiudi lavagna");

    h.click("Stanze");
    h.sees("Dividi in stanze");
    h.shot("stanze");
    h.click("Apri le stanze");
    let moved = |t| if let Tell::Called { share } = t { Some(share) } else { None };
    let room = rt.block_on(hear(bruno, moved));
    assert_ne!(room, call);
    if !h.has("Stanze aperte") {
        h.click("Stanze");
    }
    h.sees("Stanza 1: Bruno Prova");
    h.shot("stanze-aperte");
    h.click("Riporta tutti nella riunione");
    assert_eq!(rt.block_on(hear(bruno, moved)), call);
    h.sees("Bruno Prova (muto)");
    h.click("Spegni webcam");
}

fn organizzazione(h: &mut Hand, fake: &fakeoidc::Fake) {
    h.click("Organizzazione");
    h.sees("Persone (4)");
    h.sees("bruno@example.com");
    h.shot("organizzazione");
    h.click("Aggiungi una persona");
    for (name, text) in [("Nome", "Gina"), ("Cognome", "Nuova"), ("Indirizzo di posta", "gina@example.com")] {
        h.write(name, text);
    }
    h.shot("nuova-persona");
    h.click("Manda l'invito");
    h.sees("Gina riceverà un invito per posta.");
    h.sees("Persone (5)");
    assert_eq!(fake.store.lock().unwrap().invites.len(), 1);
    h.click("Gestisci Gina Nuova");
    h.click("Elimina…");
    h.sees("Per confermare scrivi: Gina Nuova");
    h.write("Per confermare scrivi: Gina Nuova", "Gina Nuova");
    h.shot("elimina-persona");
    h.click("Elimina");
    h.sees("Gina Nuova non c'è più.");
    h.sees("Persone (4)");
}

#[test]
fn lo_schermo_del_collega_si_apre_da_solo() {
    let dir = std::env::temp_dir().join(format!("proj-squadra-{}", std::process::id()));
    std::env::set_var("PROJ_HOME", &dir);
    std::env::set_var("PROJ_FAKE_CAMERA", "1");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (addr, mut bruno, fake) = rt.block_on(async {
        let fake = fakeoidc::Fake::start(0).await;
        let oidc = Oidc {
            issuer: fake.issuer.clone(),
            client_id: "app".into(),
            web_client_id: "web".into(),
            ..Default::default()
        };
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let cfg = relay::Config {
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
        say(&mut ws, Ask::Hello { version, id_token, access_token, device: "b".into(), kind }).await;
        (addr, ws, fake)
    });

    let mut h = Hand::new(1000.0, 720.0);
    h.sees("Bruno Prova");
    h.sees("Nessuno sta trasmettendo.");
    h.shot("team");

    let mut cast = |title: &str| {
        let (share, room, pin, key) = rt.block_on(async {
            say(&mut bruno, Ask::Share { title: title.into(), only: vec![] }).await;
            hear(&mut bruno, |t| match t {
                Tell::Granted { share, room, pin, key } => Some((share, room, pin, key)),
                _ => None,
            })
            .await
        });
        let target = Target::Test(video::synth::Scene::Scroll);
        let cfg = Config {
            target,
            params: Default::default(),
            room,
            pin,
            server: Some(addr.clone()),
            key,
            port: 0,
            sound: false,
            camera: None,
        };
        (share, Caster::start(cfg, Arc::new(|| {})))
    };
    let (share, first) = cast("Codice");
    // Nessun clic: si apre e basta, col microfono chiuso.
    h.sees("Chiedi il controllo");
    h.sees("Microfono chiuso");
    h.sees("Bruno Prova: Codice");
    let (_, second) = cast("Grafici");
    h.sees("Scegli uno schermo per ingrandirlo");
    std::thread::sleep(Duration::from_millis(500));
    h.shot("due-schermi");

    let me = rt.block_on(async {
        say(&mut bruno, Ask::Join { share }).await;
        let me = hear(&mut bruno, |t| match t {
            Tell::People { people } => people.iter().find(|p| p.name == "Anna Prova").map(|p| p.id),
            Tell::Shares { shares } => {
                shares.iter().flat_map(|s| &s.guests).map(|g| g.person).find(|p| *p != shares[0].by.id)
            }
            _ => None,
        })
        .await;
        say(&mut bruno, Ask::AskVoice { share, person: me }).await;
        me
    });
    h.sees("Bruno Prova ti invita a parlare. Aprire il microfono?");
    h.shot("invito");
    h.click("No");
    rt.block_on(async {
        say(&mut bruno, Ask::Leave { share }).await;
        let open = hear(&mut bruno, |t| match t {
            Tell::Shares { shares } => Some(shares.iter().flat_map(|s| &s.guests).any(|g| g.person == me && g.mic)),
            _ => None,
        });
        assert!(!open.await);
    });

    drop((first, second));
    h.sees("Nessuno sta trasmettendo.");

    // Chat, calendario e chiamata.
    let mut file = String::new();
    let tag = rt.block_on(async {
        say(&mut bruno, Ask::Inbox { keeps: true }).await;
        let pass = hear(&mut bruno, |t| if let Tell::Ready { pass, .. } = t { Some(pass) } else { None }).await;
        let voice = dir.join("voce.ogg");
        std::fs::write(&voice, video::ogg::write(&vec![vec![0xf8, 0xff, 0xfe]; 350])).unwrap();
        file = screenshare::chat::upload(&addr, &pass, voice, None).await.unwrap();
        hear(&mut bruno, |t| match t {
            Tell::Contacts { contacts } => contacts.into_iter().find(|c| c.name == "Anna Prova").map(|c| c.tag),
            _ => None,
        })
        .await
    });
    for (i, t) in ["Buongiorno 👋", "Guardi tu la prova di ieri?"].iter().enumerate() {
        let body = Body::text(*t);
        rt.block_on(say(&mut bruno, Ask::Say { id: format!("m{i}"), to: tag.clone(), body }));
    }
    let name = "vocale.ogg".to_string();
    let body = Body::File { name, size: 1000, file, key: None, voice: Some(7) };
    rt.block_on(say(&mut bruno, Ask::Say { id: "vocale".into(), to: EVERYONE.into(), body }));
    h.click("Chat (3)");
    h.click("Tutto il team (1)");
    h.sees("0:07");
    h.sees("Ascolta");
    h.click("Trascrivi");
    h.sees("prima scarica un modello");
    h.shot("vocale");
    h.click("Ho capito");
    h.click("Bruno Prova (2)");
    h.sees("Guardi tu la prova di ieri?");
    h.write("Messaggio", "Sì, la guardo adesso 🚀");
    h.click("Invia");
    let react = Body::React { to: "m1".into(), emoji: "👍".into() };
    rt.block_on(say(&mut bruno, Ask::Say { id: "m3".into(), to: tag.clone(), body: react }));
    let got = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Said { said: Said { body: Body::Text { text, .. }, .. }, .. } => Some(text),
        _ => None,
    }));
    assert_eq!(got, "Sì, la guardo adesso 🚀");
    h.sees("👍 1");
    h.sees("inviato");
    h.shot("chat");
    // Una cosa da mandare domani, e poi ripensarci.
    h.write("Messaggio", "Ricordati la firma");
    h.click("Manda più tardi");
    h.sees("Programma");
    h.shot("piu-tardi");
    h.click("Domani alle 9");
    h.sees("Parte domani alle 09:00: Ricordati la firma");
    h.shot("programmato");
    h.click("Annulla");
    h.gone("Parte domani");
    // Il messaggio si ritrova scrivendone un pezzo, e il tema si cambia.
    h.click("Cerca o vai a…");
    h.input("prova di");
    h.sees("Messaggio, Bruno Prova");
    h.shot("cerca");
    h.press("enter");
    h.click("Impostazioni");
    organizzazione(&mut h, &fake);
    h.click("Aspetto");
    h.click("Chiaro");
    h.click("Chat");
    h.shot("chat-chiara");
    // Stretta come un telefono: le sezioni in basso, un pannello alla volta.
    h.resize(420.0, 720.0);
    h.shot("chat-stretta");
    h.click("Indietro");
    h.shot("elenco-stretto");
    h.resize(1000.0, 720.0);
    h.click("Bruno Prova");
    for (t, name) in [("Profilo", "profilo"), ("Aspetto", "aspetto"), ("Audio", "audio"), ("Privacy", "privacy")] {
        h.click("Impostazioni");
        h.click(t);
        h.shot(name);
    }
    h.click("Chat");
    h.click("Chiama");
    h.sees("Anna Prova e Bruno Prova");
    let call = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Calls { calls } => calls.first().map(|c| c.id),
        _ => None,
    }));
    rt.block_on(say(&mut bruno, Ask::Join { share: call }));
    h.sees("Bruno Prova (muto)");
    webcam_lavagna_e_stanze(&mut h, &rt, &mut bruno, call);
    h.click("Registra");
    h.click("Trascrizione");
    h.sees("Tutti vedranno che stai registrando.");
    h.sees("Scarica 550 MB");
    h.shot("registra");
    h.click("Trascrizione");
    h.click("Avvia");
    h.sees("Ferma registrazione");
    let who = |on: bool| {
        move |t| match t {
            Tell::Calls { calls } => calls.first()?.people.iter().any(|p| p.recording).eq(&on).then_some(()),
            _ => None,
        }
    };
    rt.block_on(hear(&mut bruno, who(true)));
    rt.block_on(say(&mut bruno, Ask::Recording { share: call, on: true }));
    h.sees("Bruno Prova sta registrando");
    h.shot("registrazione");
    rt.block_on(say(&mut bruno, Ask::Recording { share: call, on: false }));
    let stop = h.all().into_iter().find(|t| t.starts_with("Ferma registrazione")).unwrap();
    h.click(&stop);
    h.sees("Salvato: chiamata-");
    rt.block_on(hear(&mut bruno, who(false)));
    h.click("Ok");
    h.click("Calendario");
    h.click("Nuova riunione");
    h.write("Titolo", "Punto della settimana");
    h.click("Link per chi non ha un account");
    h.shot("riunione-nuova");
    h.click("Crea riunione");
    h.sees("Riunione salvata.");
    h.sees("Copia link");
    h.shot("calendario");
    h.click("Esci dalla chiamata");
    rt.block_on(say(&mut bruno, Ask::Leave { share: call }));
    rt.block_on(say(&mut bruno, Ask::Call { title: "Bruno e Anna".into(), only: vec![tag], meeting: None }));
    h.sees("Bruno Prova ti sta chiamando");
    h.shot("squilla");
    h.click("Ignora");

    // Dal team si può dare un link anche a chi non ha un account.
    h.click("Trasmetti");
    h.until("elenco sorgenti", |h| h.has("Cosa mostrare: "));
    if !h.has("Cosa mostrare: Schermata di prova") {
        let name = h.all().into_iter().find(|t| t.starts_with("Cosa mostrare: ")).unwrap();
        h.click(&name);
        h.click("Schermata di prova");
    }
    h.click("Inizia a trasmettere");
    h.sees("In onda, non guarda ancora nessuno");
    assert!(!h.has("Copia link"), "il link nasce spento");
    h.click("Link aperto a tutti");
    h.sees("Copia link");
    h.shot("link-aperto");
    h.click("Link aperto a tutti");
    h.gone("Copia link");
    h.click("Ferma");
    let _ = std::fs::remove_dir_all(dir);
}
