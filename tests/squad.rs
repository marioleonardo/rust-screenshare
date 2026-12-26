//! Il team visto dalla finestra: un collega trasmette e lo schermo si apre da solo.

use eframe::egui::Vec2;
use egui_kittest::{kittest::Queryable, Harness};
use futures_util::{SinkExt, StreamExt};
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use screenshare::caster::{Caster, Config};
use screenshare::login::{self, Prefs};
use screenshare::{source::Target, ui::App};
use std::sync::Arc;
use std::time::Duration;
use video::board::{Op, Stroke};
use video::chat::*;
use video::team::*;

#[track_caller]
fn sees(h: &mut Harness<'_, App>, text: &str) {
    for _ in 0..500 {
        h.run_ok();
        if h.query_all_by_label_contains(text).next().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("mai visto: {text}");
}

fn click(h: &mut Harness<'_, App>, label: &str) {
    sees(h, label);
    h.get_all_by_label(label).next().unwrap().click();
    h.run_ok();
}

fn shot(h: &mut Harness<'_, App>, name: &str) {
    if let Some(dir) = std::env::var_os("SHOTS") {
        h.run_ok();
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("app-{name}.png"))).unwrap();
    }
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
    tokio::time::timeout(Duration::from_secs(10), find).await.expect("messaggio mai arrivato")
}

fn webcam_lavagna_e_stanze(h: &mut Harness<'_, App>, rt: &tokio::runtime::Runtime, bruno: &mut Socket, call: u32) {
    click(h, "Webcam");
    sees(h, "La tua webcam è accesa");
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
    sees(h, "Webcam di Bruno Prova");
    shot(h, "webcam");

    click(h, "Lavagna");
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
    let paper = h.get_by_label("Foglio della lavagna").rect();
    let at = |x: f32, y: f32| paper.min + Vec2::new(x, y) * paper.size();
    h.drag_at(at(0.2, 0.8));
    h.run_ok();
    for i in 0..10 {
        h.hover_at(at(0.2 + i as f32 * 0.05, 0.8 - i as f32 * 0.02));
        h.run_ok();
    }
    h.drop_at(at(0.7, 0.6));
    h.run_ok();
    let mine = rt.block_on(hear(bruno, |t| match t {
        Tell::Board { op: Op::Add { stroke }, .. } if stroke.color == 0 => Some(stroke),
        _ => None,
    }));
    assert!(mine.points.len() > 5, "{mine:?}");
    shot(h, "lavagna");
    click(h, "Annulla l'ultimo");
    rt.block_on(hear(bruno, |t| match t {
        Tell::Board { op: Op::Undo { n }, .. } if n == mine.n => Some(()),
        _ => None,
    }));
    click(h, "Salva");
    sees(h, "Salvata: lavagna-");
    click(h, "Chiudi lavagna");

    click(h, "Stanze");
    sees(h, "Dividi in stanze");
    shot(h, "stanze");
    click(h, "Apri le stanze");
    let moved = |t| if let Tell::Called { share } = t { Some(share) } else { None };
    let room = rt.block_on(hear(bruno, moved));
    assert_ne!(room, call);
    if h.query_by_label("Stanze aperte").is_none() {
        click(h, "Stanze");
    }
    sees(h, "Stanza 1: Bruno Prova");
    shot(h, "stanze-aperte");
    click(h, "Riporta tutti nella riunione");
    assert_eq!(rt.block_on(hear(bruno, moved)), call);
    sees(h, "Bruno Prova (muto)");
    click(h, "Spegni webcam");
}

