//! L'agente: resta in attesa con una sola connessione e apre la finestra quando qualcuno trasmette.
//! Non carica interfaccia, codec né audio.

use crate::chat;
use crate::login::Prefs;
use crate::team::{Lobby, Phase, State};
use std::collections::HashSet;
use std::process::{Child, Command};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use video::team::Kind;

pub const FLAG: &str = "--agente";
pub const WATCH: &str = "--guarda";
/// Schermi già proposti: la finestra nuova non deve riaprirli.
pub const SEEN: &str = "--visti";
const NAME: &str = "Rustrovo";

enum Event {
    News,
    Open,
    Quiet,
    Quit,
}

/// Quali schermi aprire adesso. Ognuno si propone una volta sola: chi lo chiude non se lo ritrova.
pub fn choose(s: &State, p: &Prefs, quiet: bool, seen: &mut HashSet<String>) -> Vec<String> {
    if !s.listed {
        return Vec::new();
    }
    seen.retain(|r| s.shares.iter().any(|x| x.room == *r));
    let mut found = Vec::new();
    for x in &s.shares {
        let mine = s.me.as_ref().is_some_and(|m| m.id == x.by.id);
        if seen.insert(x.room.clone()) && !mine && !quiet && !s.window && p.opens(&x.by.tag) {
            found.push(x.room.clone());
        }
    }
    found
}

/// Qualcuno mi sta chiamando adesso, e non lo sapevo.
fn ringing(s: &State, rung: &mut HashSet<u32>) -> bool {
    rung.retain(|r| s.calls.iter().any(|c| c.id == *r));
    let me = s.me.as_ref().map(|m| m.id);
    let new = |c: &&video::chat::Call| c.ring && Some(c.by.id) != me && !c.people.iter().any(|p| Some(p.person) == me);
    // Senza fermarsi alla prima: vanno segnate tutte.
    s.calls.iter().filter(new).filter(|c| rung.insert(c.id)).count() > 0
}

fn alive(child: &mut Option<Child>) -> bool {
    child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
}

fn window(rooms: &[String], seen: &HashSet<String>) -> Option<Child> {
    let mut c = Command::new(std::env::current_exe().ok()?);
    if !rooms.is_empty() {
        let old: Vec<&str> = seen.iter().filter(|s| !rooms.contains(s)).map(String::as_str).collect();
        c.args([WATCH, &rooms.join(","), SEEN, &old.join(",")]);
    }
    c.spawn().ok()
}

fn changed() -> Option<SystemTime> {
    std::fs::metadata(crate::login::folder().join("team.json")).ok()?.modified().ok()
}

fn describe(p: &Phase, team: &str) -> String {
    match p {
        Phase::Online if team.is_empty() => "Collegato".into(),
        Phase::Online => format!("Collegato a {team}"),
        Phase::Connecting => "Collegamento…".into(),
        Phase::Offline(_) => "Non collegato, riprovo".into(),
        Phase::Login => "Serve rifare l'accesso".into(),
        Phase::Denied(m) => format!("Accesso negato: {m}"),
    }
}

/// Una sola copia per persona; torna quando si sceglie "Esci".
pub fn run() -> Result<(), String> {
    let _ = std::fs::create_dir_all(crate::login::folder());
    let path = crate::login::folder().join("agente.lock");
    let one = std::fs::File::options().create(true).truncate(false).write(true).open(path);
    let one = one.map_err(|e| e.to_string())?;
    if one.try_lock().is_err() {
        return Ok(());
    }
    let (tx, rx) = channel();
    tray::run(tx.clone(), move |show| work(rx, tx, show));
    Ok(())
}

