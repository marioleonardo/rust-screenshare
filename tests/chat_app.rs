//! La chat dell'app, usata per intero.

mod mano;
mod squadra;

use mano::Hand;
use squadra::{hear, say, team, Team};
use video::chat::*;
use video::team::*;

#[test]
fn tutta_la_chat() {
    let Team { rt, mut bruno, dir, .. } = team();
    screenshare::diary::start(false);
    let mut h = Hand::new(1000.0, 720.0);
    h.sees("Bruno Prova");
    h.sees("C'è una versione nuova di Rustrovo: 99.0.0");
    h.shot("versione");
    h.click("Non ora");
    h.gone("C'è una versione nuova di Rustrovo: 99.0.0");
    h.click("Impostazioni");
    h.click("Informazioni");
    h.sees("Dal tuo server si può scaricare la 99.0.0.");
    log::warn!(target: "screenshare", "prova da https://segreto.example.com");
    h.click("Salva diagnosi");
    h.shot("informazioni");
    let saved = std::fs::read_to_string(dir.join("rustrovo-diagnosi.txt")).unwrap();
    assert!(saved.contains("Team: collegato") && saved.contains("prova da [indirizzo]"), "{saved}");
    assert!(!saved.contains("segreto") && !saved.contains("Anna"), "{saved}");
    let tag = rt.block_on(async {
        say(&mut bruno, Ask::Inbox { keeps: true }).await;
        hear(&mut bruno, |t| match t {
            Tell::Contacts { contacts } => contacts.into_iter().find(|c| c.name == "Anna Prova").map(|c| c.tag),
            _ => None,
        })
        .await
    });
    let mut n = 0;
    let mut send = |bruno: &mut _, body: Body| {
        n += 1;
        rt.block_on(say(bruno, Ask::Say { id: format!("b{n}"), to: tag.clone(), body }));
    };
    let got = |bruno: &mut _, f: fn(Body) -> Option<String>| {
        rt.block_on(hear(bruno, |t| match t {
            Tell::Said { said, .. } => f(said.body),
            _ => None,
        }))
    };
    send(&mut bruno, Body::text("Leggi https://example.com/doc entro sera"));
    h.click("Chat (1)");
    h.click("Bruno Prova (1)");
    h.sees("Leggi https://example.com/doc entro sera");

    // Rispondere, con i comandi che compaiono sul messaggio.
    h.over("Leggi https://example.com/doc entro sera");
    h.click("Rispondi");
    h.sees("Rispondi a: Leggi");
    h.write("Messaggio", "Va bene");
    h.press("enter");
    let answer = got(&mut bruno, |b| match b {
        Body::Text { text, reply, .. } => Some(format!("{text}|{}", reply?)),
        _ => None,
    });
    assert_eq!(answer, "Va bene|b1");
    h.sees("Bruno Prova: Leggi");

    // Una faccina, e poi via.
    h.over("Va bene");
    h.click("Reagisci");
    h.shot("faccine");
    h.click("🎉");
    let react = |b| if let Body::React { emoji, .. } = b { Some(emoji) } else { None };
    assert_eq!(got(&mut bruno, react), "🎉");
    h.click("🎉 1");
    assert_eq!(got(&mut bruno, react), "");

    // Correggere.
    h.over("Va bene");
    h.click("Altro sul messaggio");
    h.shot("menu-messaggio");
    h.menu("Correggi");
    h.sees("Stai correggendo un messaggio");
    h.input(", grazie");
    h.click("Correggi");
    assert_eq!(got(&mut bruno, |b| if let Body::Edit { text, .. } = b { Some(text) } else { None }), "Va bene, grazie");
    h.sees("corretto");

    // Fissare e cercare.
    h.over("Va bene, grazie");
    h.click("Altro sul messaggio");
    h.menu("Fissa in alto");
    h.sees("Fissato");
    h.click("Cerca nei messaggi");
    h.write("Testo da cercare", "entro sera");
    h.gone("corretto");
    h.sees("Leggi https://example.com/doc entro sera");
    h.click("Chiudi");
    h.sees("corretto");

    // Un sondaggio, votato da tutti e due.
    h.click("Sondaggio");
    h.write("Domanda", "Pizza o sushi?");
    h.write("Risposta 1", "Pizza");
    h.write("Risposta 2", "Sushi");
    h.shot("sondaggio");
    h.click("Manda sondaggio");
    h.click("Pizza (0)");
    h.sees("Pizza (1)");
    h.sees("Risposte: 1");

    // Nominare qualcuno.
    h.write("Messaggio", "ciao @bru");
    h.click("@Bruno Prova");
    h.press("enter");
    let named = got(&mut bruno, |b| match b {
        Body::Text { text, mentions, .. } if !mentions.is_empty() => Some(text),
        _ => None,
    });
    assert_eq!(named, "ciao @Bruno Prova");

    // A capo con Maiusc, e una bozza che resta.
    h.write("Messaggio", "prima");
    h.press("shift-enter");
    h.input("seconda");
    h.click("Tutto il team");
    h.shot("bozza");
    h.click("Bruno Prova");
    h.press("enter");
    let two =
        got(
            &mut bruno,
            |b| if let Body::Text { text, .. } = b { text.contains("prima").then_some(text) } else { None },
        );
    assert_eq!(two, "prima\nseconda");

    // Tanti messaggi: si vede l'ultimo, e tornando su si resta dove si era.
    // Bruno va piano quanto vuole il server; Anna intanto conferma ogni messaggio.
    for i in 0..45 {
        send(&mut bruno, Body::text(format!("riga {i}")));
        std::thread::sleep(std::time::Duration::from_millis(if i < 20 { 0 } else { 120 }));
    }
    h.sees("riga 44");
    assert!(!h.has("troppi messaggi insieme: aspetta un momento"));
    h.shot("chat-lunga");

    // Eliminare per tutti.
    h.write("Messaggio", "da togliere");
    h.press("enter");
    h.over("da togliere");
    h.click("Altro sul messaggio");
    h.menu("Elimina per tutti");
    h.click("Sì, elimina");
    h.sees("Messaggio eliminato");

    // Una room fissa.
    h.click("Crea una room");
    h.write("Nome della room", "Progetto");
    h.click("Bruno Prova");
    h.shot("room");
    h.click("Crea");
    // Appena creata chiede come vedere chi trasmette.
    h.sees("Quando qualcuno trasmette qui");
    h.click("Torna ai messaggi");
    h.sees("2 persone");
    h.write("Messaggio", "benvenuti");
    h.click("Invia");
    assert_eq!(got(&mut bruno, |b| b.words().filter(|w| w == "benvenuti")), "benvenuti");
    h.click("Altro");
    h.shot("menu-room");
    h.menu("Esci dalla room");
    h.click("Sì, esci");
    h.sees("Scegli una persona");
    let _ = std::fs::remove_dir_all(dir);
}
