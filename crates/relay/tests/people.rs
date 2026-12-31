//! Gli amministratori gestiscono le persone della loro organizzazione, e nient'altro.

use fakeoidc::{zitadel, Fake};
use futures_util::{SinkExt, StreamExt};
use relay::admin::Zitadel;
use relay::client::{dial, Socket};
use relay::oidc::Oidc;
use relay::tokio_tungstenite::tungstenite::Message;
use relay::{Config, Secret};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::time::timeout;
use video::admin::{Act, Desk};
use video::team::*;

async fn server(data: Option<std::path::PathBuf>) -> (String, Arc<Fake>) {
    let fake = Fake::start(0).await;
    let oidc = Oidc {
        issuer: fake.issuer.clone(),
        client_id: "app".into(),
        web_client_id: "web".into(),
        role: Some("schermo".into()),
        ..Default::default()
    };
    let zitadel = Zitadel { token: Secret(zitadel::TOKEN.into()), project: zitadel::PROJECT.into() };
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let cfg = Config { oidc: Some(oidc), zitadel: Some(zitadel), data, ..Default::default() };
    tokio::spawn(relay::serve(l, cfg, std::future::pending()));
    (addr, fake)
}

struct One(Socket);

impl One {
    async fn enter(addr: &str, fake: &Fake, who: &str) -> One {
        let (id_token, access_token) = fake.login(who, "app");
        let mut one = One(dial(&format!("ws://{addr}/team"), 1 << 20).await.unwrap());
        let (version, kind) = (TEAM_VERSION, Kind::Window);
        one.ask(Ask::Hello {
            version,
            level: LEVEL,
            id_token,
            access_token,
            device: who.into(),
            kind,
            name: "portatile".into(),
            web: false,
        })
        .await;
        one.hear(|t| matches!(t, Tell::Welcome { .. }).then_some(())).await;
        one.ask(Ask::Inbox { keeps: true }).await;
        one
    }

    async fn ask(&mut self, a: Ask) {
        self.0.send(Message::text(json(&a))).await.unwrap();
    }

    async fn hear<T>(&mut self, f: impl Fn(Tell) -> Option<T>) -> T {
        let find = async {
            loop {
                if let Message::Text(t) = self.0.next().await.expect("chiuso").unwrap() {
                    if let Some(v) = parse(&t).ok().and_then(&f) {
                        return v;
                    }
                }
            }
        };
        timeout(Duration::from_secs(5), find).await.expect("mai arrivato")
    }

    async fn act(&mut self, act: Act) -> (Option<Desk>, String, bool) {
        self.ask(Ask::Admin { act }).await;
        let get =
            |t| if let Tell::Desk { desk, message, ok } = t { Some((desk.map(|d| *d), message, ok)) } else { None };
        self.hear(get).await
    }

    async fn fine(&mut self, act: Act) -> Desk {
        let (desk, message, ok) = self.act(act.clone()).await;
        assert!(ok, "{act:?}: {message}");
        desk.unwrap()
    }

    async fn no(&mut self, act: Act, why: &str) {
        let (_, message, ok) = self.act(act.clone()).await;
        assert!(!ok && message.contains(why), "{act:?}: {ok} {message}");
    }

    async fn is_admin(&mut self) -> bool {
        self.hear(|t| if let Tell::Office { office } = t { Some(office.admin) } else { None }).await
    }

    async fn gone(&mut self) {
        let end = async {
            while let Some(Ok(m)) = self.0.next().await {
                if m.is_close() {
                    break;
                }
            }
        };
        timeout(Duration::from_secs(5), end).await.expect("ancora dentro");
    }
}

fn s(t: &str) -> String {
    t.into()
}

fn list(org: &str) -> Act {
    Act::List { org: org.into() }
}

fn new(org: &str, email: &str, admin: bool) -> Act {
    Act::AddPerson { org: org.into(), name: s("Gina"), surname: s("Nuova"), email: email.into(), admin }
}

#[tokio::test]
async fn chi_non_amministra_non_tocca_nulla() {
    let (addr, fake) = server(None).await;
    let mut bruno = One::enter(&addr, &fake, "bruno").await;
    assert!(!bruno.is_admin().await);
    for act in [
        list(""),
        list("org-2"),
        new("", "gina@example.com", true),
        Act::SetAdmin { org: s(""), user: s("bruno"), on: true },
        Act::Remove { org: s(""), user: s("carla"), confirm: s("Carla Prova") },
        Act::AddCompany { name: s("Mia") },
    ] {
        bruno.no(act, "serve un amministratore").await;
    }
    assert_eq!(fake.store.lock().unwrap().people.len(), 6);
}

