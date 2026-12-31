//! Due aziende, ognuna col suo server: collegarle, scriversi, smettere.

mod mano;
mod squadra;

use mano::Hand;
use squadra::*;
use video::ally::Deal;
use video::chat::*;
use video::team::*;

#[test]
fn due_aziende_dall_app() {
    let dir = std::env::temp_dir().join(format!("proj-aziende-{}", std::process::id()));
    std::env::set_var("PROJ_HOME", &dir);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (a, b) = rt.block_on(async { (company("alfa").await, company("beta").await) });
    rt.block_on(enter(&a.addr));
    let mut fabio = rt.block_on(join(&b.addr, &b.fake, "fabio", "f"));
    rt.block_on(say(&mut fabio, Ask::Inbox { keeps: true }));
    // Uno alla volta: a server appena acceso il secondo dovrebbe riprovare.
    rt.block_on(hear(&mut fabio, |t| matches!(t, Tell::Ready { .. }).then_some(())));
    let mut dario = rt.block_on(join(&b.addr, &b.fake, "dario", "d"));
    let deal = Deal::Add { host: a.addr.clone(), name: "Alfa".into() };
    rt.block_on(say(&mut dario, Ask::Deal { deal }));
    let r = rt.block_on(hear(&mut dario, |t| match t {
        Tell::Desk { message, ok, .. } => Some((message, ok)),
        _ => None,
    }));
    assert!(r.1, "{}", r.0);

    // Chi amministra aggiunge l'altra azienda.
    let mut h = Hand::new(1100.0, 760.0);
    h.click("Impostazioni");
    h.click("Altre aziende");
    h.sees("Nessuna.");
    h.write("Indirizzo del suo server", &b.addr);
    h.write("Nome", "Beta");
    h.shot("aziende");
    h.click("Aggiungi");
    let host = b.addr.split("://").last().unwrap().to_string();
    h.sees(&format!("{host} · Collegata"));
    h.shot("aziende-collegate");

    // Si cerca con l'indirizzo completo, e finché non accetta si può scrivere poco.
    h.click("Chat");
    h.click("Cerca una persona di un'altra azienda");
    h.write("Indirizzo di una persona di un'altra azienda", &format!("fabio.prova@{host}"));
    h.shot("cerca-fuori");
    h.click("Cerca");
    h.sees("Fabio Prova (Beta)");
    h.sees("Non ha ancora accettato. Puoi scrivere al massimo 3 messaggi.");
    h.write("Messaggio", "Buongiorno da Alfa");
    h.click("Invia");
    let (text, anna) = rt.block_on(hear(&mut fabio, |t| match t {
        Tell::Said { said: Said { body: Body::Text { text, .. }, from, .. }, .. } => Some((text, from)),
        _ => None,
    }));
    assert_eq!((text.as_str(), anna.name.as_str()), ("Buongiorno da Alfa", "Anna Prova (Alfa)"));
    let (id, to) = ("f1".to_string(), anna.tag.clone());
    rt.block_on(say(&mut fabio, Ask::Say { id, to, body: Body::text("Buongiorno a voi") }));
    h.sees("Buongiorno a voi");
    h.gone("Non ha ancora accettato. Puoi scrivere al massimo 3 messaggi.");
    h.shot("chat-fuori");

    // Mi chiama dal suo server: rispondo passando dal mio.
    let ring = |to: &str| Ask::Call { title: "Punto".into(), only: vec![to.into()], meeting: None };
    let called = |t| if let Tell::Called { share } = t { Some(share) } else { None };
    rt.block_on(say(&mut fabio, ring(&anna.tag)));
    let call = rt.block_on(hear(&mut fabio, called));
    h.sees("Fabio Prova (Beta) ti sta chiamando");
    h.shot("squilla-fuori");
    h.click("Rispondi");
    rt.block_on(hear(&mut fabio, |t| match t {
        Tell::Calls { calls } => {
            calls.iter().any(|c| c.people.iter().any(|p| p.name == "Anna Prova (Alfa)")).then_some(())
        }
        _ => None,
    }));
    h.sees("Esci dalla chiamata");
    h.gone("Fabio Prova (Beta) ti sta chiamando");
    h.shot("chiamata-fuori");
    rt.block_on(say(&mut fabio, Ask::Leave { share: call }));
    h.gone("Esci dalla chiamata");

    // E lo chiamo io.
    h.click("Chiama");
    let away = rt.block_on(hear(&mut fabio, |t| match t {
        Tell::Calls { calls } => calls.into_iter().find_map(|c| c.away),
        _ => None,
    }));
    assert_eq!(away.len(), 32);
    h.click("Esci dalla chiamata");

    // Una room con dentro anche lui.
    h.click("Crea una room");
    h.write("Nome della room", "Lancio");
    h.click("Fabio Prova (Beta)");
    h.shot("room-fuori-nuova");
    h.click("Crea");
    h.sees("Anna Prova, Fabio Prova (Beta)");
    h.shot("room-fuori-chi");
    h.click("Torna ai messaggi");
    h.sees("con Beta");
    let room = rt.block_on(hear(&mut fabio, |t| match t {
        Tell::Office { office } => office.groups.first().map(|g| g.id.clone()),
        _ => None,
    }));
    let (id, body) = ("f2".to_string(), Body::text("Eccomi nella room"));
    rt.block_on(say(&mut fabio, Ask::Say { id, to: room, body }));
    h.sees("Eccomi nella room");
    h.gone("Trasmetti qui");
    h.shot("room-fuori");
    h.click("Fabio Prova (Beta)");

    // Bloccare e tornare indietro.
    h.click("Altro");
    h.menu("Blocca");
    h.sees("Hai bloccato questa persona: quello che scrive non arriva.");
    h.click("Sblocca");
    h.gone("Hai bloccato questa persona: quello che scrive non arriva.");

    // Si interrompe subito, e la conversazione resta da rileggere.
    h.click("Impostazioni");
    h.click("Altre aziende");
    h.click("Interrompi con Beta");
    h.click("Sì, interrompi");
    h.sees("Nessuna.");
    h.click("Chat");
    h.sees("Buongiorno a voi");
    h.shot("fuori-interrotta");
    let _ = std::fs::remove_dir_all(dir);
}
