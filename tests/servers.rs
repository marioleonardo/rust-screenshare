//! Più server insieme, e la stessa persona su più dispositivi.

mod mano;
mod squadra;

use mano::Hand;
use screenshare::login::Prefs;
use squadra::*;
use video::chat::*;
use video::team::*;

const NOTE: &str = "Sei dentro anche da anna-portatile";

async fn write(ws: &mut relay::client::Socket, id: &str, text: &str) {
    say(ws, Ask::Say { id: id.into(), to: EVERYONE.into(), body: Body::text(text) }).await;
}

#[test]
fn tre_server_e_due_dispositivi() {
    let Team { rt, addr: first, mut bruno, fake, dir } = team();
    let (second, third) = rt.block_on(async { (other().await, other().await) });
    let host = |a: &str| a.split("://").last().unwrap().to_string();
    let (a, b, c) = (host(&first), host(&second.addr), host(&third.addr));
    let mut there = rt.block_on(join(&second.addr, &second.fake, "bruno", "b"));
    for ws in [&mut there, &mut bruno] {
        rt.block_on(say(ws, Ask::Inbox { keeps: true }));
        rt.block_on(hear(ws, |t| matches!(t, Tell::Ready { .. }).then_some(())));
    }
    let mut h = Hand::new(1100.0, 720.0);

    // Un elenco solo, col nome del server accanto.
    h.click("Chat");
    for s in [&a, &b, &c] {
        h.sees(&format!("Tutto il team, {s}"));
    }
    // Chi entra dopo non riceve quello che si è scritto prima: Bruno si vede solo da dentro.
    h.sees(&format!("Bruno Prova, {b}"));
    rt.block_on(write(&mut there, "x1", "Dal secondo server"));
    h.click(&format!("Tutto il team, {b} (1)"));
    h.sees("Dal secondo server");
    h.shot("tre-server");
    h.write("Messaggio", "Ti leggo");
    h.click("Invia");
    let (got, anna) = rt.block_on(hear(&mut there, |t| match t {
        Tell::Said { said: Said { body: Body::Text { text, .. }, from, .. }, .. } => Some((text, from.tag)),
        _ => None,
    }));
    assert_eq!(got, "Ti leggo");
    // Agli altri server non arriva niente.
    h.click(&format!("Tutto il team, {a}"));
    h.gone("Dal secondo server");

    // Cade il terzo: gli altri due vanno avanti.
    third.server.shutdown_background();
    h.click("Team");
    h.sees(&format!("{c} (non collegato)"));
    assert!(!h.has(&format!("{a} (non collegato)")) && !h.has(&format!("{b} (non collegato)")));
    h.shot("server-caduto");
    rt.block_on(write(&mut there, "x2", "Noi ci siamo"));
    rt.block_on(write(&mut bruno, "x3", "Anche noi"));
    h.click("Chat (2)");
    h.sees("Anche noi");
    h.click(&format!("Tutto il team, {b} (1)"));
    h.sees("Noi ci siamo");

    // Una chiamata da un server che non si sta guardando.
    rt.block_on(say(&mut there, Ask::Call { title: "Di là".into(), only: vec![anna], meeting: None }));
    h.sees("Bruno Prova ti sta chiamando");
    h.click("Rispondi");
    h.sees("Audio acceso");
    h.click(&format!("Tutto il team, {a}"));
    h.sees("Audio acceso");
    // Una chiamata qui chiude quella di là, che non squilla di nuovo.
    h.click("Chiama");
    let alone = |t| if let Tell::Calls { calls } = t { (calls.first()?.people.len() == 1).then_some(()) } else { None };
    rt.block_on(hear(&mut there, alone));
    let call = rt.block_on(hear(&mut bruno, |t| match t {
        Tell::Calls { calls } => calls.first().map(|c| c.id),
        _ => None,
    }));

    assert!(!h.has("ti sta chiamando"));

    // Lo stesso account da un altro computer: un riquadro per ognuno, e il secondo entra muto.
    let mut twin = rt.block_on(join(&first, &fake, "anna", "altro"));
    rt.block_on(say(&mut twin, Ask::Join { share: call }));
    h.sees("Anna Prova · anna-portatile (muto)");
    h.sees("Audio acceso");
    h.click("Esci dalla chiamata");
    h.click("Team");
    h.click("Entra");
    h.sees("Audio spento");
    h.sees(NOTE);
    h.shot("due-dispositivi");
    h.click("Audio spento");
    h.sees("Audio acceso");
    h.gone(NOTE);
    h.click("Esci dalla chiamata");

    // I miei dispositivi: cambiare nome, scollegare quello perso.
    h.click("Impostazioni");
    h.click("I miei dispositivi");
    h.sees("anna-portatile");
    h.shot("dispositivi");
    h.click("Scollega");
    h.click("Sì, scollegalo");
    let cut = rt.block_on(hear(&mut twin, |t| if let Tell::Error { cut, .. } = t { Some(cut) } else { None }));
    assert!(cut);
    h.gone("anna-portatile");
    h.click("Cambia nome");
    h.click("Nome del dispositivo");
    h.press(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
    h.input("Fisso di casa");
    h.click("Salva");
    h.gone("Annulla");
    h.sees("Fisso di casa");

    // E se quello perso è questo, si torna all'accesso con un codice nuovo.
    let old = Prefs::load().sites().find(|s| s.server == first).unwrap().device.clone();
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 60;
    let mut twin = rt.block_on(join_with(&first, fake.login_at("anna", "app", since), "terzo"));
    rt.block_on(say(&mut twin, Ask::Inbox { keeps: false }));
    let me = rt.block_on(hear(&mut twin, |t| match t {
        Tell::Office { office } => office.devices.into_iter().find(|d| d.name == "Fisso di casa").map(|d| d.id),
        _ => None,
    }));
    rt.block_on(say(&mut twin, Ask::Unplug { device: me }));
    h.until("scollegato", |_| Prefs::load().sites().any(|s| s.server == first && s.fresh && !s.signed_in));
    assert_ne!(Prefs::load().sites().find(|s| s.server == first).unwrap().device, old);
    h.click("Team");
    h.sees("Accedi");
    h.shot("scollegato");
    h.click("Torna agli altri server");
    h.sees(&format!("{c} (non collegato)"));
    let _ = std::fs::remove_dir_all(dir);
}
