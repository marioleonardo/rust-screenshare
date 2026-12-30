//! L'interfaccia usata come farebbe una persona.

mod mano;

use mano::Hand;
use std::sync::{Mutex, MutexGuard};

/// Le preferenze stanno in una cartella sola: una prova alla volta, e ognuna parte da zero.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let home = std::env::temp_dir().join("proj-prove-ui");
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PROJ_HOME", home);
    one
}

fn app(wide: f32, high: f32) -> Hand {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut h = Hand::new(wide, high);
    let app = h.app.clone();
    h.with(|_, cx| app.update(cx, |a, _| a.port = port));
    // La prima volta si apre su "Team", per scegliere server e accesso.
    h.sees("Server del team");
    h.sees("Provider OIDC");
    h.sees("Client ID");
    h.shot("primo-avvio");
    h.click("Trasmetti");
    h
}

/// Avvia la schermata di prova, che c'è anche dove non esiste un monitor.
fn start(h: &mut Hand) {
    h.until("elenco sorgenti", |h| h.has("Cosa mostrare: ") && !h.has("Cerco gli schermi…"));
    if !h.has("Cosa mostrare: Schermata di prova") {
        let name = h.all().into_iter().find(|t| t.starts_with("Cosa mostrare: ")).unwrap();
        h.click(&name);
        h.click("Schermata di prova");
    }
    h.sees("Cosa mostrare: Schermata di prova");
    h.click("Inizia a trasmettere");
    h.sees("In onda, non guarda ancora nessuno");
    h.sees("1280×720");
}

#[test]
fn scegli_modulo_e_trasmetti() {
    let _one = alone();
    let mut h = app(1000.0, 720.0);
    h.sees("Compressione: Riquadri, 20 fps");
    h.shot("home");
    h.click("Video fluido");
    h.click("Compressione: H.264, 30 fps");
    h.sees("Banda costante");
    h.shot("parametri");
    start(&mut h);
    h.shot("in-onda");
    h.click("Pausa");
    h.sees("chi guarda vede l'ultima immagine");
    h.click("Oscura");
    h.sees("chi guarda vede nero");
    h.click("Ferma");
    h.sees("Inizia a trasmettere");
}

#[test]
fn disegna_ritaglia_annulla() {
    let _one = alone();
    let mut h = app(1000.0, 720.0);
    start(&mut h);
    let can_undo = |h: &mut Hand| h.find("Annulla").unwrap().disabled() != Some(true);
    assert!(!can_undo(&mut h));
    h.click("Freccia");
    h.drag([250.0, 300.0], [450.0, 400.0]);
    h.until("disegno annullabile", can_undo);

    h.click("Testo");
    h.drag([350.0, 450.0], [350.0, 450.0]);
    h.input("Guarda qui");
    h.shot("testo");
    h.press("enter");
    h.shot("disegni");
    h.click("Annulla");
    h.click("Annulla");
    h.until("tutto annullato", |h| !can_undo(h));

    h.click("Ritaglia");
    h.drag([300.0, 330.0], [600.0, 480.0]);
    h.gone("1280×720");
    h.click("Schermo intero");
    h.sees("1280×720");
}

#[test]
fn guarda_con_link_e_scorciatoie() {
    let _one = alone();
    let mut caster = app(420.0, 760.0);
    start(&mut caster);
    caster.shot("stretta");
    caster.click("Copia link");
    let link = caster.copied();
    assert!(link.starts_with("http"), "{link}");

    let mut h = app(900.0, 640.0);
    h.click("Guarda");
    h.shot("guarda");
    h.write("Indirizzo o link", &link);
    assert!(h.find("PIN").is_none(), "il link contiene già il PIN");
    h.press("enter");
    h.sees("Riquadri · 1280×720");
    h.shot("spettatore");
    caster.sees("In onda, 1 persona guarda");

    let keys = if cfg!(target_os = "macos") { "cmd-shift" } else { "ctrl-shift" };
    caster.press(&format!("{keys}-p"));
    caster.sees("In pausa");
    caster.press(&format!("{keys}-x"));
    caster.sees("Inizia a trasmettere");
    h.sees("La trasmissione è finita.");
}

#[test]
fn cambia_una_scorciatoia() {
    let _one = alone();
    let mut h = app(900.0, 640.0);
    h.click("Impostazioni");
    h.click("Scorciatoie");
    h.shot("scorciatoie");
    h.click("Cambia");
    // Una lettera sola non va bene: scatterebbe scrivendo.
    h.press("k");
    h.sees("premi i tasti");
    h.press("f6");
    h.sees("F6");
    assert!(!h.has("premi i tasti"));
}
