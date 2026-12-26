//! L'interfaccia usata come farebbe una persona, senza aprire finestre.
//! Con SHOTS=<cartella> salva anche le schermate (serve Vulkan, anche software).

use eframe::egui::{self, accesskit::Role, Key, Modifiers, Vec2};
use egui_kittest::{
    kittest::{NodeT, Queryable},
    Harness,
};
use screenshare::ui::App;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// Le preferenze stanno in una cartella sola: una prova alla volta, e ognuna parte da zero.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let home = std::env::temp_dir().join("proj-prove-ui");
    let _ = std::fs::remove_dir_all(&home);
    std::env::set_var("PROJ_HOME", home);
    one
}

fn app(size: [f32; 2], theme: egui::Theme) -> Harness<'static, App> {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut b = Harness::builder().with_size(Vec2::from(size)).with_theme(theme).with_max_steps(8);
    if std::env::var_os("SHOTS").is_some() {
        b = b.wgpu();
    }
    let mut h = b.build_eframe(move |cc| {
        cc.egui_ctx.set_theme(theme);
        let mut a = App::new(cc);
        a.port = port;
        a
    });
    // La prima volta si apre su "Team", per scegliere server e accesso.
    sees(&mut h, "Server del team");
    sees(&mut h, "Provider OIDC");
    sees(&mut h, "Client ID");
    shot(&mut h, "primo-avvio");
    click(&mut h, "Trasmetti");
    h
}

fn until(h: &mut Harness<'_, App>, what: &str, f: impl Fn(&Harness<'_, App>) -> bool) {
    // I computer della CI possono essere molto lenti.
    let end = std::time::Instant::now() + Duration::from_secs(40);
    while std::time::Instant::now() < end {
        h.run_ok();
        if f(h) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let all = h.query_all_by_label_contains("").filter_map(|n| n.accesskit_node().label().or(n.value()));
    panic!("mai visto: {what}. C'era: {}", all.collect::<Vec<_>>().join(" | "));
}

fn sees(h: &mut Harness<'_, App>, text: &str) {
    until(h, text, |h| h.query_all_by_label_contains(text).next().is_some());
}

fn click(h: &mut Harness<'_, App>, label: &str) {
    sees(h, label);
    h.get_all_by_label(label).next().unwrap().click();
    h.run_ok();
}

fn shot(h: &mut Harness<'_, App>, name: &str) {
    if let Some(dir) = std::env::var_os("SHOTS") {
        h.run_ok();
        h.render().unwrap().save(std::path::Path::new(&dir).join(format!("app-{name}.png"))).unwrap();
    }
}

/// Avvia la schermata di prova, che c'è anche dove non esiste un monitor.
fn start(h: &mut Harness<'_, App>) {
    until(h, "elenco sorgenti", |h| {
        h.query_by_label("Cerco gli schermi…").is_none() || h.query_by_value("Schermata di prova").is_some()
    });
    for _ in 0..10 {
        if h.query_by_value("Schermata di prova").is_some() {
            break;
        }
        h.get_all_by_role(Role::ComboBox).next().unwrap().click();
        // Senza mouse: in un elenco lungo sta in fondo, e il clic cadrebbe su quello che c'è sotto.
        sees(h, "Schermata di prova");
        h.get_all_by_label("Schermata di prova").next().unwrap().click_accesskit();
        h.run_ok();
    }
    let chosen = h.get_all_by_role(Role::ComboBox).next().unwrap().value();
    assert_eq!(chosen.as_deref(), Some("Schermata di prova"));
    click(h, "Inizia a trasmettere");
    sees(h, "In onda, non guarda ancora nessuno");
    sees(h, "1280×720");
}

#[test]
fn scegli_modulo_e_trasmetti() {
    let _one = alone();
    let mut h = app([1000.0, 720.0], egui::Theme::Light);
    sees(&mut h, "Compressione: Riquadri, 20 fps");
    shot(&mut h, "home");
    click(&mut h, "Video fluido");
    click(&mut h, "Compressione: H.264, 30 fps");
    sees(&mut h, "Banda costante");
    shot(&mut h, "parametri");
    start(&mut h);
    shot(&mut h, "in-onda");
    click(&mut h, "Pausa");
    sees(&mut h, "chi guarda vede l'ultima immagine");
    click(&mut h, "Oscura");
    sees(&mut h, "chi guarda vede nero");
    click(&mut h, "Ferma");
    sees(&mut h, "Inizia a trasmettere");
}

#[test]
fn disegna_ritaglia_annulla() {
    let _one = alone();
    let mut h = app([1000.0, 720.0], egui::Theme::Dark);
    start(&mut h);
    let drag = |h: &mut Harness<'_, App>, a: [f32; 2], b: [f32; 2]| {
        h.hover_at(a.into());
        h.run_ok();
        h.drag_at(a.into());
        h.run_ok();
        h.hover_at([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0].into());
        h.run_ok();
        h.hover_at(b.into());
        h.run_ok();
        h.drop_at(b.into());
        h.run_ok();
    };
    let can_undo = |h: &Harness<'_, App>| !h.get_by_label("Annulla").accesskit_node().is_disabled();
    assert!(!can_undo(&h));
    click(&mut h, "Freccia");
    drag(&mut h, [150.0, 300.0], [350.0, 400.0]);
    until(&mut h, "disegno annullabile", can_undo);

    click(&mut h, "Testo");
    h.hover_at([350.0, 450.0].into());
    h.run_ok();
    h.drag_at([350.0, 450.0].into());
    h.drop_at([350.0, 450.0].into());
    h.run_ok();
    h.run_ok();
    h.event(egui::Event::Text("Guarda qui".into()));
    h.run_ok();
    shot(&mut h, "testo");
    h.key_press(Key::Enter);
    h.run_ok();
    shot(&mut h, "disegni");
    click(&mut h, "Annulla");
    click(&mut h, "Annulla");
    until(&mut h, "tutto annullato", |h| !can_undo(h));

    click(&mut h, "Ritaglia");
    drag(&mut h, [200.0, 330.0], [500.0, 480.0]);
    until(&mut h, "immagine ritagliata", |h| h.query_by_label("1280×720").is_none());
    click(&mut h, "Schermo intero");
    sees(&mut h, "1280×720");
}