fn work(rx: Receiver<Event>, tx: Sender<Event>, show: impl Fn(&str, bool)) {
    let (mut quiet, mut seen) = (chat::quiet(), HashSet::new());
    let (mut rung, mut told) = (HashSet::new(), HashSet::new());
    let mut child: Option<Child> = None;
    loop {
        let mut read = changed();
        let prefs = Prefs::load();
        let lobby = (prefs.signed_in && !prefs.server.is_empty()).then(|| {
            let tx = tx.clone();
            Lobby::start(
                prefs.server.clone(),
                prefs.device.clone(),
                Kind::Agent,
                Arc::new(move || drop(tx.send(Event::News))),
            )
        });
        show(if lobby.is_some() { "Collegamento…" } else { "Accesso non fatto" }, quiet);
        loop {
            // Dorme finché non arriva qualcosa; ogni tanto guarda se dalla finestra si è entrati o usciti.
            let stuck = lobby.as_ref().is_none_or(|l| matches!(l.state().phase, Phase::Login | Phase::Denied(_)));
            let e = rx.recv_timeout(Duration::from_secs(if stuck { 5 } else { 20 }));
            let now = changed();
            if now != read && matches!(e, Ok(Event::News) | Err(RecvTimeoutError::Timeout)) {
                read = now;
                let p = Prefs::load();
                if stuck || (p.signed_in, &p.server, &p.device) != (prefs.signed_in, &prefs.server, &prefs.device) {
                    break;
                }
            }
            match e {
                Ok(Event::News) => {}
                Ok(Event::Open) => drop(window(&[], &seen)),
                Ok(Event::Quiet) => (quiet, _) = (!quiet, chat::set_quiet(!quiet)),
                Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            while let Ok(e) = rx.try_recv() {
                match e {
                    Event::News => {}
                    Event::Open => drop(window(&[], &seen)),
                    Event::Quiet => (quiet, _) = (!quiet, chat::set_quiet(!quiet)),
                    Event::Quit => return,
                }
            }
            let Some(l) = &lobby else { continue };
            let s = l.state();
            show(&describe(&s.phase, &s.team), quiet);
            // Se c'è la finestra ci pensa lei.
            let mut notes = l.take_notes();
            notes.extend(chat::remind(&s.meetings, &mut told));
            if !s.window && !quiet {
                Prefs::load().hush(notes).into_iter().for_each(|(t, n)| chat::notify(t, n));
            }
            if ringing(&s, &mut rung) && !s.window && !quiet && !alive(&mut child) {
                child = window(&[], &seen);
                continue;
            }
            if s.shares.is_empty() && seen.is_empty() {
                continue;
            }
            // Preferenze rilette solo quando servono: la finestra può averle cambiate.
            let running = alive(&mut child);
            if running && !s.window {
                // La finestra si sta collegando: quello che è nuovo adesso lo troverà lei.
                continue;
            }
            let rooms = choose(&s, &Prefs::load(), quiet, &mut seen);
            if !rooms.is_empty() && !running {
                child = window(&rooms, &seen);
            }
        }
    }
}

/// Avvio insieme al computer.
pub fn autostart() -> Option<auto_launch::AutoLaunch> {
    let exe = std::env::current_exe().ok()?;
    let mut b = auto_launch::AutoLaunchBuilder::new();
    b.set_app_name("condivisione-schermo").set_app_path(exe.to_str()?).set_args(&[FLAG]);
    b.build().ok()
}

/// Fa partire l'agente adesso, senza aspettare il prossimo avvio.
pub fn spawn() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).arg(FLAG).spawn();
    }
}

fn icon() -> Vec<u8> {
    // Uno schermo con un punto acceso, disegnato qui per non portarsi dietro immagini.
    let mut v = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32i32 {
        for x in 0..32i32 {
            let screen = (2..30).contains(&x) && (5..23).contains(&y);
            let edge = screen && !((4..28).contains(&x) && (7..21).contains(&y));
            let foot = (10..22).contains(&x) && (25..28).contains(&y);
            let dot = (x - 16).pow(2) + (y - 14).pow(2) <= 14;
            v.extend_from_slice(match (edge || foot, dot) {
                (true, _) => &[127, 176, 255, 255],
                (_, true) => &[255, 90, 80, 255],
                _ => &[0, 0, 0, 0],
            });
        }
    }
    v
}

#[cfg(target_os = "linux")]
mod tray {
    use super::*;
    use ksni::blocking::TrayMethods;
    use ksni::menu::{CheckmarkItem, StandardItem};
    use ksni::MenuItem;

    struct Tray {
        tx: Sender<Event>,
        text: String,
        quiet: bool,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "condivisione-schermo".into()
        }

