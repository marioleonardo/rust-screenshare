//! Messaggi, file, chiamate e riunioni, con il server vero e una posta finta.

use fakeoidc::Fake;
use futures_util::{SinkExt, StreamExt};
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use screenshare::chat::{Content, Tick};
use screenshare::login;
use screenshare::team::{Lobby, Phase, State};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use video::chat::*;
use video::team::*;

/// La cartella dell'app è una per processo: una prova alla volta.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Server {
    addr: String,
    fake: Arc<Fake>,
    mail: Arc<Mutex<Vec<String>>>,
    stop: tokio::sync::oneshot::Sender<()>,
    cfg: relay::Config,
}

/// Un server di posta che accetta tutto e tiene i messaggi.
async fn smtp() -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let all = Arc::new(Mutex::new(Vec::new()));
    let out = all.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let out = out.clone();
            tokio::spawn(async move {
                let (r, mut w) = s.into_split();
                let mut lines = BufReader::new(r).lines();
                w.write_all(b"220 prova\r\n").await.unwrap();
                let mut letter: Option<String> = None;
                while let Ok(Some(l)) = lines.next_line().await {
                    let answer = match &mut letter {
                        Some(t) if l == "." => {
                            out.lock().unwrap().push(std::mem::take(t));
                            letter = None;
                            "250 ok\r\n"
                        }
                        Some(t) => {
                            t.push_str(&l);
                            t.push('\n');
                            continue;
                        }
                        None if l == "DATA" => {
                            letter = Some(String::new());
                            "354 avanti\r\n"
                        }
                        None if l == "QUIT" => "221 ciao\r\n",
                        None => "250 ok\r\n",
                    };
                    if w.write_all(answer.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, all)
}

async fn server() -> Server {
    // Una cartella per server: quello di prima può salvare ancora mentre si chiude.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("proj-messaggi-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::env::set_var("PROJ_HOME", dir.join("app"));
    let fake = Fake::start(0).await;
    let oidc = Oidc {
        issuer: fake.issuer.clone(),
        client_id: "app".into(),
        web_client_id: "web".into(),
        ..Default::default()
    };
    let (port, mail) = smtp().await;
    let smtp = relay::Smtp {
        url: relay::Secret(format!("smtp://127.0.0.1:{port}")),
        from: "team@example.com".into(),
        server: "https://schermo.example".into(),
    };
    let cfg = relay::Config {
        oidc: Some(oidc),
        smtp: Some(smtp),
        data: Some(dir.join("server")),
        max_file: 1 << 20,
        guests: true,
        history: Rule::Choice,
        encryption: Rule::Choice,
        // Con AMQP_PROVA le code stanno su un RabbitMQ vero.
        amqp: std::env::var("AMQP_PROVA").ok().map(relay::Secret),
        ..Default::default()
    };
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let (stop, end) = tokio::sync::oneshot::channel();
    tokio::spawn(relay::serve(l, cfg.clone(), async move { drop(end.await) }));
    Server { addr, fake, mail, stop, cfg }
}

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

fn lobby(addr: &str, kind: Kind) -> Lobby {
    Lobby::start(addr.into(), "pc".into(), kind, Arc::new(|| {}))
}

#[track_caller]
fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(15), "mai successo: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn ready(l: &Lobby) -> State {
    wait("collegata", || l.state().phase == Phase::Online && l.state().post.is_some());
    l.state()
}

async fn peer(s: &Server, who: &str, keeps: bool) -> Socket {
    let (id_token, access_token) = s.fake.login(who, "app");
    let mut ws = dial(&format!("{}/team", s.addr.replace("http", "ws")), 1 << 20).await.unwrap();
    let kind = Kind::Window;
    let hello = Ask::Hello {
        version: TEAM_VERSION,
        level: LEVEL,
        id_token,
        access_token,
        device: who.into(),
        kind,
        name: "portatile".into(),
        web: false,
    };
    say(&mut ws, hello).await;
    say(&mut ws, Ask::Inbox { keeps }).await;
    ws
}

async fn say(ws: &mut Socket, a: Ask) {
    ws.send(Message::text(json(&a))).await.unwrap();
}

#[track_caller]
fn hear<'a, T: 'a>(ws: &'a mut Socket, f: impl Fn(Tell) -> Option<T> + 'a) -> impl Future<Output = T> + 'a {
    let from = std::panic::Location::caller();
    let find = async move {
        loop {
            if let Message::Text(t) = ws.next().await.expect("chiuso").unwrap() {
                if let Some(v) = parse(&t).ok().and_then(&f) {
                    return v;
                }
            }
        }
    };
    async move {
        let r = tokio::time::timeout(Duration::from_secs(10), find).await;
        r.unwrap_or_else(|_| panic!("messaggio mai arrivato: {from}"))
    }
}

