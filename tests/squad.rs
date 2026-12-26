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

#[test]
fn lo_schermo_del_collega_si_apre_da_solo() {
    let dir = std::env::temp_dir().join(format!("proj-squadra-{}", std::process::id()));
    std::env::set_var("PROJ_HOME", &dir);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (addr, mut bruno, _fake) = rt.block_on(async {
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
    let tag = rt.block_on(async {
        say(&mut bruno, Ask::Inbox { keeps: true }).await;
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
    click(&mut h, "Chat (2)");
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
    // Il messaggio si ritrova scrivendone un pezzo, e il tema si cambia.
    click(&mut h, "Cerca o vai a…");
    h.get_by_role(eframe::egui::accesskit::Role::TextInput).type_text("prova di");
    sees(&mut h, "Messaggio, Bruno Prova");
    shot(&mut h, "cerca");
    h.key_press(eframe::egui::Key::Enter);
    h.run_ok();
    click(&mut h, "Impostazioni");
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