        fn title(&self) -> String {
            NAME.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let data = icon().chunks(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
            vec![ksni::Icon { width: 32, height: 32, data }]
        }

        fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
            let _ = self.tx.send(Event::Open);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let item = |label: &str, e: fn() -> Event| -> MenuItem<Self> {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |t: &mut Self, _| drop(t.tx.send(e()))),
                    ..Default::default()
                }
                .into()
            };
            vec![
                StandardItem { label: self.text.clone(), enabled: false, ..Default::default() }.into(),
                item("Apri", || Event::Open),
                CheckmarkItem {
                    label: "Non disturbare".into(),
                    checked: self.quiet,
                    activate: Box::new(|t: &mut Self, _| drop(t.tx.send(Event::Quiet))),
                    ..Default::default()
                }
                .into(),
                item("Esci", || Event::Quit),
            ]
        }
    }

    /// Dove il vassoio non c'è (o non c'è D-Bus) l'agente lavora lo stesso.
    pub fn run(tx: Sender<Event>, work: impl FnOnce(Box<dyn Fn(&str, bool)>)) {
        let t = Tray { tx, text: "Collegamento…".into(), quiet: false };
        let handle = t.spawn().ok();
        work(Box::new(move |text, quiet| {
            if let Some(h) = &handle {
                let text = text.to_string();
                h.update(|t| (t.text, t.quiet) = (text, quiet));
            }
        }));
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod tray {
    use super::*;
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
    use winit::application::ApplicationHandler;
    use winit::event::{StartCause, WindowEvent};
    use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
    use winit::window::WindowId;

    enum Ui {
        Show(String, bool),
        Done,
    }

    struct Tray {
        tx: Sender<Event>,
        parts: Option<(TrayIcon, MenuItem, CheckMenuItem)>,
    }

    impl ApplicationHandler<Ui> for Tray {
        fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
            // Su macOS l'icona si può creare solo con il ciclo già avviato.
            if cause != StartCause::Init {
                return;
            }
            let (status, open, quit) = (
                MenuItem::new("Collegamento…", false, None),
                MenuItem::new("Apri", true, None),
                MenuItem::new("Esci", true, None),
            );
            let quiet = CheckMenuItem::new("Non disturbare", true, false, None);
            let menu = Menu::new();
            let _ = menu.append_items(&[&status, &open, &quiet, &quit]);
            let (tx, o, n, q) = (self.tx.clone(), open.id().clone(), quiet.id().clone(), quit.id().clone());
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
                let event = [(&o, Event::Open), (&n, Event::Quiet), (&q, Event::Quit)];
                if let Some((_, e)) = event.into_iter().find(|(id, _)| **id == e.id) {
                    let _ = tx.send(e);
                }
            })));
            let icon = Icon::from_rgba(icon(), 32, 32).expect("icona");
            let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip(NAME).with_icon(icon).build();
            self.parts = tray.ok().map(|t| (t, status, quiet));
        }

        fn resumed(&mut self, _: &ActiveEventLoop) {}

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

        fn user_event(&mut self, l: &ActiveEventLoop, e: Ui) {
            match (e, &self.parts) {
                (Ui::Show(text, on), Some((_, status, quiet))) => {
                    status.set_text(text);
                    quiet.set_checked(on);
                }
                (Ui::Done, _) => l.exit(),
                _ => {}
            }
        }
    }

    pub fn run(tx: Sender<Event>, work: impl FnOnce(Box<dyn Fn(&str, bool)>) + Send + 'static) {
        let mut b = EventLoop::<Ui>::with_user_event();
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            b.with_activation_policy(ActivationPolicy::Accessory);
        }
        let Ok(events) = b.build() else { return work(Box::new(|_, _| {})) };
        events.set_control_flow(ControlFlow::Wait);
        let (show, done) = (events.create_proxy(), events.create_proxy());
        std::thread::spawn(move || {
            work(Box::new(move |t, q| drop(show.send_event(Ui::Show(t.into(), q)))));
            let _ = done.send_event(Ui::Done);
        });
        let _ = events.run_app(&mut Tray { tx, parts: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::login::Auto;
    use video::team::{Person, Share};

    fn person(id: u32) -> Person {
        Person { id, tag: format!("t{id}"), name: "x".into() }
    }

    fn share(id: u32, by: u32) -> Share {
        Share {
            id,
            by: person(by),
            title: String::new(),
            room: format!("r{id}"),
            pin: String::new(),
            guests: vec![],
            control: Vec::new(),
        }
    }

    #[test]
    fn apre_una_volta_sola_e_solo_chi_deve() {
        let mut s = State { listed: true, me: Some(person(1)), shares: vec![share(1, 1)], ..State::default() };
        let (mut p, mut seen) = (Prefs::default(), HashSet::new());
        assert_eq!(choose(&s, &p, false, &mut seen), [""; 0], "il mio schermo no");
        s.shares.push(share(2, 2));
        assert_eq!(choose(&s, &p, false, &mut seen), ["r2"]);
        assert_eq!(choose(&s, &p, false, &mut seen), [""; 0], "già aperto");
        s.shares = vec![share(3, 2)];
        assert_eq!(choose(&s, &p, true, &mut seen), [""; 0], "non disturbare");
        assert_eq!(choose(&s, &p, false, &mut seen), [""; 0], "non riapre dopo");
        s.window = true;
        s.shares = vec![share(4, 2)];
        assert_eq!(choose(&s, &p, false, &mut seen), [""; 0], "ci pensa la finestra");
        s.window = false;
        p.auto = Auto::Favorites;
        s.shares = vec![share(5, 2), share(6, 3)];
        p.favorites = vec!["t3".into()];
        assert_eq!(choose(&s, &p, false, &mut seen), ["r6"]);
        p.auto = Auto::Everyone;
        s.shares = vec![share(8, 2), share(9, 3)];
        assert_eq!(choose(&s, &p, false, &mut seen), ["r8", "r9"], "insieme, tutti e due");
        p.auto = Auto::Never;
        s.shares = vec![share(7, 3)];
        assert_eq!(choose(&s, &p, false, &mut seen), [""; 0]);
    }
}
