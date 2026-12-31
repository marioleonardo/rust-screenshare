//! Gruppi, cronologia, cifratura obbligata, avvisi per posta: quello che decide il server.

use fakeoidc::Fake;
use futures_util::{SinkExt, StreamExt};
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use relay::Config;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};
use video::ally::*;
use video::board::{Op, Stroke};
use video::chat::*;
use video::team::*;

struct Server {
    addr: String,
    fake: Arc<Fake>,
    cfg: Config,
    stop: oneshot::Sender<()>,
}

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rustrovo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

async fn run(fake: Arc<Fake>, cfg: Config) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let (stop, end) = oneshot::channel();
    tokio::spawn(relay::serve(l, cfg.clone(), async { drop(end.await) }));
    Server { addr, fake, cfg, stop }
}

async fn server(cfg: Config) -> Server {
    let fake = Fake::start(0).await;
    let oidc = Oidc {
        issuer: fake.issuer.clone(),
        client_id: "app".into(),
        web_client_id: "web".into(),
        ..Default::default()
    };
    run(fake, Config { oidc: Some(oidc), ..cfg }).await
}

struct One {
    ws: Socket,
    /// L'ultimo arrivato.
    now: Option<Office>,
    tag: String,
    pass: String,
}

impl One {
    /// `keeps`: come l'app, che conserva i messaggi; il browser no.
    async fn enter(s: &Server, who: &str, keeps: bool) -> One {
        One::with(s, who, keeps, LEVEL).await
    }

    async fn with(s: &Server, who: &str, keeps: bool, level: u32) -> One {
        let (id_token, access_token) = s.fake.login(who, "app");
        let mut ws = dial(&format!("ws://{}/team", s.addr), 1 << 20).await.unwrap();
        let hello = Ask::Hello {
            version: TEAM_VERSION,
            level,
            id_token,
            access_token,
            device: who.into(),
            kind: Kind::Window,
            name: "portatile".into(),
            web: false,
        };
        ws.send(Message::text(json(&hello))).await.unwrap();
        let mut one = One { ws, now: None, tag: String::new(), pass: String::new() };
        one.tag = one.hear(|t| if let Tell::Welcome { me, .. } = t { Some(me.tag) } else { None }).await;
        one.ask(Ask::Inbox { keeps }).await;
        one.pass = one.hear(|t| if let Tell::Ready { pass, .. } = t { Some(pass) } else { None }).await;
        one
    }

    async fn ask(&mut self, a: Ask) {
        self.ws.send(Message::text(json(&a))).await.unwrap();
    }

    async fn hear<T>(&mut self, f: impl Fn(Tell) -> Option<T>) -> T {
        let mut last = Vec::new();
        let find = async {
            loop {
                if let Message::Text(t) = self.ws.next().await.expect("chiuso").unwrap() {
                    last.push(t.to_string());
                    let t: Tell = parse(&t).unwrap();
                    if let Tell::Office { office } = &t {
                        self.now = Some(*office.clone());
                    }
                    if let Some(v) = f(t) {
                        return v;
                    }
                }
            }
        };
        let r = timeout(Duration::from_secs(10), find).await;
        r.unwrap_or_else(|_| panic!("messaggio mai arrivato, ma questi sì: {last:#?}"))
    }

    async fn office(&mut self, f: impl Fn(&Office) -> bool) -> Office {
        self.hear(|t| match t {
            Tell::Office { office } if f(&office) => Some(*office),
            _ => None,
        })
        .await
    }

    async fn notice(&mut self) -> String {
        self.hear(|t| match t {
            Tell::Notice { message } => Some(message),
            _ => None,
        })
        .await
    }

    /// L'errore, se il server lo rifiuta.
    async fn say(&mut self, id: &str, to: &str, body: Body) -> Result<(), String> {
        self.ask(Ask::Say { id: id.into(), to: to.into(), body }).await;
        self.hear(|t| match t {
            Tell::Sent { id: i, .. } if i == id => Some(Ok(())),
            Tell::Unsent { id: i, message } if i == id => Some(Err(message)),
            _ => None,
        })
        .await
    }

    async fn letter(&mut self) -> Said {
        self.hear(|t| match t {
            Tell::Said { said, .. } => Some(said),
            _ => None,
        })
        .await
    }

    async fn past(&mut self, with: &str) -> Vec<String> {
        // La cronologia si scrive subito dopo la consegna.
        sleep(Duration::from_millis(100)).await;
        self.ask(Ask::Past { with: with.into(), before: u64::MAX }).await;
        self.hear(|t| match t {
            Tell::Past { with: w, said, .. } if w == with => Some(said.into_iter().map(|s| s.id).collect()),
            Tell::Notice { message } => Some(vec![message]),
            _ => None,
        })
        .await
    }
}

fn wishes(f: impl Fn(&mut Wishes)) -> Ask {
    let mut wishes = Wishes::default();
    f(&mut wishes);
    Ask::Prefer { wishes }
}

