//! Le room viste dalla finestra: codice e link, ospiti alla porta, trasmettere lì dentro.

mod mano;
mod squadra;

use mano::Hand;
use screenshare::login::Prefs;
use squadra::{cast, hear, say, team, Team};
use video::chat::*;
use video::look::{How, Opening};
use video::team::*;

#[test]
fn una_room_per_chi_non_ha_un_account() {
    let Team { rt, addr, mut bruno, fake, dir } = team();
    let mut h = Hand::new(1000.0, 760.0);
    h.sees("Bruno Prova");
    rt.block_on(say(&mut bruno, Ask::Inbox { keeps: true }));

    h.click("Chat");
    h.click("Crea una room");
    h.write("Nome della room", "Lancio");
    h.click("Temporanea");
    h.click("Per un evento");
    h.sees("Archiviala quando l'evento è finito");
    h.shot("room-nuova");
    h.click("In qualsiasi momento");
    h.click("Bruno Prova");
    h.click("Crea");
    h.sees("Per invitare");
    h.shot("room");
    h.click("Copia codice");
    let code = h.copied();
    assert_eq!(room_code(&code).as_ref(), Some(&code));
    h.click("Copia link");
    assert_eq!(h.copied(), format!("{addr}/#room={code}"));

    // Un ospite bussa, e lo si fa entrare da qualunque pagina.
    let mut gina = rt.block_on(async {
        let mut ws = relay::client::dial(&format!("{}/team", addr.replace("http", "ws")), 1 << 20).await.unwrap();
        let (name, pin) = ("Gina".into(), code.clone());
        let ask =
            Ask::Guest { version: TEAM_VERSION, level: LEVEL, name, meeting: String::new(), pin, device: "g".into() };
        say(&mut ws, ask).await;
        hear(&mut ws, |t| matches!(t, Tell::Waiting { .. }).then_some(())).await;
        ws
    });
    h.click("Calendario");
    h.sees("Gina (ospite) vuole entrare in Lancio");
    h.shot("room-ospite");
    h.click("Fai entrare");
    rt.block_on(hear(&mut gina, |t| matches!(t, Tell::Called { .. }).then_some(())));
    h.click("Chat");
    h.click("Fai uscire Gina (ospite)");
    h.gone("Ospiti dentro adesso");

    // Per questa room basta un avviso; altrove resta la finestrella.
    h.click("Avviso da cliccare");
    h.sees("Come nelle altre room");
    let group = Prefs::load().rooms.keys().next().unwrap().clone();
    assert_eq!(Prefs::load().rooms[&group], Opening { how: How::Banner, sound: false });
    let (_, shown) = cast(&rt, &mut bruno, &addr, "Prove", Some(&group));
    h.sees("Bruno Prova trasmette in Lancio: Prove");
    h.shot("room-avviso");
    h.click("Torna ai messaggi");
    h.sees("Bruno Prova sta trasmettendo: Prove");
    h.click("Ignora");
    h.gone("trasmette in Lancio");
    drop(shown);

    // Trasmettere qui lo vede solo chi è nella room.
    h.click("Trasmetti qui");
    h.until("elenco sorgenti", |h| h.has("Cosa mostrare: "));
    if !h.has("Cosa mostrare: Schermata di prova") {
        let name = h.all().into_iter().find(|t| t.starts_with("Cosa mostrare: ")).unwrap();
        h.click(&name);
        h.click("Schermata di prova");
    }
    h.shot("room-trasmetti");
    h.click("Inizia a trasmettere");
    h.sees("In onda");
    let mine = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Shares { shares } => shares.into_iter().find(|s| s.by.name == "Anna Prova"),
        _ => None,
    }));
    assert_eq!(mine.group.as_deref(), Some(&*group));

    // Fermata da un altro dei miei dispositivi, come fa l'icona. Un altro non può.
    rt.block_on(say(&mut bruno, Ask::End { share: mine.id }));
    let mut icon = rt.block_on(squadra::join(&addr, &fake, "anna", "icona"));
    assert!(h.has("In onda"));
    rt.block_on(say(&mut icon, Ask::End { share: mine.id }));
    h.gone("In onda");

    // E con un clic si rifà uguale.
    h.app_mut(|a| a.cast_again());
    h.sees("In onda");
    let again = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Shares { shares } => shares.into_iter().find(|s| s.id != mine.id && s.by.name == "Anna Prova"),
        _ => None,
    }));
    assert_eq!(again.group.as_deref(), Some(&*group));
    h.click("Ferma");

    // Archiviata: non ci si entra più.
    h.click("Chat");
    h.click("Com'è la room");
    h.click("Archivia");
    h.sees("È archiviata");
    h.shot("room-archiviata");
    h.click("Entra con un codice");
    h.write("Codice o link della room", &format!("{addr}/#room={code}"));
    h.click("Entra");
    h.sees("questa room è archiviata");
    let _ = std::fs::remove_dir_all(dir);
}