#[test]
fn guarda_con_link_e_scorciatoie() {
    let _one = alone();
    let mut caster = app([420.0, 760.0], egui::Theme::Light);
    start(&mut caster);
    shot(&mut caster, "stretta");
    click(&mut caster, "Copia link");
    let link = caster.output().platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(t) => Some(t.clone()),
        _ => None,
    });
    // Il comando dura un solo frame: se è già passato si ricostruisce dai dati mostrati.
    let link = link.unwrap_or_else(|| {
        let port = caster.state().port;
        let pin = caster
            .query_all_by_role(Role::Label)
            .filter_map(|n| n.value())
            .find(|v| v.len() == 6 && v.parse::<u32>().is_ok());
        relay::client::page_url(&format!("127.0.0.1:{port}"), "schermo", &pin.expect("PIN visibile"))
    });

    let mut h = app([900.0, 640.0], egui::Theme::Dark);
    click(&mut h, "Guarda");
    shot(&mut h, "guarda");
    h.get_by_label("Indirizzo o link").focus();
    h.run_ok();
    h.event(egui::Event::Text(link));
    h.run_ok();
    assert!(h.query_by_label("PIN").is_none(), "il link contiene già il PIN");
    h.key_press(Key::Enter);
    h.run_ok();
    sees(&mut h, "Riquadri · 1280×720");
    shot(&mut h, "spettatore");
    sees(&mut caster, "In onda, 1 persona guarda");

    let keys = Modifiers::COMMAND | Modifiers::SHIFT;
    caster.key_press_modifiers(keys, Key::P);
    sees(&mut caster, "In pausa");
    caster.key_press_modifiers(keys, Key::X);
    sees(&mut caster, "Inizia a trasmettere");
    sees(&mut h, "La trasmissione è finita.");
}

#[test]
fn cambia_una_scorciatoia() {
    let _one = alone();
    let mut h = app([900.0, 640.0], egui::Theme::Dark);
    click(&mut h, "Impostazioni");
    click(&mut h, "Scorciatoie");
    shot(&mut h, "scorciatoie");
    click(&mut h, "Cambia");
    // Una lettera sola non va bene: scatterebbe scrivendo.
    h.key_press(Key::K);
    h.run_ok();
    sees(&mut h, "premi i tasti");
    h.key_press(Key::F6);
    h.run_ok();
    sees(&mut h, "F6");
    assert!(h.query_by_label_contains("premi i tasti").is_none());
}