async fn letter(ws: &mut Socket) -> (u64, Said) {
    let r = hear(ws, |t| match t {
        Tell::Said { n, said } if !matches!(said.body, Body::Seen { .. }) => Some((n, said)),
        _ => None,
    });
    r.await
}

fn text(t: &str) -> Body {
    Body::text(t)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messaggi_e_file_restano_sui_computer() {
    let _one = ONE.lock().await;
    let s = server().await;
    sign_in(&s.addr, "anna").await;
    let anna = lobby(&s.addr, Kind::Window);
    let me = ready(&anna).me.unwrap();
    let bruno = peer(&s, "bruno", true).await;
    let mut dario = peer(&s, "dario", true).await;
    wait("Bruno in rubrica", || anna.state().contacts.len() == 2);
    assert!(anna.state().contacts.iter().all(|c| c.name != "Dario Prova"), "altra organizzazione");
    let b = anna.state().contacts.into_iter().find(|c| c.tag != me.tag).unwrap().tag;

    // Chi è scollegato trova tutto quando torna.
    drop(bruno);
    tokio::time::sleep(Duration::from_millis(300)).await;
    anna.say(&b, text("ciao 👋")).unwrap();
    let file = std::env::temp_dir().join(format!("proj-allegato-{}.txt", std::process::id()));
    std::fs::write(&file, "contenuto").unwrap();
    anna.send_file(&b, file.clone()).unwrap();
    anna.say(EVERYONE, text("a tutti")).unwrap();
    let ticks = || {
        let all =
            anna.book(|k| k.threads().values().flat_map(|t| t.messages.iter().map(|m| m.tick)).collect::<Vec<_>>());
        all.unwrap()
    };
    wait("spediti", || ticks().len() == 3 && ticks().iter().all(|t| *t == Tick::Sent));
    let mut bruno = peer(&s, "bruno", true).await;
    let mut got = Vec::new();
    for _ in 0..3 {
        got.push(letter(&mut bruno).await);
    }
    let first = got.iter().find(|g| g.1.body == text("ciao 👋")).unwrap().1.clone();
    let (n, id) = got
        .iter()
        .find_map(|g| match &g.1.body {
            Body::File { file, name, size: 9, .. } if name.ends_with(".txt") => Some((g.0, file.clone())),
            _ => None,
        })
        .unwrap();
    let web = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("{}/team/file/{id}", s.addr);
    assert_eq!(web.get(&url).bearer_auth("falso").send().await.unwrap().status(), 401);
    // Il PIN di Bruno viene con la posta.
    say(&mut bruno, Ask::Inbox { keeps: true }).await;
    let pass = hear(&mut bruno, |t| match t {
        Tell::Ready { pass, .. } => Some(pass),
        _ => None,
    })
    .await;
    let r = web.get(&url).bearer_auth(&pass).send().await.unwrap();
    assert_eq!(r.text().await.unwrap(), "contenuto");
    // Riaprendo la posta, quello che non si era confermato torna.
    let mut again = Vec::new();
    for _ in 0..3 {
        again.push(letter(&mut bruno).await);
    }
    let n = again.iter().find(|g| matches!(&g.1.body, Body::File { .. })).map_or(n, |g| g.0);
    for (n, _) in &again {
        say(&mut bruno, Ask::Got { n: *n }).await;
    }
    let _ = n;
    // Appena lo hanno tutti, il file sparisce dal server.
    let dir = s.cfg.data.clone().unwrap().join("file");
    wait("file tolto dal server", || std::fs::read_dir(&dir).unwrap().next().is_none());

    // Risposta, reazione, letto.
    let b_id = |i: &str| format!("bruno-{i}");
    say(&mut bruno, Ask::Say { id: b_id("1"), to: me.tag.clone(), body: text("eccomi") }).await;
    let react = Body::React { to: first.id.clone(), emoji: "🎉".into() };
    say(&mut bruno, Ask::Say { id: b_id("2"), to: me.tag.clone(), body: react }).await;
    let seen = Body::Seen { ids: vec![first.id.clone()], read: true };
    say(&mut bruno, Ask::Say { id: b_id("3"), to: me.tag.clone(), body: seen }).await;
    let find = |id: &str| anna.book(|k| k.thread(&b).unwrap().messages.iter().find(|m| m.id == id).cloned()).flatten();
    wait("risposta", || find(&b_id("1")).is_some());
    wait("letto", || find(&first.id).is_some_and(|m| m.tick == Tick::Read && m.reactions[&b] == "🎉"));
    assert_eq!(anna.book(|k| k.unread()), Some(1));
    assert!(anna.take_notes().iter().any(|n| n == &("Bruno Prova".to_string(), "eccomi".to_string())));
    anna.read(&b);
    let read = hear(&mut bruno, |t| match t {
        Tell::Said { said: Said { body: Body::Seen { ids, read: true }, .. }, .. } => Some(ids),
        _ => None,
    });
    assert_eq!(read.await, [b_id("1")]);

    // Bruno manda un file: si scarica da solo e il server lo dimentica.
    let r = web.post(format!("{}/team/file", s.addr)).bearer_auth(&pass).body("foto").send().await.unwrap();
    let id = r.text().await.unwrap();
    let body = Body::File { name: "../../foto.png".into(), size: 4, file: id, key: None, voice: None };
    say(&mut bruno, Ask::Say { id: b_id("4"), to: me.tag.clone(), body }).await;
    let path = || match find(&b_id("4"))?.content {
        Content::File { path, .. } => path,
        _ => None,
    };
    wait("file scaricato", || path().is_some());
    let p = path().unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"foto");
    assert!(p.starts_with(login::folder()), "{p:?}");
    // Più volte e più grande dei buffer: chi spedisce deve leggere il motivo, non una linea caduta.
    for _ in 0..5 {
        let r = web.post(format!("{}/team/file", s.addr)).bearer_auth(&pass).body(vec![0; 12 << 20]).send().await;
        let r = r.unwrap();
        assert_eq!(r.status(), 413);
        assert!(r.text().await.unwrap().contains("supera"));
    }

    // Un'altra organizzazione non può scrivere qui.
    say(&mut dario, Ask::Say { id: "x".into(), to: me.tag.clone(), body: text("no") }).await;
    let e = hear(&mut dario, |t| match t {
        Tell::Unsent { message, .. } => Some(message),
        _ => None,
    });
    assert!(e.await.contains("non è nel team"));

    // Riaprendo l'app la conversazione c'è ancora. A finestra chiusa la posta la prende l'agente.
    let old = anna.book(|k| k.thread(&b).unwrap().messages.clone()).unwrap();
    drop(anna);
    let agent = lobby(&s.addr, Kind::Agent);
    ready(&agent);
    say(&mut bruno, Ask::Say { id: b_id("5"), to: me.tag.clone(), body: text("mentre non c'eri") }).await;
    wait("notifica dell'agente", || agent.take_notes().iter().any(|n| n.1 == "mentre non c'eri"));
    let anna = lobby(&s.addr, Kind::Window);
    ready(&anna);
    let new = anna.book(|k| k.thread(&b).unwrap().messages.clone()).unwrap();
    assert_eq!(new[..old.len()], old[..]);
    assert_eq!(new.last().unwrap().content, Content::Text("mentre non c'eri".into()));
    std::fs::remove_file(file).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn riunioni_chiamate_e_ospiti() {
    let _one = ONE.lock().await;
    let s = server().await;
    sign_in(&s.addr, "anna").await;
    let anna = lobby(&s.addr, Kind::Window);
    let me = ready(&anna).me.unwrap();
    let mut bruno = peer(&s, "bruno", true).await;
    let start = screenshare::chat::now() / 1000 + 600;
    let new = Meeting {
        title: "Punto, settimanale".into(),
        start,
        minutes: 30,
        emails: vec!["ospite@example.com".into()],
        ..Meeting::default()
    };
    anna.ask(Ask::Plan { meeting: Meeting { emails: vec!["non valido".into()], ..new.clone() } });
    wait("rifiutata", || anna.take(|s| &mut s.planned).is_some_and(|p| !p.1));
    anna.ask(Ask::Plan { meeting: new });
    wait("spedita", || anna.take(|s| &mut s.planned).is_some_and(|p| p.1 && p.0.contains("spediti")));
    let m = anna.state().meetings[0].clone();
    let post = s.mail.lock().unwrap().join("\n");
    assert!(post.contains("To: ospite@example.com") && post.contains("text/calendar"), "{post}");
    let plain = post.replace("=\n", "").replace("=3D", "=");
    assert!(plain.contains(&format!("#riunione={}&pin=", m.id)), "{plain}");
    // Gli indirizzi li vede solo chi organizza.
    let his = hear(&mut bruno, |t| match t {
        Tell::Meetings { meetings } if !meetings.is_empty() => Some(meetings[0].clone()),
        _ => None,
    });
    let his = his.await;
    assert!(his.emails.is_empty() && m.emails.len() == 1 && his.link == m.link);
    say(&mut bruno, Ask::Cancel { meeting: m.id.clone() }).await;
    let r = hear(&mut bruno, |t| match t {
        Tell::Planned { ok, .. } => Some(ok),
        _ => None,
    });
    assert!(!r.await, "solo chi l'ha creata può annullarla");

    // L'ospite entra solo a riunione iniziata, e vede solo quella.
    let guest = |pin: String| {
        let (url, meeting) = (format!("{}/team", s.addr.replace("http", "ws")), m.id.clone());
        async move {
            let mut ws = dial(&url, 1 << 20).await.unwrap();
            say(
                &mut ws,
                Ask::Guest {
                    version: TEAM_VERSION,
                    level: LEVEL,
                    name: "Carla".into(),
                    meeting,
                    pin,
                    device: String::new(),
                },
            )
            .await;
            ws
        }
    };
    let error = |t| match t {
        Tell::Error { message, again, .. } => Some((message, again)),
        _ => None,
    };
    let pin = m.link.clone().unwrap();
    assert!(!hear(&mut guest("sbagliato".into()).await, error).await.1);
    assert!(hear(&mut guest(pin.clone()).await, error).await.1);
    anna.ask(Ask::Share { title: "Privato".into(), only: vec![], group: None });
    wait("schermo fuori dalla riunione", || anna.state().granted.is_some());
    let g = anna.take(|s| &mut s.granted).unwrap();
    let role = video::proto::Role::Publisher;
    let _video = relay::client::connect(&s.addr, role, &g.room, &g.pin, &g.key).await.unwrap();
    anna.call(String::new(), vec![], Some(m.id.clone()));
    wait("in riunione", || anna.state().in_call().is_some_and(|c| c.people.len() == 1));
    let call = anna.state().call.unwrap();
    assert_eq!(anna.state().mic, None, "il microfono resta chiuso");
    let mut carla = guest(pin.clone()).await;
    let first = hear(&mut carla, |t| match t {
        Tell::Called { share } => Some(share),
        _ => None,
    });
    assert_eq!(first.await, call);
    let shares = hear(&mut carla, |t| match t {
        Tell::Shares { shares } => Some(shares),
        Tell::People { people } => {
            assert!(people.is_empty(), "un ospite non vede chi c'è nel team");
            None
        }
        _ => None,
    });
    assert!(shares.await.is_empty(), "lo schermo fuori dalla riunione non si vede");
    say(&mut carla, Ask::Say { id: "z".into(), to: me.tag.clone(), body: text("no") }).await;
    wait("Carla dentro", || {
        anna.state().in_call().is_some_and(|c| c.people.iter().any(|p| p.name == "Carla (ospite)"))
    });
    assert!(anna.state().people.iter().all(|p| p.name != "Carla (ospite)"));

    // La voce di Carla arriva ad Anna.
    say(&mut carla, Ask::Mic { share: call, on: true }).await;
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    for seq in 0..10 {
        let p = enc.encode_vec_float(&[0.1; SAMPLES], MAX_VOICE).unwrap();
        carla.send(Message::binary(pack_voice(Voice { seq, share: call, by: 0 }, &p))).await.unwrap();
    }
    wait("voce", || !anna.state().talking.is_empty());
    let who = *anna.state().talking.keys().next().unwrap();
    assert_eq!(anna.state().name(who.1), "Carla (ospite)");

    // Chi registra si vede, anche da ospite.
    anna.recording(Some(call));
    let seen = hear(&mut carla, |t| match t {
        Tell::Calls { calls } => calls[0].people.iter().find(|p| p.recording).map(|p| p.name.clone()),
        _ => None,
    });
    assert_eq!(seen.await, "Anna Prova");
    anna.recording(None);

    // Lo schermo mostrato in riunione arriva a chi c'è, non agli altri.
    anna.ask(Ask::Share { title: "In riunione".into(), only: vec![], group: None });
    wait("permesso", || anna.state().granted.is_some());
    let g = anna.take(|s| &mut s.granted).unwrap();
    let _second = relay::client::connect(&s.addr, role, &g.room, &g.pin, &g.key).await.unwrap();
    let seen = hear(&mut carla, |t| match t {
        Tell::Shares { shares } if !shares.is_empty() => Some(shares),
        _ => None,
    });
    let seen = seen.await;
    assert_eq!((seen.len(), seen[0].title.as_str()), (1, "In riunione"));
    let viewer = video::proto::Role::Viewer;
    relay::client::connect(&s.addr, viewer, &seen[0].room, &seen[0].pin, "").await.expect("l'ospite guarda");
    say(&mut bruno, Ask::Join { share: 1 }).await;
    wait("Anna ha due schermi", || anna.state().shares.len() == 2);
    let his = hear(&mut bruno, |t| match t {
        Tell::Shares { shares } if !shares.is_empty() => Some(shares),
        _ => None,
    });
    assert!(his.await.iter().all(|x| x.title == "Privato"));

    // Riunione annullata: fuori gli ospiti, e chi era invitato lo sa.
    anna.ask(Ask::Cancel { meeting: m.id.clone() });
    wait("annullata", || anna.state().meetings.is_empty() && anna.state().call.is_none());
    let closed = async { while let Some(Ok(_)) = carla.next().await {} };
    tokio::time::timeout(Duration::from_secs(5), closed).await.expect("l'ospite è rimasto dentro");
    wait("avviso di annullamento", || s.mail.lock().unwrap().iter().any(|m| m.contains("method=CANCEL")));

    // Una chiamata a una persona squilla solo a lei.
    let b = anna.state().contacts.into_iter().find(|c| c.tag != me.tag).unwrap().tag;
    anna.call("Anna e Bruno".into(), vec![b], None);
    let ring = hear(&mut bruno, |t| match t {
        Tell::Calls { calls } => calls.into_iter().find(|c| c.ring),
        _ => None,
    });
    let c = ring.await;
    say(&mut bruno, Ask::Join { share: c.id }).await;
    wait("Bruno risponde", || anna.state().in_call().is_some_and(|c| c.people.len() == 2));
    anna.hang_up();
    say(&mut bruno, Ask::Leave { share: c.id }).await;
    wait("chiusa", || anna.state().calls.is_empty());

    // Le riunioni sopravvivono a un riavvio del server.
    let keep = Meeting { title: "Resta".into(), start, minutes: 30, ..Meeting::default() };
    anna.ask(Ask::Plan { meeting: keep });
    wait("salvata", || anna.state().meetings.len() == 1);
    let saved = s.cfg.data.clone().unwrap().join("team.json");
    wait("su disco", || std::fs::read_to_string(&saved).is_ok_and(|t| t.contains("Resta")));
    drop(s.stop);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(relay::serve(l, s.cfg.clone(), std::future::pending()));
    let again = Server { addr, ..s_like(&s.fake, &s.mail, &s.cfg) };
    let mut bruno = peer(&again, "bruno", true).await;
    let kept = hear(&mut bruno, |t| match t {
        Tell::Meetings { meetings } => Some(meetings),
        _ => None,
    });
    assert_eq!(kept.await[0].title, "Resta");
}

fn s_like(fake: &Arc<Fake>, mail: &Arc<Mutex<Vec<String>>>, cfg: &relay::Config) -> Server {
    let stop = tokio::sync::oneshot::channel().0;
    Server { addr: String::new(), fake: fake.clone(), mail: mail.clone(), stop, cfg: cfg.clone() }
}

/// Basta che lo voglia uno: da lì in poi il server vede solo testo cifrato.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn una_chat_cifrata_la_leggono_solo_loro() {
    let _one = ONE.lock().await;
    let s = server().await;
    sign_in(&s.addr, "anna").await;
    let anna = lobby(&s.addr, Kind::Window);
    let me = ready(&anna).me.unwrap().tag;
    let mut bruno = peer(&s, "bruno", true).await;
    wait("Bruno in rubrica", || anna.state().contacts.len() == 2);
    let b = anna.state().contacts.into_iter().find(|c| c.tag != me).unwrap().tag;

    let mut ring = seal::Ring::new(&b);
    assert!(ring.unlock(&seal::new_code()));
    say(&mut bruno, Ask::Key { key: ring.public().unwrap(), replace: false }).await;
    wait("la chiave di Bruno", || anna.state().card(&b).is_some_and(|c| !c.key.is_empty()));
    let (with, to) = (me.clone(), b.clone());
    anna.prefer(|w| w.seal.push(to));
    let mut office = Office::default();
    while !ring.must(&office, &me) || !office.cards.iter().any(|c| c.tag == me && !c.key.is_empty()) {
        let next = hear(&mut bruno, |t| match t {
            Tell::Cards { cards } => Some((Some(cards), None)),
            Tell::Office { office } => Some((None, Some(office))),
            _ => None,
        });
        match next.await {
            (Some(cards), _) => office.cards = cards,
            (_, Some(o)) => office = Office { cards: std::mem::take(&mut office.cards), ..*o },
            _ => {}
        }
        ring.learn(&office);
    }
    wait("la conversazione è cifrata", || anna.book(|k| k.sealed(&b)).unwrap());

    anna.say(&b, text("segreto")).unwrap();
    let (_, said) = letter(&mut bruno).await;
    assert!(!json(&said).contains("segreto"), "il server lo vede");
    let open = |said: &Said| ring.unwrap(said).ok().unwrap();
    assert!(matches!(open(&said), Body::Text { text, .. } if text == "segreto"));

    anna.send_voice(&b, &vec![vec![0xf8, 0xff, 0xfe]; 60]).unwrap();
    let (_, said) = letter(&mut bruno).await;
    let Body::File { name, key: Some(_), voice: Some(2), .. } = open(&said) else { panic!("non è un vocale") };
    assert!(name.starts_with("vocale-") && name.ends_with(".ogg"));

    let file = std::env::temp_dir().join(format!("proj-segreto-{}.txt", std::process::id()));
    std::fs::write(&file, "dentro").unwrap();
    anna.send_file(&b, file.clone()).unwrap();
    let (_, said) = letter(&mut bruno).await;
    let Body::File { name, key, .. } = open(&said) else { panic!("non è un file") };
    assert!(name.ends_with(".txt") && key.is_some());

    let id = "da-bruno".to_string();
    let body = ring.wrap(&office, &with, &id, &text("anche io")).unwrap();
    say(&mut bruno, Ask::Say { id, to: with, body }).await;
    let last = || anna.book(|k| k.thread(&b).and_then(|t| t.messages.last().cloned())).flatten();
    wait("la risposta", || last().is_some_and(|m| m.content == Content::Text("anche io".into()) && m.sealed));
    let _ = std::fs::remove_file(file);
    drop(s.stop);
}