fn organizzazione(h: &mut Harness<'_, App>, fake: &fakeoidc::Fake) {
    click(h, "Organizzazione");
    sees(h, "Persone (4)");
    sees(h, "bruno@example.com");
    shot(h, "organizzazione");
    click(h, "Aggiungi una persona");
    for (name, text) in [("Nome", "Gina"), ("Cognome", "Nuova"), ("Indirizzo di posta", "gina@example.com")] {
        let field = |h: &Harness<'_, App>| {
            h.get_by_role_and_label(eframe::egui::accesskit::Role::TextInput, name).focus();
        };
        field(h);
        h.run_ok();
        h.get_by_role_and_label(eframe::egui::accesskit::Role::TextInput, name).type_text(text);
        h.run_ok();
    }
    shot(h, "nuova-persona");
    h.get_by_label("Manda l'invito").scroll_to_me();
    h.run_ok();
    click(h, "Manda l'invito");
    sees(h, "Gina riceverà un invito per posta.");
    sees(h, "Persone (5)");
    assert_eq!(fake.store.lock().unwrap().invites.len(), 1);
    h.get_by_label("Gestisci Gina Nuova").scroll_to_me();
    h.run_ok();
    click(h, "Gestisci Gina Nuova");
    click(h, "Elimina…");
    sees(h, "Per confermare scrivi: Gina Nuova");
    h.get_by_role(eframe::egui::accesskit::Role::TextInput).focus();
    h.run_ok();
    h.get_by_role(eframe::egui::accesskit::Role::TextInput).type_text("Gina Nuova");
    h.run_ok();
    shot(h, "elimina-persona");
    click(h, "Elimina");
    sees(h, "Gina Nuova non c'è più.");
    sees(h, "Persone (4)");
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

    let mut b = Harness::builder().with_size(Vec2::new(1000.0, 720.0)).with_max_steps(8).allow_missing_glyphs();
    if std::env::var_os("SHOTS").is_some() {
        b = b.wgpu();
    }
    let mut h = b.build_eframe(|cc| {
        cc.egui_ctx.add_font_provider(Arc::new(egui_system_font_provider::SystemFontProvider::new()));
        App::new(cc)
    });
    sees(&mut h, "Bruno Prova");
    sees(&mut h, "Nessuno sta trasmettendo.");
    shot(&mut h, "team");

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
    sees(&mut h, "Chiedi il controllo");
    sees(&mut h, "Microfono chiuso");
    sees(&mut h, "Bruno Prova: Codice");
    let (_, second) = cast("Grafici");
    sees(&mut h, "Scegli uno schermo per ingrandirlo");
    std::thread::sleep(Duration::from_millis(500));
    shot(&mut h, "due-schermi");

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
    sees(&mut h, "Bruno Prova ti invita a parlare. Aprire il microfono?");
    shot(&mut h, "invito");
    click(&mut h, "No");
    rt.block_on(async {
        say(&mut bruno, Ask::Leave { share }).await;
        let open = hear(&mut bruno, |t| match t {
            Tell::Shares { shares } => Some(shares.iter().flat_map(|s| &s.guests).any(|g| g.person == me && g.mic)),
            _ => None,
        });
        assert!(!open.await);
    });

    drop((first, second));
    sees(&mut h, "Nessuno sta trasmettendo.");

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
    click(&mut h, "Chat (3)");
    click(&mut h, "Tutto il team (1)");
    sees(&mut h, "0:07");
    sees(&mut h, "Ascolta");
    click(&mut h, "Trascrivi");
    sees(&mut h, "prima scarica un modello");
    shot(&mut h, "vocale");
    click(&mut h, "Ho capito");
    click(&mut h, "Bruno Prova (2)");
    sees(&mut h, "Guardi tu la prova di ieri?");
    h.get_by_role(eframe::egui::accesskit::Role::MultilineTextInput).focus();
    h.run_ok();
    h.get_by_role(eframe::egui::accesskit::Role::MultilineTextInput).type_text("Sì, la guardo adesso 🚀");
    h.run_ok();
    click(&mut h, "Invia");
    let react = Body::React { to: "m1".into(), emoji: "👍".into() };
    rt.block_on(say(&mut bruno, Ask::Say { id: "m3".into(), to: tag.clone(), body: react }));
    let got = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Said { said: Said { body: Body::Text { text, .. }, .. }, .. } => Some(text),
        _ => None,
    }));
    assert_eq!(got, "Sì, la guardo adesso 🚀");
    sees(&mut h, "👍 1");
    sees(&mut h, "inviato");
    shot(&mut h, "chat");
    // Una cosa da mandare domani, e poi ripensarci.
    h.get_by_role(eframe::egui::accesskit::Role::MultilineTextInput).focus();
    h.run_ok();
    h.get_by_role(eframe::egui::accesskit::Role::MultilineTextInput).type_text("Ricordati la firma");
    h.run_ok();
    click(&mut h, "Manda più tardi");
    sees(&mut h, "Programma");
    shot(&mut h, "piu-tardi");
    click(&mut h, "Domani alle 9");
    sees(&mut h, "Parte domani alle 09:00: Ricordati la firma");
    shot(&mut h, "programmato");
    click(&mut h, "Annulla");
    for _ in 0..200 {
        h.run_ok();
        std::thread::sleep(Duration::from_millis(10));
        if h.query_by_label_contains("Parte domani").is_none() {
            break;
        }
    }
    assert!(h.query_by_label_contains("Parte domani").is_none());
    // Il messaggio si ritrova scrivendone un pezzo, e il tema si cambia.
    click(&mut h, "Cerca o vai a…");
    h.get_by_role(eframe::egui::accesskit::Role::TextInput).type_text("prova di");
    sees(&mut h, "Messaggio, Bruno Prova");
    shot(&mut h, "cerca");
    h.key_press(eframe::egui::Key::Enter);
    h.run_ok();
    click(&mut h, "Impostazioni");
    organizzazione(&mut h, &fake);
    click(&mut h, "Aspetto");
    click(&mut h, "Chiaro");
    click(&mut h, "Chat");
    shot(&mut h, "chat-chiara");
    // Stretta come un telefono: le sezioni in basso, un pannello alla volta.
    h.set_size(Vec2::new(420.0, 720.0));
    h.run_ok();
    shot(&mut h, "chat-stretta");
    click(&mut h, "Indietro");
    shot(&mut h, "elenco-stretto");
    h.set_size(Vec2::new(1000.0, 720.0));
    h.run_ok();
    click(&mut h, "Bruno Prova");
    for (t, name) in [("Profilo", "profilo"), ("Aspetto", "aspetto"), ("Audio", "audio"), ("Privacy", "privacy")] {
        click(&mut h, "Impostazioni");
        click(&mut h, t);
        shot(&mut h, name);
    }
    click(&mut h, "Chat");
    click(&mut h, "Chiama");
    sees(&mut h, "Anna Prova e Bruno Prova");
    let call = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Calls { calls } => calls.first().map(|c| c.id),
        _ => None,
    }));
    rt.block_on(say(&mut bruno, Ask::Join { share: call }));
    sees(&mut h, "Bruno Prova (muto)");
    webcam_lavagna_e_stanze(&mut h, &rt, &mut bruno, call);
    click(&mut h, "Registra");
    click(&mut h, "Trascrizione");
    sees(&mut h, "Tutti vedranno che stai registrando.");
    sees(&mut h, "Scarica 550 MB");
    shot(&mut h, "registra");
    click(&mut h, "Trascrizione");
    click(&mut h, "Avvia");
    sees(&mut h, "Ferma registrazione");
    let who = |on: bool| {
        move |t| match t {
            Tell::Calls { calls } => calls.first()?.people.iter().any(|p| p.recording).eq(&on).then_some(()),
            _ => None,
        }
    };
    rt.block_on(hear(&mut bruno, who(true)));
    rt.block_on(say(&mut bruno, Ask::Recording { share: call, on: true }));
    sees(&mut h, "Bruno Prova sta registrando");
    shot(&mut h, "registrazione");
    rt.block_on(say(&mut bruno, Ask::Recording { share: call, on: false }));
    let stop = h.get_all_by_label_contains("Ferma registrazione").next().unwrap();
    stop.click();
    sees(&mut h, "Salvato: chiamata-");
    rt.block_on(hear(&mut bruno, who(false)));
    click(&mut h, "Ok");
    click(&mut h, "Calendario");
    click(&mut h, "Nuova riunione");
    h.get_by_label("Titolo").focus();
    h.run_ok();
    h.get_by_label("Titolo").type_text("Punto della settimana");
    h.run_ok();
    click(&mut h, "Link per chi non ha un account");
    shot(&mut h, "riunione-nuova");
    click(&mut h, "Crea riunione");
    sees(&mut h, "Riunione salvata.");
    sees(&mut h, "Copia link");
    shot(&mut h, "calendario");
    click(&mut h, "Esci dalla chiamata");
    rt.block_on(say(&mut bruno, Ask::Leave { share: call }));
    rt.block_on(say(&mut bruno, Ask::Call { title: "Bruno e Anna".into(), only: vec![tag], meeting: None }));
    sees(&mut h, "Bruno Prova ti sta chiamando");
    shot(&mut h, "squilla");
    click(&mut h, "Ignora");

    // Dal team si può dare un link anche a chi non ha un account.
    click(&mut h, "Trasmetti");
    if h.query_by_value("Schermata di prova").is_none() {
        sees(&mut h, "Aggiorna");
        h.get_all_by_role(eframe::egui::accesskit::Role::ComboBox).next().unwrap().click();
        click(&mut h, "Schermata di prova");
    }
    click(&mut h, "Inizia a trasmettere");
    sees(&mut h, "In onda, non guarda ancora nessuno");
    assert!(h.query_by_label("Copia link").is_none(), "il link nasce spento");
    click(&mut h, "Link aperto a tutti");
    sees(&mut h, "Copia link");
    shot(&mut h, "link-aperto");
    click(&mut h, "Link aperto a tutti");
    for _ in 0..100 {
        h.run_ok();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(h.query_by_label("Copia link").is_none());
    click(&mut h, "Ferma");
    let _ = std::fs::remove_dir_all(dir);
}