#[tokio::test]
async fn cronologia_solo_se_qualcuno_la_vuole() {
    let dir = folder("cronologia");
    let s = server(Config { data: Some(dir.clone()), ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", false).await;
    let mut elena = One::enter(&s, "elena", false).await;
    let (a, b) = (anna.tag.clone(), bruno.tag.clone());

    anna.say("1", &b, Body::text("non si conserva")).await.unwrap();
    assert!(anna.past(&b).await.is_empty());

    // Basta che la accenda uno dei due, e l'altro lo vede.
    bruno.ask(wishes(|w| w.keep = vec![a.clone()])).await;
    anna.office(|o| o.kept == [b.clone()]).await;
    bruno.office(|o| o.kept == [a.clone()] && o.mine.keep == [a.clone()]).await;
    anna.say("2", &b, Body::text("si conserva")).await.unwrap();
    bruno.say("3", &a, Body::text("anche questo")).await.unwrap();
    anna.say("4", EVERYONE, Body::text("ma non questo")).await.unwrap();
    assert_eq!(anna.past(&b).await, ["2", "3"]);
    assert_eq!(bruno.past(&a).await, ["2", "3"]);
    assert!(elena.past(&a).await.is_empty() && elena.past(EVERYONE).await.is_empty());

    // Un allegato resta anche dopo che tutti lo hanno preso.
    let web = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{}/team/file", s.addr);
    let r = web.post(&url).bearer_auth(&anna.pass).body("foto").send().await.unwrap();
    let file = r.text().await.unwrap();
    let body = Body::File { name: "a.png".into(), size: 4, file: file.clone(), key: None, voice: None };
    anna.say("5", &b, body).await.unwrap();
    // Riaprendo la posta torna tutto quello che non ha confermato.
    bruno.ask(Ask::Inbox { keeps: false }).await;
    bruno.hear(|t| matches!(t, Tell::Ready { .. }).then_some(())).await;
    for _ in 0..4 {
        let n = bruno.hear(|t| if let Tell::Said { n, .. } = t { Some(n) } else { None }).await;
        bruno.ask(Ask::Got { n }).await;
    }
    sleep(Duration::from_millis(300)).await;
    assert!(std::fs::read_dir(dir.join("file")).unwrap().next().is_none());
    let r = web.get(format!("{url}/{file}")).bearer_auth(&bruno.pass).send().await.unwrap();
    assert_eq!(r.text().await.unwrap(), "foto");

    // Un riavvio non perde nulla.
    anna.say("6", &b, Body::text("ultimo")).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    drop(s.stop);
    sleep(Duration::from_millis(500)).await;
    let s = run(s.fake.clone(), s.cfg).await;
    let mut anna = One::enter(&s, "anna", true).await;
    assert_eq!(anna.past(&b).await, ["2", "3", "5", "6"]);
    anna.say("7", &b, Body::Delete { to: "2".into() }).await.unwrap();
    anna.say("8", &b, Body::Delete { to: "3".into() }).await.unwrap();
    assert_eq!(anna.past(&b).await, ["3", "5", "6", "7"], "si eliminano solo i propri");
    anna.ask(Ask::Purge { with: EVERYONE.into() }).await;
    assert!(anna.notice().await.contains("solo chi"));
    anna.ask(Ask::Purge { with: b.clone() }).await;
    assert!(anna.notice().await.contains("cancellata"));
    assert!(anna.past(&b).await.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn gruppi_chiusi_e_canali_aperti() {
    let dir = folder("gruppi");
    let s = server(Config { data: Some(dir.clone()), history: Rule::On, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut elena = One::enter(&s, "elena", true).await;
    let mut dario = One::enter(&s, "dario", true).await;
    let group = Group { name: " Progetto ".into(), members: vec![bruno.tag.clone()], ..Group::default() };
    anna.ask(Ask::Group { group }).await;
    let g = bruno.office(|o| !o.groups.is_empty()).await.groups.remove(0);
    assert!(is_group(&g.id) && g.name == "Progetto" && g.members.len() == 2 && g.by == anna.tag);

    anna.say("1", &g.id, Body::text("solo per noi")).await.unwrap();
    let l = bruno.letter().await;
    assert_eq!((l.to.as_str(), l.with(&bruno.tag)), (g.id.as_str(), g.id.as_str()));
    // Chi è fuori non scrive, non legge e non lo cambia.
    for x in [&mut elena, &mut dario] {
        assert!(x.say("x", &g.id, Body::text("no")).await.unwrap_err().contains("non c'è"));
        assert!(x.past(&g.id).await[0].contains("non c'è"));
        x.ask(Ask::Group { group: Group { members: vec![x.tag.clone()], ..g.clone() } }).await;
        assert!(x.notice().await.contains("solo chi"));
    }

    // Chi entra dopo non vede quello che si è detto prima.
    let members = vec![bruno.tag.clone(), elena.tag.clone()];
    anna.ask(Ask::Group { group: Group { members, ..g.clone() } }).await;
    elena.office(|o| !o.groups.is_empty()).await;
    anna.say("2", &g.id, Body::text("ciao Elena")).await.unwrap();
    assert_eq!(elena.past(&g.id).await, ["2"]);
    assert_eq!(bruno.past(&g.id).await, ["1", "2"]);
    elena.ask(Ask::Quit { group: g.id.clone() }).await;
    elena.office(|o| o.groups.is_empty()).await;
    assert!(elena.say("y", &g.id, Body::text("no")).await.is_err());
    anna.ask(Ask::Group { group: Group { members: vec![], ..g.clone() } }).await;
    assert!(anna.notice().await.contains("creane una nuova"));

    // Un canale è di tutto il team, ma non delle altre organizzazioni.
    bruno.ask(Ask::Group { group: Group { name: "Novità".into(), ..Group::default() } }).await;
    let c = elena.office(|o| !o.groups.is_empty()).await.groups.remove(0);
    elena.say("3", &c.id, Body::text("ci sono")).await.unwrap();
    assert!(dario.say("z", &c.id, Body::text("no")).await.is_err());

    // Chi lo ha creato lo scioglie.
    anna.ask(Ask::Quit { group: g.id.clone() }).await;
    bruno.office(|o| o.groups.len() == 1).await;

    // Sondaggi, menzioni e "sta scrivendo".
    let poll = Body::Poll { question: "Pizza?".into(), options: vec!["sì".into(), "no".into()], many: false };
    anna.say("4", &c.id, poll).await.unwrap();
    let one = Body::Poll { question: "?".into(), options: vec!["sì".into()], many: false };
    assert!(anna.say("5", &c.id, one).await.is_err());
    anna.ask(Ask::Typing { to: c.id.clone() }).await;
    let w = bruno.hear(|t| if let Tell::Typing { with, by } = t { Some((with, by.tag)) } else { None });
    assert_eq!(w.await, (c.id.clone(), anna.tag.clone()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn una_conversazione_cifrata_non_accetta_testo_in_chiaro() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut elena = One::enter(&s, "elena", true).await;
    let (a, b, e) = (anna.tag.clone(), bruno.tag.clone(), elena.tag.clone());
    anna.say("0", &b, Body::text("in chiaro")).await.unwrap();

    // Bruno la vuole per tutto: vale per chiunque gli scriva.
    bruno.ask(Ask::Key { key: "k".repeat(86), replace: false }).await;
    bruno.ask(wishes(|w| w.seal_all = true)).await;
    anna.office(|o| o.sealed == [b.clone()]).await;
    elena.office(|o| o.sealed == [b.clone()]).await;
    let mut all = bruno.office(|o| !o.sealed.is_empty()).await.sealed;
    all.sort();
    let mut both = vec![a.clone(), e.clone()];
    both.sort();
    assert_eq!(all, both, "il canale di tutti resta leggibile a chi arriva dopo");

    for body in [Body::text("no"), Body::Edit { to: "0".into(), text: "no".into() }] {
        assert!(anna.say("1", &b, body).await.unwrap_err().contains("cifrata"));
    }
    anna.say("2", &e, Body::text("tra noi in chiaro")).await.unwrap();
    let sealed = Sealed { to: vec![(b.clone(), "x".into())], letter: true, ..Sealed::default() };
    anna.say("3", &b, Body::Sealed(sealed.clone())).await.unwrap();
    // Una chiave o preferenze senza senso non si salvano.
    bruno.ask(Ask::Key { key: "<script>".into(), replace: true }).await;
    // Un secondo computer non sostituisce per sbaglio quella che c'è.
    bruno.ask(Ask::Key { key: "z".repeat(86), replace: false }).await;
    bruno.ask(Ask::Status { status: Status::Busy, note: "in riunione".into() }).await;
    let cards = anna.hear(|t| match t {
        Tell::Cards { cards } if cards.iter().any(|c| c.status == Status::Busy) => Some(cards),
        _ => None,
    });
    let c = cards.await.into_iter().find(|c| c.tag == b).unwrap();
    assert_eq!((c.key, c.note.as_str()), ("k".repeat(86), "in riunione"));

    // Chi gestisce il server può vietarla, o volerla sempre.
    let s = server(Config { encryption: Rule::Off, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    anna.ask(wishes(|w| w.seal_all = true)).await;
    assert!(anna.office(|o| o.mine.seal_all).await.sealed.is_empty());
    assert!(anna.say("1", EVERYONE, Body::Sealed(sealed)).await.unwrap_err().contains("non accetta"));
    let s = server(Config { encryption: Rule::On, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    assert!(anna.say("1", EVERYONE, Body::text("no")).await.is_err());
}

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
                let _ = w.write_all(b"220 prova\r\n").await;
                let mut letter: Option<String> = None;
                while let Ok(Some(l)) = lines.next_line().await {
                    let answer = match &mut letter {
                        Some(t) if l == "." => {
                            out.lock().unwrap().push(std::mem::take(t));
                            letter = None;
                            "250 ok\r\n"
                        }
                        Some(t) => {
                            *t += &(l + "\n");
                            continue;
                        }
                        None if l == "DATA" => {
                            letter = Some(String::new());
                            "354 avanti\r\n"
                        }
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

#[tokio::test]
async fn un_avviso_per_posta_solo_a_chi_lo_chiede_e_non_c_e() {
    let (port, mail) = smtp().await;
    let smtp = relay::Smtp {
        url: relay::Secret(format!("smtp://127.0.0.1:{port}")),
        from: "team@example.com".into(),
        server: "https://schermo.example".into(),
    };
    let s = server(Config { smtp: Some(smtp), minute: Duration::from_millis(200), ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let elena = One::enter(&s, "elena", true).await;
    let (b, e) = (bruno.tag.clone(), elena.tag.clone());
    assert!(bruno.office(|o| o.rules.mail).await.email);
    bruno.ask(wishes(|w| w.mail = Some(1))).await;
    bruno.office(|o| o.mine.mail == Some(1)).await;
    let count = || mail.lock().unwrap().len();

    // Con la finestra aperta niente.
    anna.say("1", &b, Body::text("ci sei?")).await.unwrap();
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(count(), 0);
    drop((bruno, elena));
    sleep(Duration::from_millis(300)).await;
    anna.say("2", &b, Body::text("parola segreta")).await.unwrap();
    anna.say("3", &e, Body::text("Elena non li vuole")).await.unwrap();
    anna.say("4", EVERYONE, Body::text("nemmeno per i messaggi a tutti")).await.unwrap();
    sleep(Duration::from_millis(1800)).await;
    anna.say("5", &b, Body::text("ancora")).await.unwrap();
    sleep(Duration::from_millis(1500)).await;
    let all = mail.lock().unwrap().clone();
    assert_eq!(all.len(), 1, "uno solo finché non torna: {all:?}");
    assert!(all[0].contains("To: bruno@example.com") && all[0].contains("Anna Prova"), "{}", all[0]);
    assert!(!all[0].contains("segreta"));

    // Torna, va via, e lo nominano nel canale di tutti.
    drop(One::enter(&s, "bruno", true).await);
    sleep(Duration::from_millis(300)).await;
    let body = Body::Text { text: "@Bruno guarda".into(), reply: None, mentions: vec![b], under: None };
    anna.say("6", EVERYONE, body).await.unwrap();
    sleep(Duration::from_millis(1800)).await;
    assert_eq!(count(), 2);
}

#[tokio::test]
async fn ospiti_solo_se_il_server_vuole() {
    for guests in [false, true] {
        let s = server(Config { guests, ..Config::default() }).await;
        let mut anna = One::enter(&s, "anna", true).await;
        let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 600;
        let meeting =
            Meeting { title: "Punto".into(), start, minutes: 30, link: Some(String::new()), ..Meeting::default() };
        anna.ask(Ask::Plan { meeting }).await;
        let ok = anna.hear(|t| if let Tell::Planned { ok, .. } = t { Some(ok) } else { None });
        assert_eq!(ok.await, guests);
        let mut ws = dial(&format!("ws://{}/team", s.addr), 1 << 20).await.unwrap();
        let ask = Ask::Guest {
            version: TEAM_VERSION,
            level: LEVEL,
            name: "Carla".into(),
            meeting: "x".into(),
            pin: "y".into(),
            device: String::new(),
        };
        ws.send(Message::text(json(&ask))).await.unwrap();
        let Message::Text(t) = ws.next().await.unwrap().unwrap() else { panic!() };
        assert_eq!(t.contains("non accetta ospiti"), !guests, "{t}");
    }
}

#[tokio::test]
async fn letto_vale_su_tutti_i_computer() {
    let s = server(Config::default()).await;
    let mut one = One::enter(&s, "anna", true).await;
    let mut two = One::enter(&s, "anna", false).await;
    one.ask(Ask::Read { with: EVERYONE.into(), at: 50 }).await;
    two.office(|o| o.read.get(EVERYONE) == Some(&50)).await;
    one.ask(Ask::Read { with: EVERYONE.into(), at: 40 }).await;
    one.ask(Ask::Read { with: "b".into(), at: 60 }).await;
    let o = two.office(|o| o.read.len() == 2).await;
    assert_eq!(o.read[EVERYONE], 50, "non torna indietro");
}

async fn call(o: &mut One, meeting: Option<String>) -> u32 {
    o.ask(Ask::Call { title: "Prova".into(), only: vec![], meeting }).await;
    o.called().await
}

impl One {
    async fn called(&mut self) -> u32 {
        self.hear(|t| if let Tell::Called { share } = t { Some(share) } else { None }).await
    }

    async fn calls(&mut self, f: impl Fn(&[Call]) -> bool) -> Vec<Call> {
        self.hear(|t| match t {
            Tell::Calls { calls } if f(&calls) => Some(calls),
            _ => None,
        })
        .await
    }

    async fn board(&mut self) -> Op {
        self.hear(|t| if let Tell::Board { op, .. } = t { Some(op) } else { None }).await
    }

    /// Le webcam arrivate in questo tempo: chi, e quanto pesa.
    async fn shots(&mut self, ms: u64) -> Vec<(u32, usize)> {
        let mut all = Vec::new();
        let _ = timeout(Duration::from_millis(ms), async {
            while let Some(Ok(m)) = self.ws.next().await {
                if let Message::Binary(b) = m {
                    all.extend(unpack_camera(&b).map(|(v, j)| (v.by, j.len())));
                }
            }
        })
        .await;
        all
    }
}

#[tokio::test]
async fn webcam_solo_accese_e_solo_a_chi_e_dentro() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut carla = One::enter(&s, "carla", true).await;
    let share = call(&mut anna, None).await;
    bruno.ask(Ask::Join { share }).await;
    bruno.calls(|c| c.iter().any(|c| c.people.len() == 2)).await;
    let photo = |n: usize| Message::binary(pack_camera(Voice { seq: 1, share, by: 99 }, &vec![7; n]));
    // Spenta: non passa.
    anna.ws.send(photo(500)).await.unwrap();
    assert!(bruno.shots(200).await.is_empty());
    anna.ask(Ask::Camera { share, on: true }).await;
    let c = bruno.calls(|c| c.iter().any(|c| c.people.iter().any(|p| p.cam))).await;
    let id = c[0].people.iter().find(|p| p.cam).unwrap().person;
    for n in [500, MAX_CAMERA + 1, 600] {
        sleep(Duration::from_millis(40)).await;
        anna.ws.send(photo(n)).await.unwrap();
    }
    assert_eq!(bruno.shots(300).await, [(id, 500), (id, 600)]);
    assert!(carla.shots(100).await.is_empty());
    // Una raffica si dirada.
    for _ in 0..50 {
        anna.ws.send(photo(100)).await.unwrap();
    }
    assert!(bruno.shots(300).await.len() < 15);
    drop(s.stop);
}

#[tokio::test]
async fn stanze_separate_e_ritorno() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut carla = One::enter(&s, "carla", true).await;
    let main = call(&mut anna, None).await;
    for o in [&mut bruno, &mut carla] {
        o.ask(Ask::Join { share: main }).await;
    }
    let c = anna.calls(|c| c.iter().any(|c| c.people.len() == 3)).await;
    let id = |n: &str| c[0].people.iter().find(|p| p.name.to_lowercase().starts_with(n)).unwrap().person;
    let rooms = vec![vec![id("bruno")], vec![id("carla")]];
    // Non le apre chi non ha cominciato la chiamata.
    bruno.ask(Ask::Rooms { share: main, rooms: rooms.clone() }).await;
    bruno.notice().await;
    anna.ask(Ask::Rooms { share: main, rooms }).await;
    let (one, two) = (bruno.called().await, carla.called().await);
    assert!(one != two && one != main && two != main);
    let c = anna.calls(|c| c.iter().filter(|c| c.of == Some(main) && c.people.len() == 1).count() == 2).await;
    assert!(c.iter().all(|c| !c.ring) && c.iter().any(|c| c.id == main && c.people.len() == 1));
    // Anche con la chiamata vuota le stanze restano, e si può cambiare stanza.
    anna.ask(Ask::Join { share: one }).await;
    let c = anna.calls(|c| c.iter().any(|c| c.id == one && c.people.len() == 2)).await;
    assert_eq!(c.len(), 3);
    anna.ask(Ask::Reunite { share: main }).await;
    assert_eq!((bruno.called().await, carla.called().await), (main, main));
    let c = anna.calls(|c| c.len() == 1).await;
    assert_eq!((c[0].id, c[0].people.len()), (main, 3));
    // Usciti tutti, finisce.
    for o in [&mut anna, &mut bruno, &mut carla] {
        o.ask(Ask::Leave { share: main }).await;
    }
    anna.calls(|c| c.is_empty()).await;
    drop(s.stop);
}

#[tokio::test]
async fn la_lavagna_e_uguale_per_tutti() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let share = call(&mut anna, None).await;
    let stroke = |color| Stroke { color, points: vec![[1, 1], [900, 900]], n: 77, by: 77, ..Stroke::default() };
    // Chi non è dentro non può scriverci.
    bruno.ask(Ask::Board { share, op: Op::Add { stroke: stroke(0) } }).await;
    anna.ask(Ask::Board { share, op: Op::Add { stroke: stroke(2) } }).await;
    let first = anna.board().await;
    let Op::Add { stroke: mine } = (if matches!(first, Op::All { .. }) { anna.board().await } else { first }) else {
        panic!("non è un tratto")
    };
    assert!(mine.n == 1 && mine.by != 77 && mine.color == 2);
    bruno.ask(Ask::Join { share }).await;
    assert_eq!(bruno.board().await, Op::All { strokes: vec![mine] });
    // Il suo ultimo tratto non c'è: quello di Anna resta.
    bruno.ask(Ask::Board { share, op: Op::Undo { n: 1 } }).await;
    bruno.ask(Ask::Board { share, op: Op::Clear }).await;
    assert_eq!(bruno.board().await, Op::Clear);
    drop(s.stop);
}

#[tokio::test]
async fn i_messaggi_programmati_partono_da_soli() {
    let data = folder("dopo");
    let s = server(Config { data: Some(data.clone()), ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let now = || std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    let later = |id: &str, to: &str, at| Ask::Later { id: id.into(), to: to.into(), body: Body::text(id), at };
    anna.ask(later("ieri", &bruno.tag, now() - 1000)).await;
    anna.notice().await;
    let list = |n: usize| {
        move |t| match t {
            Tell::Later { list } if list.len() == n => Some(list),
            _ => None,
        }
    };
    anna.ask(later("tolto", &bruno.tag, now() + 5000)).await;
    anna.hear(list(1)).await;
    anna.ask(Ask::NotLater { id: "tolto".into() }).await;
    anna.hear(list(0)).await;
    anna.ask(later("dopo", &bruno.tag, now() + 3000)).await;
    anna.ask(later("nota", &anna.tag.clone(), now() + 3000)).await;
    assert_eq!(anna.hear(list(2)).await[0].to, bruno.tag);
    // Un riavvio non li perde, e parte anche se chi l'ha scritto non c'è.
    sleep(Duration::from_millis(1500)).await;
    let (fake, cfg) = (s.fake.clone(), s.cfg.clone());
    drop(anna);
    drop(s.stop);
    let _ = timeout(Duration::from_secs(5), async { while bruno.ws.next().await.is_some_and(|m| m.is_ok()) {} }).await;
    let s = run(fake, cfg).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let said = bruno.letter().await;
    assert_eq!((said.id.as_str(), &said.body), ("dopo", &Body::text("dopo")));
    let mut anna = One::enter(&s, "anna", true).await;
    let mut got = [anna.letter().await.id, anna.letter().await.id];
    got.sort();
    assert_eq!(got, ["dopo", "nota"]);
    let _ = std::fs::remove_dir_all(data);
    drop(s.stop);
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for f in std::fs::read_dir(from).unwrap().map(|f| f.unwrap()) {
        let to = to.join(f.file_name());
        if f.path().is_dir() {
            copy(&f.path(), &to);
        } else {
            std::fs::copy(f.path(), to).unwrap();
        }
    }
}

/// Come dice la guida: si ferma il server, si copia la cartella, e su un server nuovo si rimette al suo posto.
#[tokio::test]
async fn una_copia_della_cartella_basta_per_ripartire() {
    let (dir, saved) = (folder("originale"), folder("copia"));
    let s = server(Config { data: Some(dir.clone()), history: Rule::On, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let bruno = One::enter(&s, "bruno", true).await;
    let (a, b) = (anna.tag.clone(), bruno.tag.clone());
    let group = Group { name: "Progetto".into(), members: vec![b.clone()], ..Group::default() };
    anna.ask(Ask::Group { group }).await;
    let group = anna.office(|o| !o.groups.is_empty()).await.groups[0].id.clone();
    anna.say("1", &group, Body::text("nel gruppo")).await.unwrap();
    anna.say("2", &b, Body::text("a te")).await.unwrap();
    let at =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 + 90_000_000;
    anna.ask(Ask::Later { id: "3".into(), to: b.clone(), body: Body::text("domani"), at }).await;
    let one = Meeting { title: "Punto".into(), start: at / 1000, minutes: 30, ..Meeting::default() };
    anna.ask(Ask::Plan { meeting: one }).await;
    anna.hear(|t| if let Tell::Planned { ok, .. } = t { ok.then_some(()) } else { None }).await;
    drop((anna, bruno, s.stop));
    sleep(Duration::from_millis(500)).await;
    copy(&dir, &saved);
    std::fs::remove_dir_all(&dir).unwrap();

    let s = run(s.fake.clone(), Config { data: Some(saved.clone()), ..s.cfg }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut back = std::collections::HashSet::new();
    let want = ["gruppo", "programmato", "riunione"];
    while back.len() < want.len() {
        let one = anna.hear(|t| match t {
            Tell::Office { office } if office.groups.iter().any(|g| g.members.len() == 2) => Some(want[0]),
            Tell::Later { list } if list.len() == 1 => Some(want[1]),
            Tell::Meetings { meetings } if meetings.iter().any(|m| m.title == "Punto") => Some(want[2]),
            _ => None,
        });
        back.insert(one.await);
    }
    assert_eq!((anna.past(&group).await, anna.past(&b).await), (vec!["1".into()], vec!["2".into()]));
    let mut bruno = One::enter(&s, "bruno", true).await;
    assert_eq!(bruno.past(&a).await, ["2"]);
    std::fs::remove_dir_all(saved).unwrap();
}

/// Chi entra col codice di una room, senza account.
async fn knock(s: &Server, name: &str, code: &str) -> One {
    let mut ws = dial(&format!("ws://{}/team", s.addr), 1 << 20).await.unwrap();
    let ask = Ask::Guest {
        version: TEAM_VERSION,
        level: LEVEL,
        name: name.into(),
        meeting: String::new(),
        pin: code.into(),
        device: name.into(),
    };
    ws.send(Message::text(json(&ask))).await.unwrap();
    One { ws, now: None, tag: String::new(), pass: String::new() }
}

impl One {
    /// Come va alla porta: "dentro", "aspetta", o perché no.
    async fn answer(&mut self) -> String {
        self.hear(|t| match t {
            Tell::Called { .. } => Some("dentro".into()),
            Tell::Waiting { .. } => Some("aspetta".into()),
            Tell::Error { message, .. } => Some(message),
            _ => None,
        })
        .await
    }

    async fn knocks(&mut self, n: usize) -> Vec<Knock> {
        self.hear(|t| match t {
            Tell::Knocks { list } if list.len() == n => Some(list),
            _ => None,
        })
        .await
    }

    async fn create(&mut self, door: Option<Door>, members: Vec<String>) -> Group {
        let group = Group { name: "Lancio".into(), door, members, ..Group::default() };
        self.ask(Ask::Group { group }).await;
        let o = self.office(|o| o.groups.iter().any(|g| g.name == "Lancio")).await;
        self.hear(|t| matches!(t, Tell::Room { .. }).then_some(())).await;
        o.groups.into_iter().find(|g| g.name == "Lancio").unwrap()
    }
}

fn soon() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[tokio::test]
async fn una_room_temporanea_e_i_suoi_ospiti() {
    let s = server(Config { guests: true, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut room = anna.create(Some(Door::default()), Vec::new()).await;
    let code = room.door.clone().unwrap().code;
    assert_eq!(room_code(&code).as_ref(), Some(&code));

    // Con un account basta il codice, e si resta tra i membri.
    bruno.ask(Ask::Room { code: "aaa-aaaa-aaa".into() }).await;
    assert!(bruno.notice().await.contains("non vale"));
    bruno.ask(Ask::Room { code: code.to_uppercase() }).await;
    let o = bruno.office(|o| !o.groups.is_empty()).await;
    assert!(o.groups[0].members.contains(&bruno.tag) && o.groups[0].hosts(&bruno.tag));

    // Senza orario e senza nessuno dentro si aspetta; chi aspetta non riceve nulla.
    let mut gina = knock(&s, "Gina", &code).await;
    assert_eq!(gina.answer().await, "aspetta");
    gina.ask(Ask::Join { share: 1 }).await;
    let k = bruno.knocks(1).await.remove(0);
    assert_eq!((k.name.as_str(), &k.group), ("Gina", &room.id));
    anna.knocks(1).await;
    assert!(timeout(Duration::from_millis(300), gina.hear(Some)).await.is_err(), "ha ricevuto qualcosa");
    bruno.ask(Ask::Admit { knock: k.id, yes: true }).await;
    assert_eq!(gina.answer().await, "dentro");
    anna.knocks(0).await;

    // Con qualcuno dentro si entra da soli.
    let call = call(&mut anna, Some(room.id.clone())).await;
    let mut ugo = knock(&s, "Ugo", &code).await;
    assert_eq!(ugo.answer().await, "dentro");
    let people = anna
        .hear(|t| match t {
            Tell::Calls { calls } => calls.into_iter().find(|c| c.id == call && c.people.len() == 3),
            _ => None,
        })
        .await;
    assert!(!people.ring, "una room non squilla");
    let ugo_id = people.people.iter().find(|p| p.name.starts_with("Ugo")).unwrap().person;

    // Chi viene mandato via non rientra, chi cade sì.
    bruno.ask(Ask::Oust { person: ugo_id }).await;
    while let Some(Ok(_)) = timeout(Duration::from_secs(5), ugo.ws.next()).await.expect("è ancora dentro") {}
    assert!(knock(&s, "Ugo", &code).await.answer().await.contains("fatto uscire"));
    // Nemmeno da un altro dispositivo: da adesso si bussa.
    assert_eq!(knock(&s, "Ugo due", &code).await.answer().await, "aspetta");
    anna.knocks(1).await;
    anna.knocks(0).await;

    // Solo chi la gestisce si occupa degli ospiti, e accetta uno per uno.
    room.members = vec![anna.tag.clone(), bruno.tag.clone()];
    room.door = Some(Door { own: true, ask: true, code: code.clone(), ..Door::default() });
    anna.ask(Ask::Group { group: room.clone() }).await;
    bruno.office(|o| o.groups[0].door.as_ref().unwrap().code.is_empty()).await;
    let mut ivo = knock(&s, "Ivo", &code).await;
    assert_eq!(ivo.answer().await, "aspetta");
    let k = anna.knocks(1).await.remove(0);
    bruno.ask(Ask::Admit { knock: k.id, yes: true }).await;
    anna.ask(Ask::Admit { knock: k.id, yes: false }).await;
    assert!(ivo.answer().await.contains("non ti hanno fatto entrare"));
    drop(gina);
    let mut gina = knock(&s, "Gina", &code).await;
    assert_eq!(gina.answer().await, "dentro", "era già stata accettata");

    // Un codice nuovo manda via tutti gli ospiti e spegne quello di prima.
    room.door.as_mut().unwrap().code.clear();
    anna.ask(Ask::Group { group: room.clone() }).await;
    while let Some(Ok(_)) = timeout(Duration::from_secs(5), gina.ws.next()).await.expect("è ancora dentro") {}
    assert!(knock(&s, "Gina", &code).await.answer().await.contains("non vale"));

    // Archiviata: non ci si scrive e non ci si entra, ma chi la gestisce la riapre.
    room.door.as_mut().unwrap().closed = true;
    anna.ask(Ask::Group { group: room.clone() }).await;
    let o = anna.office(|o| o.groups[0].door.as_ref().unwrap().closed).await;
    let code = o.groups[0].door.clone().unwrap().code;
    assert!(knock(&s, "Gina", &code).await.answer().await.contains("archiviata"));
    assert!(bruno.say("m1", &room.id, Body::text("ciao")).await.unwrap_err().contains("archiviata"));
    room.door = Some(Door { code, ..Door::default() });
    anna.ask(Ask::Group { group: room.clone() }).await;
    anna.office(|o| !o.groups[0].door.as_ref().unwrap().closed).await;
    bruno.say("m2", &room.id, Body::text("ciao")).await.unwrap();
}

#[tokio::test]
async fn chi_viene_tolto_esce_anche_dalla_chiamata() {
    let s = server(Config { guests: true, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut room = anna.create(Some(Door::default()), vec![bruno.tag.clone()]).await;
    let code = room.door.clone().unwrap().code;
    bruno.office(|o| !o.groups.is_empty()).await;
    // Ha cominciato lui, ma non conta.
    let c = call(&mut bruno, Some(room.id.clone())).await;
    anna.ask(Ask::Join { share: c }).await;
    calls(&mut anna, |c| c.people.len() == 2).await;
    room.members = vec![anna.tag.clone()];
    anna.ask(Ask::Group { group: room.clone() }).await;
    assert!(anna.notice().await.contains("nuovo"));
    bruno.calls(|c| c.is_empty()).await;
    bruno.ask(Ask::Join { share: c }).await;
    // Il codice che conosceva non vale più, con o senza account.
    bruno.ask(Ask::Room { code: code.clone() }).await;
    assert!(bruno.notice().await.contains("non vale"));
    assert!(knock(&s, "Bruno", &code).await.answer().await.contains("non vale"));
    anna.ask(Ask::Mic { share: c, on: true }).await;
    let c = calls(&mut anna, |c| c.people.iter().any(|p| p.mic)).await;
    assert_eq!(c.people.len(), 1, "{c:?}");
}

#[tokio::test]
async fn durante_l_evento_gli_ospiti_entrano_da_soli() {
    let s = server(Config { guests: true, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let event = Door { start: soon() - 60, minutes: 30, ..Door::default() };
    let room = anna.create(Some(event.clone()), Vec::new()).await;
    let code = room.door.unwrap().code;
    let mut gina = knock(&s, "Gina", &code).await;
    assert_eq!(gina.answer().await, "dentro");
    // Resta anche se chi ha un account esce.
    let c = call(&mut anna, Some(room.id.clone())).await;
    anna.ask(Ask::Leave { share: c }).await;
    assert_eq!(knock(&s, "Ugo", &code).await.answer().await, "dentro");
    // Una settimana dopo no.
    let late = Door { start: soon() + 7 * 86_400, code: code.clone(), ..event };
    let group = Group { id: room.id, name: "Lancio".into(), door: Some(late), ..Group::default() };
    anna.ask(Ask::Group { group }).await;
    anna.office(|o| o.groups[0].door.as_ref().unwrap().start > soon()).await;
    assert_eq!(knock(&s, "Ivo", &code).await.answer().await, "aspetta");
}

#[tokio::test]
async fn chi_trasmette_in_una_room_lo_vede_solo_chi_c_e() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut carla = One::enter(&s, "carla", true).await;
    // Senza ospiti sul server niente room temporanee.
    anna.ask(Ask::Group { group: Group { name: "X".into(), door: Some(Door::default()), ..Group::default() } }).await;
    assert!(anna.notice().await.contains("non accetta ospiti"));
    let room = anna.create(None, vec![bruno.tag.clone()]).await;
    let ask = |g: &str| Ask::Share { title: "Codice".into(), only: vec![], group: Some(g.into()) };
    carla.ask(ask(&room.id)).await;
    let no = carla.hear(|t| if let Tell::Refused { message } = t { Some(message) } else { None }).await;
    assert!(no.contains("non c'è"));
    anna.ask(ask(&room.id)).await;
    let (name, pin, key) =
        anna.hear(|t| if let Tell::Granted { room, pin, key, .. } = t { Some((room, pin, key)) } else { None }).await;
    let addr = format!("http://{}", s.addr);
    let _video = relay::client::connect(&addr, video::proto::Role::Publisher, &name, &pin, &key).await.unwrap();
    let live = |t| match t {
        Tell::Shares { shares } if !shares.is_empty() => Some(shares),
        _ => None,
    };
    assert_eq!(bruno.hear(live).await[0].group.as_ref(), Some(&room.id));
    let quiet = async {
        carla.ask(Ask::Status { status: Status::Busy, note: String::new() }).await;
        carla.hear(live).await
    };
    assert!(timeout(Duration::from_millis(500), quiet).await.is_err(), "vede una room non sua");
    // Chi esce dalla room smette di vederlo.
    bruno.ask(Ask::Quit { group: room.id.clone() }).await;
    bruno.hear(|t| matches!(t, Tell::Shares { shares } if shares.is_empty()).then_some(())).await;
}

mod push {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
    use ring::{aead, agreement::*, hkdf, rand::SystemRandom};

    pub struct Browser {
        key: EphemeralPrivateKey,
        public: Vec<u8>,
    }

    struct Len(usize);
    impl hkdf::KeyType for Len {
        fn len(&self) -> usize {
            self.0
        }
    }

    fn expand(salt: &[u8], from: &[u8], info: &[&[u8]], n: usize) -> Vec<u8> {
        let mut out = vec![0; n];
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(from);
        prk.expand(info, Len(n)).unwrap().fill(&mut out).unwrap();
        out
    }

    impl Browser {
        /// Una chiave vale per un avviso solo.
        pub fn new(url: String) -> (Browser, video::team::Push) {
            let key = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).unwrap();
            let public = key.compute_public_key().unwrap().as_ref().to_vec();
            let site = "https://rustrovo.example.com".into();
            let p = video::team::Push {
                url,
                key: B64.encode(&public),
                auth: B64.encode([7; 16]),
                site,
                show: Default::default(),
            };
            (Browser { key, public }, p)
        }

        pub fn open(self, body: &[u8]) -> serde_json::Value {
            let (salt, theirs, data) = (&body[..16], &body[21..86], &body[86..]);
            let key = agree_ephemeral(self.key, &UnparsedPublicKey::new(&ECDH_P256, theirs), |shared| {
                expand(&[7; 16], shared, &[b"WebPush: info\0", &self.public, theirs], 32)
            });
            let ikm = key.unwrap();
            let k = expand(salt, &ikm, &[b"Content-Encoding: aes128gcm\0"], 16);
            let n = expand(salt, &ikm, &[b"Content-Encoding: nonce\0"], 12);
            let k = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &k).unwrap());
            let mut data = data.to_vec();
            let n = aead::Nonce::try_assume_unique_for_key(&n).unwrap();
            let text = k.open_in_place(n, aead::Aad::empty(), &mut data).unwrap();
            assert_eq!(text.last(), Some(&2));
            serde_json::from_slice(&text[..text.len() - 1]).unwrap()
        }
    }
}

#[tokio::test]
async fn avvisi_a_pagina_chiusa() {
    use axum::{body::Bytes, extract::Path, http::HeaderMap, http::StatusCode, routing::post, Router};
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service = format!("http://{}/", l.local_addr().unwrap());
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel::<(String, HeaderMap, Bytes)>();
    let take = move |Path(p): Path<String>, h: HeaderMap, b: Bytes| async move {
        let gone = p == "chiuso";
        tx.send((p, h, b)).unwrap();
        if gone {
            StatusCode::GONE
        } else {
            StatusCode::CREATED
        }
    };
    tokio::spawn(async move { axum::serve(l, Router::new().route("/{id}", post(take))).await });

    let s = server(Config { push: Some(service.clone()), data: Some(folder("push")), ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", false).await;
    let subscribe = |id: &str| push::Browser::new(format!("{service}{id}"));

    // Un indirizzo qualunque non si può far chiamare.
    let (_, evil) = push::Browser::new("https://example.com/x".into());
    bruno.ask(Ask::Push { push: Some(evil) }).await;
    assert!(bruno.notice().await.contains("non conosce"));

    let (browser, p) = subscribe("uno");
    bruno.ask(Ask::Push { push: Some(p) }).await;
    // Con la pagina davanti non serve.
    bruno.ask(Ask::Front { on: true }).await;
    bruno.ask(Ask::Read { with: "x".into(), at: 1 }).await;
    bruno.office(|_| true).await;
    anna.say("a", &bruno.tag, Body::text("sei qui?")).await.unwrap();
    bruno.letter().await;
    sleep(Duration::from_millis(1500)).await;
    assert!(calls.try_recv().is_err(), "non doveva suonare");

    drop(bruno.ws);
    sleep(Duration::from_millis(200)).await;
    anna.say("b", &bruno.tag, Body::text("riunione alle 9")).await.unwrap();
    let (id, head, body) = timeout(Duration::from_secs(5), calls.recv()).await.unwrap().unwrap();
    let auth = head["authorization"].to_str().unwrap();
    assert!(id == "uno" && auth.starts_with("vapid t=") && head["content-encoding"] == "aes128gcm");
    let page = browser.open(&body);
    assert_eq!((page["title"].as_str(), page["text"].as_str()), (Some("Anna Prova"), Some("riunione alle 9")));
    assert_eq!(page["with"], anna.tag);

    // Chi silenzia una chat, o vuole vedere solo chi scrive.
    let mut bruno = One::enter(&s, "bruno", false).await;
    let (browser, mut p) = subscribe("due");
    p.show = video::look::Show::Who;
    bruno.ask(Ask::Push { push: Some(p) }).await;
    bruno.ask(Ask::Prefer { wishes: Wishes { mute: vec![EVERYONE.into()], ..Wishes::default() } }).await;
    bruno.office(|o| !o.mine.mute.is_empty()).await;
    drop(bruno.ws);
    sleep(Duration::from_millis(200)).await;
    anna.say("c", EVERYONE, Body::text("a tutti")).await.unwrap();
    anna.say("d", &bruno.tag, Body::text("segreto")).await.unwrap();
    let (id, _, body) = timeout(Duration::from_secs(5), calls.recv()).await.unwrap().unwrap();
    let page = browser.open(&body);
    assert_eq!((id.as_str(), page["text"].as_str()), ("due", Some("Nuovo messaggio")));

    // Un'iscrizione che non vale più si dimentica.
    let mut bruno = One::enter(&s, "bruno", false).await;
    let (_, p) = subscribe("chiuso");
    bruno.ask(Ask::Push { push: Some(p) }).await;
    // Chiudendo subito l'iscrizione potrebbe non arrivare: si aspetta una risposta.
    bruno.ask(Ask::Prefer { wishes: Wishes::default() }).await;
    bruno.office(|o| o.mine.mute.is_empty()).await;
    drop(bruno.ws);
    sleep(Duration::from_millis(200)).await;
    anna.ask(Ask::Call { title: String::new(), only: vec![bruno.tag.clone()], meeting: None }).await;
    let (id, head, _) = timeout(Duration::from_secs(5), calls.recv()).await.unwrap().unwrap();
    assert!(id == "chiuso" && head["ttl"] == "45", "una chiamata suona");
    sleep(Duration::from_millis(300)).await;
    anna.say("e", &bruno.tag, Body::text("ci sei?")).await.unwrap();
    sleep(Duration::from_millis(1500)).await;
    assert!(calls.try_recv().is_err());
}

async fn meet(o: &mut One) -> (u32, String, bool, u32) {
    o.hear(|t| match t {
        Tell::Meet { share, token, lead, with, stun, .. } if !stun.is_empty() => Some((share, token, lead, with)),
        _ => None,
    })
    .await
}

async fn calls(o: &mut One, f: impl Fn(&Call) -> bool) -> Call {
    o.hear(|t| if let Tell::Calls { calls } = t { calls.into_iter().find(|c| f(c)) } else { None }).await
}

async fn apart(o: &mut One) {
    o.hear(|t| matches!(t, Tell::Apart { .. }).then_some(())).await
}

#[tokio::test]
async fn in_due_ci_si_collega_solo_se_chi_gestisce_vuole() {
    let s = server(Config { direct: true, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut carla = One::enter(&s, "carla", true).await;
    let group = Group { name: "Lancio".into(), ..Group::default() };
    anna.ask(Ask::Group { group }).await;
    let group = anna.office(|o| !o.groups.is_empty()).await.groups.remove(0);
    let id = call(&mut anna, Some(group.id.clone())).await;
    bruno.ask(Ask::Join { share: id }).await;
    let c = calls(&mut bruno, |c| c.people.len() == 2).await;
    assert!(!c.direct && !c.rule, "parte spenta, e non la decide chi è solo dentro");

    // Chi non gestisce la room non può.
    bruno.ask(Ask::Direct { share: id, on: true }).await;
    assert!(bruno.notice().await.contains("chi gestisce"));
    anna.ask(Ask::Direct { share: id, on: true }).await;
    let (a, b) = (meet(&mut anna).await, meet(&mut bruno).await);
    assert!(a.0 == id && a.1 == b.1 && a.2 != b.2 && a.3 != b.3, "{a:?} {b:?}");
    assert!(calls(&mut bruno, |c| c.direct).await.id == id, "si vede che si può essere diretti");

    // Quello che si dicono arriva solo all'altro, e solo col gettone giusto.
    anna.ask(Ask::Peer { share: id, token: "x".into(), news: "no".into() }).await;
    carla.ask(Ask::Peer { share: id, token: a.1.clone(), news: "no".into() }).await;
    anna.ask(Ask::Peer { share: id, token: a.1.clone(), news: "sono qui".into() }).await;
    let news = |t| if let Tell::Peer { news, .. } = t { Some(news) } else { None };
    assert_eq!(bruno.hear(news).await, "sono qui");

    // Entra un terzo: si torna dal server. Esce: ci si riprova con un gettone nuovo.
    carla.ask(Ask::Join { share: id }).await;
    apart(&mut anna).await;
    apart(&mut bruno).await;
    carla.ask(Ask::Leave { share: id }).await;
    let again = meet(&mut anna).await;
    assert_ne!(again.1, a.1);

    // Un'app di prima che cambia il nome non spegne la scelta; chi gestisce sì.
    let old = Group { name: "Lancio due".into(), direct: None, ..group };
    anna.ask(Ask::Group { group: old }).await;
    let g = anna.office(|o| o.groups[0].name == "Lancio due").await.groups.remove(0);
    assert_eq!(g.direct, Some(true));
    anna.ask(Ask::Direct { share: id, on: false }).await;
    apart(&mut bruno).await;

    // In una chiamata senza room decide chi chiama.
    let id = call(&mut bruno, None).await;
    anna.ask(Ask::Join { share: id }).await;
    assert!(calls(&mut bruno, |c| c.id == id && c.people.len() == 2).await.rule);
    bruno.ask(Ask::Direct { share: id, on: true }).await;
    assert_eq!(meet(&mut bruno).await.0, id);
}

#[tokio::test]
async fn cartelle_salvati_e_attivita() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let (a, b) = (anna.tag.clone(), bruno.tag.clone());

    let mut mine = Wishes::default();
    mine.file("Clienti", &b);
    mine.mark(&b, "m1");
    anna.ask(Ask::Prefer { wishes: mine.clone() }).await;
    anna.office(|o| o.mine == mine).await;
    // Un'app di prima non sa che ci sono, e non le cancella.
    let mut old = One::with(&s, "anna", false, 5).await;
    let ask = Ask::Prefer { wishes: Wishes { mute: vec![b.clone()], ..Wishes::default() } };
    old.ask(ask).await;
    let now = anna.office(|o| o.mine.mute.contains(&b)).await.mine;
    assert_eq!((now.folders, now.saved), (mine.folders.clone(), mine.saved.clone()));
    // Troppe, o senza nome: niente.
    let many = Wishes { folders: vec![Folder::default()], ..Wishes::default() };
    anna.ask(Ask::Prefer { wishes: many }).await;
    anna.ask(Ask::Prefer { wishes: mine.clone() }).await;
    assert_eq!(anna.office(|o| o.mine.mute.is_empty()).await.mine, mine);

    let task = |due: &str| Body::Task { text: "Preventivo".into(), who: Some(a.clone()), due: Some(due.into()) };
    bruno.say("t1", &a, task("2027-01-31")).await.unwrap();
    assert!(bruno.say("t2", &a, task("domani")).await.is_err());
    let got = anna.hear(|t| if let Tell::Said { said, .. } = t { Some(said.body) } else { None }).await;
    assert_eq!(got, task("2027-01-31"));
    anna.say("v1", &b, Body::Vote { to: "t1".into(), picks: vec![0] }).await.unwrap();
}

#[tokio::test]
async fn faccine_e_sottotitoli_solo_a_chi_e_dentro() {
    let s = server(Config { direct: true, ..Config::default() }).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let mut carla = One::enter(&s, "carla", true).await;
    anna.ask(Ask::Call { title: "Prova".into(), only: vec![], meeting: None }).await;
    let share = anna.hear(|t| if let Tell::Called { share } = t { Some(share) } else { None }).await;
    let cheer = |emoji: &str| Ask::Cheer { share, emoji: emoji.into() };
    // Carla non è in chiamata: la sua non arriva.
    carla.ask(cheer("😂")).await;
    bruno.ask(Ask::Join { share }).await;
    bruno.ask(cheer("no")).await;
    bruno.ask(cheer("👏")).await;
    for one in [&mut anna, &mut bruno] {
        let got = one.hear(|t| if let Tell::Cheered { emoji, .. } = t { Some(emoji) } else { None }).await;
        assert_eq!(got, "👏");
    }

    let say = |text: &str| Ask::Caption { share, who: 0, text: text.into() };
    bruno.ask(say("prima di dirlo")).await;
    bruno.ask(Ask::Captions { share, on: true }).await;
    let writes = |c: &Call| c.people.iter().find(|p| p.captions).map(|p| p.seat());
    let who = anna.hear(|t| if let Tell::Calls { calls } = t { writes(calls.first()?) } else { None }).await;
    bruno.ask(say("Buongiorno a tutti")).await;
    let heard = |t| if let Tell::Caption { who, text, .. } = t { Some((who, text)) } else { None };
    assert_eq!(anna.hear(heard).await, (who, "Buongiorno a tutti".into()));

    // In due senza server le parole non passano di qui.
    anna.ask(Ask::Direct { share, on: true }).await;
    bruno.hear(|t| matches!(t, Tell::Meet { .. }).then_some(())).await;
    bruno.ask(say("solo tra noi")).await;
    bruno.ask(cheer("🎉")).await;
    anna.hear(|t| match t {
        Tell::Caption { text, .. } => panic!("{text}"),
        Tell::Cheered { emoji, .. } => (emoji == "🎉").then_some(()),
        _ => None,
    })
    .await;
}

#[tokio::test]
async fn quando_sono_occupati() {
    let s = server(Config::default()).await;
    let mut anna = One::enter(&s, "anna", true).await;
    let mut bruno = One::enter(&s, "bruno", true).await;
    let day = 86400;
    let start =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / day * day + 2 * day;
    let plan = |start: u64, invited: Vec<String>, every: Every| {
        let title = "Riservata".into();
        Ask::Plan { meeting: Meeting { title, start, minutes: 60, invited, every, ..Meeting::default() } }
    };
    bruno.ask(plan(start + 9 * 3600, vec![], Every::Day)).await;
    bruno.ask(plan(start + 10 * 3600, vec![bruno.tag.clone()], Every::Never)).await;
    let ids = |t| if let Tell::Meetings { meetings } = t { (meetings.len() == 2).then_some(meetings) } else { None };
    let all = bruno.hear(ids).await;
    let ask = |people: &[&str], to: u64, except: &str| Ask::Busy {
        people: people.iter().map(|p| p.to_string()).collect(),
        from: start,
        to,
        except: except.into(),
    };
    let busy = |t| if let Tell::Busy { busy } = t { Some(busy) } else { None };
    let at = |d: u64, from: u64, to: u64| (start + d * day + from * 3600, start + d * day + to * 3600);
    let (a, b) = (anna.tag.clone(), bruno.tag.clone());
    anna.ask(ask(&[&b], start + 2 * day, "")).await;
    assert_eq!(anna.hear(busy).await, [at(0, 9, 11), at(1, 9, 10)]);
    anna.ask(ask(&[&a], start + day, "")).await;
    assert_eq!(anna.hear(busy).await, [at(0, 9, 10)], "quella di Bruno non è di Anna");
    anna.ask(ask(&[&b], start + day, &all[1].id)).await;
    assert_eq!(anna.hear(busy).await, [at(0, 9, 10)]);
}

async fn company(name: &str, f: impl FnOnce(&mut Config)) -> Server {
    let fake = Fake::start(0).await;
    let oidc = Oidc {
        issuer: fake.issuer.clone(),
        client_id: "app".into(),
        web_client_id: "web".into(),
        ..Default::default()
    };
    for who in ["anna", "dario"] {
        fake.store.lock().unwrap().person(who).unwrap().roles = vec!["schermo".into(), "admin".into()];
    }
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let (stop, end) = oneshot::channel();
    let mut cfg = Config {
        oidc: Some(oidc),
        data: Some(folder(name)),
        federation: Some(format!("http://{addr}")),
        federation_private: true,
        ..Config::default()
    };
    f(&mut cfg);
    tokio::spawn(relay::serve(l, cfg.clone(), async { drop(end.await) }));
    Server { addr, fake, cfg, stop }
}

impl One {
    /// Com'è adesso, o appena diventa così.
    async fn state(&mut self, f: impl Fn(&Office) -> bool) -> Office {
        match self.now.take().filter(|o| f(o)) {
            Some(o) => {
                self.now = Some(o.clone());
                o
            }
            None => self.office(f).await,
        }
    }

    async fn deal(&mut self, deal: Deal) -> String {
        self.ask(Ask::Deal { deal }).await;
        self.hear(|t| if let Tell::Desk { message, .. } = t { Some(message) } else { None }).await
    }

    async fn find(&mut self, address: &str) -> Result<String, String> {
        self.ask(Ask::Find { address: address.into() }).await;
        self.hear(|t| match t {
            Tell::Found { tag } => Some(Ok(tag)),
            Tell::Notice { message } => Some(Err(message)),
            _ => None,
        })
        .await
    }

    async fn outside(&mut self, f: impl Fn(&Outside) -> bool) -> Outside {
        self.state(|o| o.outside.iter().any(&f)).await.outside.into_iter().find(f).unwrap()
    }

    async fn unsent(&mut self) -> String {
        self.hear(|t| if let Tell::Unsent { message, .. } = t { Some(message) } else { None }).await
    }
}

fn add(s: &Server, name: &str) -> Deal {
    Deal::Add { host: format!("http://{}", s.addr), name: name.into() }
}

async fn linked(o: &mut One, on: bool) -> Office {
    o.state(|o| o.links.as_ref().is_some_and(|l| l.all.iter().any(|l| l.on == on))).await
}

#[tokio::test]
async fn due_aziende_si_parlano_solo_se_lo_vogliono_tutte_e_due() {
    let a = company("fed-a", |c| c.history = Rule::Choice).await;
    let b = company("fed-b", |c| c.max_file = 1 << 20).await;
    let mut anna = One::enter(&a, "anna", true).await;
    let mut dario = One::enter(&b, "dario", true).await;
    let mut fabio = One::enter(&b, "fabio", true).await;
    assert!(fabio.deal(add(&a, "Alfa")).await.contains("solo chi amministra"));

    // Una sola parte non basta, e l'altra non viene nemmeno a saperlo.
    assert!(anna.deal(add(&b, "Beta")).await.contains("anche loro"));
    let l = anna.state(|o| o.links.as_ref().is_some_and(|l| l.all.iter().any(|l| l.why.contains("aspettiamo")))).await;
    assert_eq!(l.links.unwrap().all[0].name, "Beta");
    let theirs = format!("fabio.prova@{}", b.addr);
    assert!(anna.find(&theirs).await.unwrap_err().contains("non è collegata"));
    assert!(dario.deal(add(&a, "Alfa")).await.contains("anche loro"));
    linked(&mut dario, true).await;
    linked(&mut anna, true).await;
    let o = fabio.state(|o| !o.address.is_empty()).await;
    assert_eq!((o.address.as_str(), o.links), (theirs.as_str(), None));

    // Si cerca solo con l'indirizzo completo.
    for no in ["fabio", "fabio.prova", &format!("fabio@{}", b.addr), &format!("nessuno@{}", b.addr)] {
        anna.find(no).await.unwrap_err();
    }
    let bt = anna.find(&theirs).await.unwrap();
    assert_eq!(bt, fabio.tag);
    let x = anna.outside(|_| true).await;
    assert_eq!((x.name.as_str(), x.bond, x.online), ("Fabio Prova (Beta)", Bond::Asked, false));

    // Tre messaggi, poi si aspetta. Chi riceve decide.
    for n in 0..3 {
        anna.say(&format!("m{n}"), &bt, Body::text("buongiorno")).await.unwrap();
    }
    assert!(anna.say("m3", &bt, Body::text("ci sei?")).await.unwrap_err().contains("accettato"));
    let more = Body::Edit { to: "m0".into(), text: "e questo?".into() };
    assert!(
        anna.say("e", &bt, more).await.unwrap_err().contains("accettato"),
        "correggere non è un modo per insistere"
    );
    let first = fabio.letter().await;
    assert_eq!((first.id.as_str(), &first.from.tag, first.with(&fabio.tag)), ("m0", &anna.tag, anna.tag.as_str()));
    assert!(first.from.name.ends_with("(Alfa)"), "{}", first.from.name);
    let x = fabio.outside(|o| o.bond == Bond::Asking).await;
    assert!(!x.online && x.address.ends_with(&a.addr));
    let seen = Body::Seen { ids: vec!["m0".into()], read: true };
    // La ricevuta non parte, e ad Anna non arriva niente fino alla risposta.
    fabio.say("s", &anna.tag, seen.clone()).await.unwrap();
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    let x = anna.outside(|o| o.bond == Bond::Open && o.online).await;
    assert_eq!(x.card.note, "");
    fabio.outside(|o| o.bond == Bond::Open && o.online).await;

    // Ora ci si scrive, si vede chi scrive e come sta, e le ricevute arrivano.
    fabio.say("r", &anna.tag, Body::text("eccomi")).await.unwrap();
    assert_eq!(anna.letter().await.id, "r");
    fabio.say("s2", &anna.tag, seen.clone()).await.unwrap();
    assert_eq!(anna.letter().await.body, seen);
    fabio.ask(Ask::Typing { to: anna.tag.clone() }).await;
    anna.hear(|t| matches!(t, Tell::Typing { with, .. } if with == bt).then_some(())).await;
    fabio.ask(Ask::Status { status: Status::Busy, note: "dal medico".into() }).await;
    let x = anna.outside(|o| o.card.status == Status::Busy).await;
    assert_eq!(x.card.note, "", "la nota resta in casa");

    // Un allegato. Quello troppo grande per loro si ferma subito.
    let web = reqwest::Client::builder().no_proxy().build().unwrap();
    let pass = anna.pass.clone();
    let put = async |data: Vec<u8>| {
        let r = web.post(format!("http://{}/team/file", a.addr)).bearer_auth(&pass).body(data);
        r.send().await.unwrap().text().await.unwrap()
    };
    let body = |file: &str| Body::File { name: "a".into(), size: 4, file: file.into(), key: None, voice: None };
    let (small, large) = (put(b"foto".to_vec()).await, put(vec![0; 2 << 20]).await);
    assert!(anna.say("f0", &bt, body(&large)).await.unwrap_err().contains("fino a 1 MB"));
    anna.say("f", &bt, body(&small)).await.unwrap();
    while fabio.letter().await.id != "f" {}
    let r = web.get(format!("http://{}/team/file/{small}", b.addr)).bearer_auth(&fabio.pass).send().await.unwrap();
    assert_eq!(r.text().await.unwrap(), "foto");

    // Ogni server tiene la sua copia, se da lui è accesa.
    anna.ask(wishes(|w| w.keep = vec![bt.clone()])).await;
    anna.state(|o| o.kept == [bt.clone()]).await;
    anna.say("k", &bt, Body::text("da ricordare")).await.unwrap();
    assert_eq!(anna.past(&bt).await, ["k"]);
    assert_ne!(fabio.past(&anna.tag).await, ["k"]);

    // Basta che la cifratura la voglia uno dei due.
    fabio.ask(wishes(|w| w.seal = vec![anna.tag.clone()])).await;
    anna.state(|o| o.sealed == [bt.clone()]).await;
    assert!(anna.say("c", &bt, Body::text("in chiaro")).await.unwrap_err().contains("cifrata"));
    fabio.ask(wishes(|_| ())).await;
    anna.state(|o| o.sealed.is_empty()).await;

    // Chi amministra decide chi può.
    dario.deal(Deal::Allow { allow: Allow { only: Some(vec![dario.tag.clone()]), ..Allow::default() } }).await;
    fabio.state(|o| o.address.is_empty() && o.outside[0].bond == Bond::Cut).await;
    assert!(fabio.say("no", &anna.tag, Body::text("?")).await.unwrap_err().contains("amministra"));
    anna.outside(|o| !o.online).await;
    anna.say("no", &bt, Body::text("?")).await.unwrap();
    assert!(anna.unsent().await.contains("non c'è più"));
    dario.deal(Deal::Allow { allow: Allow { files: false, ..Allow::default() } }).await;
    anna.outside(|o| o.online).await;
    let small = put(b"foto".to_vec()).await;
    anna.say("f2", &bt, body(&small)).await.unwrap();
    assert!(anna.unsent().await.contains("non lo accetta"));

    // Bloccato: non arriva più nulla, e chi scrive non lo sa.
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: false }).await;
    fabio.outside(|o| o.bond == Bond::Blocked && !o.online).await;
    anna.outside(|o| o.bond == Bond::Open && !o.online).await;
    anna.say("b1", &bt, Body::text("ehi")).await.unwrap();
    sleep(Duration::from_secs(2)).await;
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    anna.outside(|o| o.online).await;
    anna.say("b2", &bt, Body::text("ci sei")).await.unwrap();
    let mut got = Vec::new();
    while got.last().is_none_or(|l| l != "b2") {
        got.push(fabio.letter().await.id);
    }
    assert!(!got.contains(&"b1".to_string()), "{got:?}");

    // Una delle due interrompe: subito, per tutte e due.
    dario.deal(Deal::Remove { host: a.addr.clone() }).await;
    linked(&mut anna, false).await;
    assert!(anna.say("z", &bt, Body::text("?")).await.unwrap_err().contains("non sono collegate"));
    assert!(fabio.say("z", &anna.tag, Body::text("?")).await.unwrap_err().contains("non sono più collegate"));
    for s in [a, b] {
        std::fs::remove_dir_all(s.cfg.data.unwrap()).unwrap();
    }
}

#[tokio::test]
async fn se_l_altra_azienda_e_spenta_i_messaggi_aspettano() {
    let a = company("fed-c", |_| ()).await;
    let b = company("fed-d", |c| c.encryption = Rule::On).await;
    let mut anna = One::enter(&a, "anna", true).await;
    let mut dario = One::enter(&b, "dario", true).await;
    anna.deal(add(&b, "Beta")).await;
    dario.deal(add(&a, "Alfa")).await;
    linked(&mut anna, true).await;
    linked(&mut dario, true).await;
    let address = dario.state(|o| !o.address.is_empty()).await.address;
    let dt = anna.find(&address).await.unwrap();
    let mut bruno = One::enter(&a, "bruno", true).await;
    bruno.find(&address).await.unwrap();
    // Di là la cifratura è obbligata: vale anche qui.
    anna.state(|o| o.sealed == [dt.clone()]).await;
    assert!(anna.say("1", &dt, Body::text("in chiaro")).await.unwrap_err().contains("cifrata"));
    let sealed = |id: &str| {
        let s = Sealed { to: vec![(dt.clone(), id.into())], letter: true, ..Sealed::default() };
        Body::Sealed(s)
    };
    drop(b.stop);
    sleep(Duration::from_millis(500)).await;
    anna.say("2", &dt, sealed("2")).await.unwrap();
    linked(&mut anna, false).await;
    // Bruno ha scritto, ma prima che parta chi amministra non glielo permette più.
    bruno.say("3", &dt, sealed("3")).await.unwrap();
    anna.deal(Deal::Allow { allow: Allow { only: Some(vec![anna.tag.clone()]), ..Allow::default() } }).await;
    // Torna, sulla stessa porta e con la stessa chiave.
    let l = TcpListener::bind(&b.addr).await.unwrap();
    let (_stop, end) = oneshot::channel::<()>();
    tokio::spawn(relay::serve(l, b.cfg.clone(), async { drop(end.await) }));
    let b2 = Server { addr: b.addr.clone(), fake: b.fake.clone(), cfg: b.cfg.clone(), stop: oneshot::channel().0 };
    let mut dario = One::enter(&b2, "dario", true).await;
    let l = dario.letter().await;
    assert_eq!((l.id.as_str(), l.body), ("2", sealed("2")));
    assert!(bruno.unsent().await.contains("non puoi più"));
    for s in [a.cfg, b.cfg] {
        std::fs::remove_dir_all(s.data.unwrap()).unwrap();
    }
}

/// Entra in una chiamata di un'altra azienda passando dal proprio server.
async fn cross(s: &Server, ticket: &str) -> Option<One> {
    let mut ws = dial(&format!("ws://{}/away/{ticket}/team", s.addr), 1 << 20).await.ok()?;
    let hello = Ask::Guest {
        version: TEAM_VERSION,
        level: LEVEL,
        name: "Un altro nome".into(),
        meeting: String::new(),
        pin: String::new(),
        device: "pc".into(),
    };
    ws.send(Message::text(json(&hello))).await.unwrap();
    let mut one = One { ws, now: None, tag: String::new(), pass: String::new() };
    one.tag = one.hear(|t| if let Tell::Welcome { me, .. } = t { Some(me.tag) } else { None }).await;
    Some(one)
}

async fn granted(o: &mut One) -> (u32, String, String, String) {
    o.ask(Ask::Share { title: "Schermo".into(), only: vec![], group: None }).await;
    o.hear(|t| match t {
        Tell::Granted { share, room, pin, key } => Some((share, room, pin, key)),
        _ => None,
    })
    .await
}

async fn closed(o: &mut One) {
    let end = async { while let Some(Ok(_)) = o.ws.next().await {} };
    timeout(Duration::from_secs(5), end).await.expect("la chiamata doveva finire");
}

#[tokio::test]
async fn due_aziende_si_chiamano_e_ognuno_passa_dal_suo_server() {
    let a = company("away-a", |_| ()).await;
    let b = company("away-b", |_| ()).await;
    let mut anna = One::enter(&a, "anna", true).await;
    let mut dario = One::enter(&b, "dario", true).await;
    let mut fabio = One::enter(&b, "fabio", true).await;
    anna.deal(add(&b, "Beta")).await;
    dario.deal(add(&a, "Alfa")).await;
    linked(&mut dario, true).await;
    linked(&mut anna, true).await;
    let ring = |to: &str| Ask::Call { title: "Chiamata".into(), only: vec![to.into()], meeting: None };
    let refused = |t| if let Tell::Refused { message } = t { Some(message) } else { None };

    // Prima di accettarsi non ci si chiama.
    let ft = anna.find(&format!("fabio.prova@{}", b.addr)).await.unwrap();
    anna.ask(ring(&ft)).await;
    assert!(anna.hear(refused).await.contains("accettato"));
    anna.say("m", &ft, Body::text("buongiorno")).await.unwrap();
    fabio.letter().await;
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    anna.outside(|o| o.bond == Bond::Open).await;

    anna.ask(ring(&ft)).await;
    let call = anna.called().await;
    anna.ask(Ask::Join { share: call }).await;
    let c = calls(&mut fabio, |c| c.away.is_some() && c.people.len() == 1).await;
    assert!(c.ring && c.by.name.ends_with("(Alfa)"), "{c:?}");
    let ticket = c.away.unwrap();

    // Con un biglietto inventato non si entra, e all'altra azienda serve la firma.
    assert!(cross(&b, &"0".repeat(32)).await.is_none());
    assert!(dial(&format!("ws://{}/federation/call/{}", a.addr, "0".repeat(32)), 1 << 20).await.is_err());

    let mut far = cross(&b, &ticket).await.unwrap();
    let there = far.called().await;
    assert_eq!(there, call);
    let c = calls(&mut anna, |c| c.people.len() == 2).await;
    assert!(c.people.iter().any(|p| p.name == "Fabio Prova (Beta)"), "il nome lo dice il server: {c:?}");
    // Sugli altri suoi dispositivi smette di squillare.
    calls(&mut fabio, |c| c.away.is_some() && c.people.iter().any(|p| p.person != 0)).await;

    // Lo schermo di Anna arriva a Fabio, e quello di Fabio ad Anna. Fuori dalla chiamata nessuno li vede.
    let (_, name, pin, key) = granted(&mut anna).await;
    let addr = format!("http://{}", a.addr);
    let mut show = relay::client::connect(&addr, video::proto::Role::Publisher, &name, &pin, &key).await.unwrap();
    let live = |t| if let Tell::Shares { shares } = t { shares.into_iter().find(|s| !s.pin.is_empty()) } else { None };
    let seen = far.hear(live).await;
    let away = format!("http://{}/away/{ticket}", b.addr);
    let mut see = relay::client::connect(&away, video::proto::Role::Viewer, &seen.room, &seen.pin, "").await.unwrap();
    let encoded = video::Encoded { key: true, width: 64, height: 64, data: vec![7; 300_000] };
    let frame = video::proto::pack(video::Codec::Mjpeg, 1, 0, &encoded);
    show.send(Message::binary(frame.clone())).await.unwrap();
    let got = async {
        loop {
            if let Message::Binary(b) = see.next().await.expect("chiuso").unwrap() {
                return b.len();
            }
        }
    };
    assert_eq!(timeout(Duration::from_secs(5), got).await.unwrap(), frame.len());
    let (mine, name, pin, key) = granted(&mut far).await;
    let _back = relay::client::connect(&away, video::proto::Role::Publisher, &name, &pin, &key).await.unwrap();
    let live = |t| match t {
        Tell::Shares { shares } => shares.into_iter().find(|s| s.id == mine && !s.pin.is_empty()),
        _ => None,
    };
    assert_eq!(anna.hear(live).await.by.name, "Fabio Prova (Beta)");

    // Il controllo parte spento, da tutte e due le parti.
    let me = |c: &Call, who: &str| c.people.iter().find(|p| p.name.starts_with(who)).unwrap().person;
    let (pf, pa) = (me(&c, "Fabio"), me(&c, "Anna"));
    far.ask(Ask::Join { share: seen.id }).await;
    far.ask(Ask::AskControl { share: seen.id }).await;
    assert!(far.notice().await.contains("controllo"));
    anna.ask(Ask::LetControl { share: seen.id, people: vec![pf] }).await;
    assert!(anna.notice().await.contains("controllo"));
    far.ask(Ask::LetControl { share: mine, people: vec![pa] }).await;
    assert!(far.notice().await.contains("controllo"));

    // Se chi amministra lo toglie, la chiamata finisce subito, e non se ne fanno altre.
    dario.deal(Deal::Allow { allow: Allow { calls: false, ..Allow::default() } }).await;
    closed(&mut far).await;
    calls_gone(&mut fabio).await;
    dario.deal(Deal::Allow { allow: Allow::default() }).await;
    anna.ask(Ask::Leave { share: call }).await;
    anna.hear(|t| matches!(t, Tell::Calls { calls } if calls.is_empty()).then_some(())).await;

    // Anche bloccando una persona, o interrompendo il collegamento.
    fabio.ask(ring(&anna.tag)).await;
    let call = fabio.called().await;
    fabio.ask(Ask::Join { share: call }).await;
    let ticket = calls(&mut anna, |c| c.away.is_some()).await.away.unwrap();
    let mut far = cross(&a, &ticket).await.unwrap();
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: false }).await;
    closed(&mut far).await;
    calls_gone(&mut anna).await;
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    let ticket = calls(&mut anna, |c| c.away.as_ref().is_some_and(|t| *t != ticket)).await.away.unwrap();
    let mut far = cross(&a, &ticket).await.unwrap();
    anna.deal(Deal::Remove { host: b.addr.clone() }).await;
    closed(&mut far).await;
    calls_gone(&mut anna).await;
}

async fn calls_gone(o: &mut One) {
    o.hear(|t| matches!(t, Tell::Calls { calls } if calls.iter().all(|c| c.away.is_none())).then_some(())).await
}

#[tokio::test]
async fn chi_perde_l_accesso_esce_anche_dalla_chiamata_di_un_altra_azienda() {
    let a = company("out-a", |_| ()).await;
    let b = company("out-b", |c| (c.recheck, c.linger) = (Duration::from_secs(3), Duration::from_secs(1))).await;
    let mut anna = One::enter(&a, "anna", true).await;
    let mut dario = One::enter(&b, "dario", true).await;
    anna.deal(add(&b, "Beta")).await;
    dario.deal(add(&a, "Alfa")).await;
    linked(&mut dario, true).await;
    linked(&mut anna, true).await;
    let dt = anna.find(&format!("dario.prova@{}", b.addr)).await.unwrap();
    anna.say("m", &dt, Body::text("buongiorno")).await.unwrap();
    dario.letter().await;
    dario.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    anna.outside(|o| o.bond == Bond::Open).await;
    anna.ask(Ask::Call { title: "Chiamata".into(), only: vec![dt], meeting: None }).await;
    anna.called().await;
    let ticket = calls(&mut dario, |c| c.away.is_some()).await.away.unwrap();
    let mut far = cross(&b, &ticket).await.unwrap();
    far.called().await;
    b.fake.revoke("dario");
    let end = async { while let Some(Ok(_)) = far.ws.next().await {} };
    timeout(Duration::from_secs(20), end).await.expect("doveva uscire");
    assert!(cross(&b, &ticket).await.is_none());
}

#[tokio::test]
async fn una_room_in_comune_tra_due_aziende() {
    let a = company("com-a", |c| c.history = Rule::On).await;
    let b = company("com-b", |_| ()).await;
    let mut anna = One::enter(&a, "anna", true).await;
    let mut bruno = One::enter(&a, "bruno", true).await;
    let mut dario = One::enter(&b, "dario", true).await;
    let mut fabio = One::enter(&b, "fabio", true).await;
    anna.deal(add(&b, "Beta")).await;
    dario.deal(add(&a, "Alfa")).await;
    linked(&mut dario, true).await;
    linked(&mut anna, true).await;
    let ft = anna.find(&format!("fabio.prova@{}", b.addr)).await.unwrap();
    let all = vec![bruno.tag.clone(), ft.clone()];

    // Ci si mette solo chi si è già accettato, e mai in una room col link.
    let lancio = Group { name: "Lancio".into(), members: all.clone(), ..Group::default() };
    anna.ask(Ask::Group { group: lancio.clone() }).await;
    assert!(anna.notice().await.contains("accettato"));
    anna.say("m", &ft, Body::text("buongiorno")).await.unwrap();
    fabio.letter().await;
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    anna.outside(|o| o.bond == Bond::Open).await;
    let mut room = anna.create(None, all.clone()).await;
    let g = room.id.clone();
    let there = |o: &Office, g: &str| o.groups.iter().any(|x| x.id == g);

    // Fabio la vede, sa di chi è, e conosce Bruno solo da lì.
    let o = fabio.state(|o| there(o, &g)).await;
    assert_eq!((o.groups[0].members.len(), o.partner(&o.groups[0])), (3, Some("Alfa")));
    let x = o.outsider(&bruno.tag).unwrap();
    assert_eq!((x.bond, x.name.as_str()), (Bond::Room, "Bruno Prova (Alfa)"));
    assert!(fabio.say("no", &bruno.tag, Body::text("?")).await.is_err());
    fabio.ask(Ask::Group { group: Group { name: "Mia".into(), ..room.clone() } }).await;
    assert!(fabio.notice().await.contains("creata"));
    assert!(dario.say("no", &g, Body::text("?")).await.is_err(), "non c'è dentro");

    // I messaggi arrivano a tutti, con l'azienda accanto al nome.
    bruno.state(|o| there(o, &g)).await;
    bruno.say("1", &g, Body::text("ciao")).await.unwrap();
    for (o, name) in [(&mut anna, "Bruno Prova"), (&mut fabio, "Bruno Prova (Alfa)")] {
        let l = o.letter().await;
        assert_eq!((l.id.as_str(), l.to.as_str(), l.from.name.as_str()), ("1", g.as_str(), name));
    }
    fabio.say("2", &g, Body::text("eccomi")).await.unwrap();
    for o in [&mut anna, &mut bruno] {
        let l = o.letter().await;
        assert_eq!((l.id.as_str(), l.from.name.as_str()), ("2", "Fabio Prova (Beta)"));
    }
    fabio.ask(Ask::Typing { to: g.clone() }).await;
    bruno.hear(|t| matches!(t, Tell::Typing { with, .. } if with == g).then_some(())).await;

    // La cronologia è accesa solo dalla prima.
    assert_eq!(bruno.past(&g).await, ["1", "2"]);
    assert_ne!(fabio.past(&g).await, ["1", "2"]);

    // Se uno la vuole cifrata vale per tutti.
    bruno.ask(wishes(|w| w.seal = vec![g.clone()])).await;
    fabio.state(|o| o.sealed == [g.clone()]).await;
    assert!(fabio.say("no", &g, Body::text("in chiaro")).await.unwrap_err().contains("cifrata"));
    bruno.ask(wishes(|_| ())).await;
    fabio.state(|o| o.sealed.is_empty()).await;
    fabio.ask(wishes(|w| w.seal = vec![g.clone()])).await;
    bruno.state(|o| o.sealed == [g.clone()]).await;
    fabio.ask(wishes(|_| ())).await;
    bruno.state(|o| o.sealed.is_empty()).await;

    // Ci si chiama anche tra chi si conosce solo da qui, da una parte e dall'altra.
    let ring = |me: &One, o: &Group| {
        let only = o.members.iter().filter(|t| **t != me.tag).cloned().collect();
        Ask::Call { title: "Lancio".into(), only, meeting: None }
    };
    bruno.ask(ring(&bruno, &room)).await;
    let call = bruno.called().await;
    bruno.ask(Ask::Join { share: call }).await;
    let c = calls(&mut fabio, |c| c.away.is_some()).await;
    assert_eq!(c.by.name, "Bruno Prova (Alfa)");
    let mut far = cross(&b, &c.away.unwrap()).await.unwrap();
    far.called().await;
    calls(&mut anna, |c| c.people.len() == 2).await;

    // Chi esce dalla room esce anche dalla chiamata, e la prima azienda lo sa.
    fabio.ask(Ask::Quit { group: g.clone() }).await;
    fabio.state(|o| o.groups.is_empty()).await;
    let o = anna.state(|o| o.groups[0].members.len() == 2).await;
    assert_eq!(o.partner(&o.groups[0]), None);
    closed(&mut far).await;
    bruno.ask(Ask::Leave { share: call }).await;

    // Chi l'ha creata può rimetterlo.
    anna.ask(Ask::Group { group: room.clone() }).await;
    anna.state(|o| o.groups[0].members.len() == 3).await;
    fabio.state(|o| there(o, &g)).await;
    fabio.ask(ring(&fabio, &room)).await;
    fabio.called().await;
    assert!(calls(&mut bruno, |c| c.away.is_some()).await.ring);

    // Chi amministra può non volerle: spariscono da lui, e di qua resta la room senza di loro.
    dario.deal(Deal::Allow { allow: Allow { rooms: false, ..Allow::default() } }).await;
    fabio.state(|o| o.groups.is_empty()).await;
    anna.state(|o| o.groups[0].members.len() == 2).await;
    dario.deal(Deal::Allow { allow: Allow::default() }).await;
    anna.ask(Ask::Group { group: room.clone() }).await;
    anna.state(|o| o.groups[0].members.len() == 3).await;
    fabio.state(|o| there(o, &g)).await;

    // Bloccare chi la gestisce è uscirne.
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: false }).await;
    fabio.state(|o| o.groups.is_empty()).await;
    anna.state(|o| o.groups[0].members.len() == 2).await;
    fabio.ask(Ask::Bond { tag: anna.tag.clone(), yes: true }).await;
    anna.ask(Ask::Group { group: room.clone() }).await;
    anna.state(|o| o.groups[0].members.len() == 3).await;
    fabio.state(|o| there(o, &g)).await;

    // Se chi l'ha creata la chiude, sparisce anche di là; se le aziende si lasciano, pure.
    room.id.clear();
    let two = anna.create_as("Due", room).await;
    fabio.state(|o| o.groups.len() == 2).await;
    anna.ask(Ask::Quit { group: g.clone() }).await;
    fabio.state(|o| o.groups.len() == 1 && there(o, &two)).await;
    dario.deal(Deal::Remove { host: a.addr.clone() }).await;
    fabio.state(|o| o.groups.is_empty()).await;
    anna.state(|o| o.groups.iter().all(|x| o.partner(x).is_none() && x.members.len() == 2)).await;
    for s in [a, b] {
        std::fs::remove_dir_all(s.cfg.data.unwrap()).unwrap();
    }
}

impl One {
    async fn create_as(&mut self, name: &str, group: Group) -> String {
        self.ask(Ask::Group { group: Group { name: name.into(), ..group } }).await;
        self.hear(|t| if let Tell::Room { group } = t { Some(group) } else { None }).await
    }
}
