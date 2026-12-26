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
    tag: String,
    pass: String,
}

impl One {
    /// `keeps`: come l'app, che conserva i messaggi; il browser no.
    async fn enter(s: &Server, who: &str, keeps: bool) -> One {
        let (id_token, access_token) = s.fake.login(who, "app");
        let mut ws = dial(&format!("ws://{}/team", s.addr), 1 << 20).await.unwrap();
        let hello =
            Ask::Hello { version: TEAM_VERSION, id_token, access_token, device: who.into(), kind: Kind::Window };
        ws.send(Message::text(json(&hello))).await.unwrap();
        let mut one = One { ws, tag: String::new(), pass: String::new() };
        one.tag = one.hear(|t| if let Tell::Welcome { me, .. } = t { Some(me.tag) } else { None }).await;
        one.ask(Ask::Inbox { keeps }).await;
        one.pass = one.hear(|t| if let Tell::Ready { pass, .. } = t { Some(pass) } else { None }).await;
        one
    }

    async fn ask(&mut self, a: Ask) {
        self.ws.send(Message::text(json(&a))).await.unwrap();
    }

    async fn hear<T>(&mut self, f: impl Fn(Tell) -> Option<T>) -> T {
        let find = async {
            loop {
                if let Message::Text(t) = self.ws.next().await.expect("chiuso").unwrap() {
                    if let Some(v) = f(parse(&t).unwrap()) {
                        return v;
                    }
                }
            }
        };
        timeout(Duration::from_secs(10), find).await.expect("messaggio mai arrivato")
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
    let body = Body::File { name: "a.png".into(), size: 4, file: file.clone(), key: None };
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
    assert!(anna.notice().await.contains("resta chiuso"));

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
    let body = Body::Text { text: "@Bruno guarda".into(), reply: None, mentions: vec![b] };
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
        let ask = Ask::Guest { version: TEAM_VERSION, name: "Carla".into(), meeting: "x".into(), pin: "y".into() };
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