#[tokio::test]
async fn un_amministratore_gestisce_solo_i_suoi() {
    let (addr, fake) = server(None).await;
    // Dario amministra la seconda; "owner" fuori da quella principale non vale nulla in più.
    fake.store.lock().unwrap().person("dario").unwrap().roles = vec![s("schermo"), s("admin"), s("owner")];
    let mut dario = One::enter(&addr, &fake, "dario").await;
    assert!(dario.is_admin().await);
    let d = dario.fine(list("")).await;
    assert!(!d.owner && d.companies.is_empty() && d.org == "org-2");
    assert_eq!(d.people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Dario Prova", "Fabio Prova"]);
    dario.no(list("org-1"), "solo la tua").await;
    dario.no(new("org-1", "gina@example.com", false), "solo la tua").await;
    // Una persona di un'altra organizzazione, indicata come se fosse della propria.
    let theft = Act::Active { org: s(""), user: s("bruno"), on: false };
    dario.no(theft, "non è nella tua").await;
    dario.no(Act::SetAdmin { org: s("org-2"), user: s("bruno"), on: true }, "non è nella tua").await;
    dario.no(Act::Remove { org: s(""), user: s("../organizations/org-1"), confirm: s("") }, "non valida").await;
    dario.no(Act::Remove { org: s(""), user: s("dario"), confirm: s("Dario Prova") }, "non puoi farlo su di te").await;
    dario.no(Act::AddCompany { name: s("Altra") }, "serve chi gestisce tutte").await;
    dario.no(Act::RemoveCompany { org: s(""), confirm: s("Squadra org-2") }, "serve chi gestisce tutte").await;
    dario.no(new("", "non un indirizzo", false), "indirizzo").await;

    let d = dario.fine(new("", "gina@example.com", true)).await;
    let gina = d.people.iter().find(|p| p.name == "Gina Nuova").unwrap().clone();
    assert!(gina.admin && gina.waiting && gina.enters && gina.active && !gina.locked);
    dario.no(new("", "Gina@Example.com", false), "c'è già").await;
    {
        let mut store = fake.store.lock().unwrap();
        assert_eq!(store.invites, std::slice::from_ref(&gina.id));
        let p = store.person(&gina.id).unwrap();
        assert_eq!((p.org.as_str(), &p.roles), ("org-2", &vec![s("schermo"), s("admin")]));
    }
    let d = dario.fine(Act::SetAdmin { org: s(""), user: gina.id.clone(), on: false }).await;
    assert!(!d.people.iter().find(|p| p.id == gina.id).unwrap().admin);
    // Tolto il ruolo, da quel momento non amministra più: si chiede ogni volta.
    fake.store.lock().unwrap().person("dario").unwrap().roles = vec![s("schermo")];
    dario.no(Act::Active { org: s(""), user: gina.id, on: false }, "serve un amministratore").await;
}

#[tokio::test]
async fn chi_gestisce_tutto_crea_ed_elimina() {
    let data = std::env::temp_dir().join(format!("rustrovo-persone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let (addr, fake) = server(Some(data.clone())).await;
    let mut anna = One::enter(&addr, &fake, "anna").await;
    let mut bruno = One::enter(&addr, &fake, "bruno").await;
    let mut dario = One::enter(&addr, &fake, "dario").await;
    let d = anna.fine(list("")).await;
    assert!(d.owner && d.companies.len() == 2 && d.people.len() == 4);
    // Elena ha un incarico dentro Zitadel: da qui non si tocca.
    assert!(d.people.iter().all(|p| p.locked == ["anna", "elena"].contains(&p.id.as_str())));
    anna.no(Act::Active { org: s(""), user: s("elena"), on: false }, "amministra Zitadel").await;
    anna.no(list("org-inventata"), "non usa Rustrovo").await;

    // Fatto amministratore se ne accorge subito, e resta collegato.
    assert!(!bruno.is_admin().await);
    anna.fine(Act::SetAdmin { org: s(""), user: s("bruno"), on: true }).await;
    assert!(bruno.is_admin().await);
    bruno.no(Act::Active { org: s(""), user: s("anna"), on: false }, "amministra Zitadel").await;
    // Disattivato esce subito.
    anna.fine(Act::Active { org: s(""), user: s("bruno"), on: false }).await;
    bruno.gone().await;

    anna.fine(Act::AddCompany { name: s("Nuova azienda") }).await;
    anna.no(Act::AddCompany { name: s("Nuova azienda") }, "esiste già").await;
    let d = anna.fine(list("")).await;
    let new_one = d.companies.iter().find(|c| c.name == "Nuova azienda").unwrap().id.clone();
    let d = anna.fine(new(&new_one, "gina@example.com", true)).await;
    assert_eq!((d.org.as_str(), d.people.len()), (new_one.as_str(), 1));
    let gina = d.people[0].id.clone();
    anna.no(Act::Remove { org: new_one.clone(), user: gina.clone(), confirm: s("gina") }, "nome esatto").await;
    let d = anna.fine(Act::Remove { org: new_one, user: gina, confirm: s("Gina Nuova") }).await;
    assert!(d.people.is_empty());

    anna.no(Act::RemoveCompany { org: s("org-1"), confirm: s("Squadra org-1") }, "non si può eliminare").await;
    anna.no(Act::RemoveCompany { org: s("org-2"), confirm: s("") }, "nome esatto").await;
    let d = anna.fine(Act::RemoveCompany { org: s("org-2"), confirm: s("Squadra org-2") }).await;
    assert!(d.org == "org-1" && d.companies.iter().all(|c| c.id != "org-2"));
    dario.gone().await;

    // Nel registro solo identificativi.
    let log = std::fs::read_to_string(data.join("registro.log")).unwrap();
    assert!(log.contains("anna elimina-organizzazione organizzazione=org-2") && !log.contains("example.com"), "{log}");
    assert!(!log.contains("Gina") && log.lines().count() == 6, "{log}");
    let _ = std::fs::remove_dir_all(&data);
}
