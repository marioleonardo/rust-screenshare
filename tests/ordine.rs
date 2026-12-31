//! Tenere in ordine le chat: risposte sotto un messaggio, attività, cartelle, salvati, bozze.

mod mano;
mod squadra;

use mano::Hand;
use squadra::{hear, say, team, Team};
use std::time::Duration;
use video::chat::*;
use video::team::*;

#[test]
fn chat_in_ordine() {
    let Team { rt, mut bruno, dir, .. } = team();
    let mut h = Hand::new(1100.0, 760.0);
    h.sees("Bruno Prova");
    let tag = rt.block_on(async {
        say(&mut bruno, Ask::Inbox { keeps: true }).await;
        hear(&mut bruno, |t| match t {
            Tell::Contacts { contacts } => contacts.into_iter().find(|c| c.name == "Anna Prova").map(|c| c.tag),
            _ => None,
        })
        .await
    });
    let send = |bruno: &mut _, id: &str, body: Body| {
        rt.block_on(say(bruno, Ask::Say { id: id.into(), to: tag.clone(), body }));
    };
    let got = |bruno: &mut _| {
        rt.block_on(hear(bruno, |t| match t {
            Tell::Said { said, .. } if !matches!(said.body, Body::Seen { .. }) => Some(said),
            _ => None,
        }))
    };
    send(&mut bruno, "b1", Body::text("Che colore usiamo?"));
    h.click("Chat (1)");
    h.click("Bruno Prova (1)");

    // Sotto un messaggio.
    h.over("Che colore usiamo?");
    h.click("Rispondi qui sotto");
    h.sees("Risposte sotto un messaggio");
    h.write("Messaggio", "Il blu");
    h.press("enter");
    match got(&mut bruno).body {
        Body::Text { text, reply, under, .. } => {
            assert_eq!((&*text, reply.as_deref(), under.as_deref()), ("Il blu", Some("b1"), Some("b1")));
        }
        b => panic!("{b:?}"),
    }
    send(&mut bruno, "b2", Body::text("Intanto ho finito la pagina"));
    let below = Body::Text { text: "Meglio scuro".into(), reply: None, mentions: vec![], under: Some("b1".into()) };
    send(&mut bruno, "b3", below);
    h.sees("Meglio scuro");
    assert!(!h.has("Intanto ho finito la pagina"));
    h.shot("sotto");
    h.click("Torna ai messaggi");
    h.sees("Intanto ho finito la pagina");
    assert!(!h.has("Il blu"));
    h.shot("traccia");
    h.click_like("2 risposte");
    h.sees("Il blu");
    h.press("escape");
    h.click("Bruno Prova sotto «Che colore usiamo?»: Meglio scuro");
    h.sees("Il blu");
    h.press("escape");
    h.sees("Intanto ho finito la pagina");

    // Una cosa da fare, segnata dall'altro.
    h.click("Attività");
    h.write("Cosa c'è da fare", "Mandare il preventivo");
    h.click("Entro");
    h.shot("attivita-nuova");
    h.click("Aggiungi");
    let task = got(&mut bruno);
    assert!(matches!(&task.body, Body::Task { text, due: Some(_), .. } if text == "Mandare il preventivo"));
    h.sees("Mandare il preventivo");
    send(&mut bruno, "v1", Body::Vote { to: task.id.clone(), picks: vec![0] });
    h.until("fatta", |h| h.all().iter().any(|t| t.contains("fatta, segnata da Bruno Prova")));
    h.click("Mandare il preventivo");
    assert_eq!(got(&mut bruno).body, Body::Vote { to: task.id, picks: vec![] });
    h.shot("attivita");
    h.click("File");
    h.sees("Nessun file.");
    h.click("Torna ai messaggi");

    // Salvato, e ritrovato.
    h.over("Intanto ho finito la pagina");
    h.click("Altro sul messaggio");
    h.menu("Salva");
    h.click("Salvati");
    h.sees("Bruno Prova · Bruno Prova");
    h.shot("salvati");
    h.click("Tutte");

    // In una cartella.
    h.click("Altro");
    h.menu("Cartella");
    h.menu("Nuova cartella");
    h.write("Nome della cartella", "Clienti");
    h.click("Crea");
    h.click("Clienti");
    h.gone("Tutto il team");
    h.sees("Bruno Prova");
    h.shot("cartella");

    // La bozza resta anche chiudendo, e le chat si vedono senza il server.
    h.write("Messaggio", "da finire");
    std::thread::sleep(Duration::from_secs(1));
    h.until("bozza salvata", |_| {
        let all = std::fs::read_dir(dir.join("chat")).unwrap().flatten();
        all.filter_map(|d| std::fs::read_to_string(d.path().join("bozze.json")).ok()).any(|t| t.contains("da finire"))
    });
    drop(h);
    let mut p = screenshare::login::Prefs::load();
    let old = p.site.server.clone();
    let known = screenshare::chat::Known::load(&old).unwrap();
    assert!(known.contacts.iter().any(|c| c.name == "Bruno Prova"));
    // Lo stesso server, spento.
    rt.shutdown_background();
    p.site.signed_in = true;
    p.save().unwrap();
    let mut h = Hand::new(1100.0, 760.0);
    h.click("Chat");
    h.click("Bruno Prova");
    h.sees("Intanto ho finito la pagina");
    h.sees("da finire");
    h.shot("senza-server");
    drop(h);
    let _ = std::fs::remove_dir_all(dir);
}
