//! L'agente: resta in attesa con una sola connessione e apre la finestra quando qualcuno trasmette.
//! Non carica interfaccia, codec né audio.

use crate::chat;
use crate::login::{Prefs, Site};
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
        Phase::Login | Phase::Cut(_) => "Serve rifare l'accesso".into(),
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

/// Un server seguito, con quello che si è già detto di lui. Se cade, gli altri non se ne accorgono.
struct Post {
    site: Site,
    lobby: Lobby,
    seen: HashSet<String>,
    rung: HashSet<u32>,
}

impl Post {
    fn stuck(&self) -> bool {
        matches!(self.lobby.state().phase, Phase::Login | Phase::Denied(_) | Phase::Cut(_))
    }

    /// Scollegato da un altro dispositivo: l'accesso si dimentica anche a finestra chiusa.
    fn unplugged(&self) {
        let mut p = Prefs::load();
        if let Some(s) = p.site_mut(&self.site.server).filter(|s| s.device == self.site.device) {
            crate::login::sign_out(&self.site.server);
            s.unplugged();
            let _ = p.save();
        }
    }
}

/// Tiene i collegamenti ancora buoni, chiude gli altri, apre quelli nuovi.
fn follow(posts: &mut Vec<Post>, tx: &Sender<Event>) {
    let p = Prefs::load();
    let on: Vec<&Site> = p.sites().filter(|s| s.signed_in && !s.server.is_empty()).collect();
    let same = |a: &Site, b: &Site| (&a.server, &a.device) == (&b.server, &b.device);
    posts.retain(|x| !x.stuck() && on.iter().any(|s| same(s, &x.site)));
    for s in on {
        if !posts.iter().any(|x| same(&x.site, s)) {
            let tx = tx.clone();
            let news = Arc::new(move || drop(tx.send(Event::News)));
            let lobby = Lobby::start(s.server.clone(), s.device.clone(), Kind::Agent, news);
            posts.push(Post { site: s.clone(), lobby, seen: HashSet::new(), rung: HashSet::new() });
        }
    }
}

fn summary(posts: &[Post]) -> String {
    match posts {
        [] => "Accesso non fatto".into(),
        [one] => {
            let s = one.lobby.state();
            describe(&s.phase, &s.team)
        }
        all => {
            let on = all.iter().filter(|p| p.lobby.state().phase == Phase::Online).count();
            format!("Collegato a {on} server su {}", all.len())
        }
    }
}

fn work(rx: Receiver<Event>, tx: Sender<Event>, show: impl Fn(&str, bool)) {
    let (mut quiet, mut told) = (chat::quiet(), HashSet::new());
    let mut child: Option<Child> = None;
    let mut read = changed();
    let mut posts = Vec::new();
    follow(&mut posts, &tx);
    loop {
        show(&summary(&posts), quiet);
        // Dorme finché non arriva qualcosa; ogni tanto guarda se dalla finestra si è entrati o usciti.
        let stuck = posts.is_empty() || posts.iter().any(Post::stuck);
        let first = match rx.recv_timeout(Duration::from_secs(if stuck { 5 } else { 20 })) {
            Ok(e) => Some(e),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let seen = |posts: &[Post]| posts.iter().flat_map(|p| p.seen.clone()).collect::<HashSet<_>>();
        for e in first.into_iter().chain(rx.try_iter().collect::<Vec<_>>()) {
            match e {
                Event::News => {}
                Event::Open => drop(window(&[], &seen(&posts))),
                Event::Quiet => (quiet, _) = (!quiet, chat::set_quiet(!quiet)),
                Event::Quit => return,
            }
        }
        for p in posts.iter().filter(|p| matches!(p.lobby.state().phase, Phase::Cut(_))) {
            p.unplugged();
        }
        let now = changed();
        if now != read {
            read = now;
            follow(&mut posts, &tx);
        }
        let running = alive(&mut child);
        let (mut rooms, mut rings) = (Vec::new(), false);
        for p in &mut posts {
            let s = p.lobby.state();
            // Se c'è la finestra ci pensa lei.
            let mut notes = p.lobby.take_notes();
            notes.extend(chat::remind(&s.meetings, &mut told));
            if !notes.is_empty() && !s.window && !quiet {
                Prefs::load().hush(notes).into_iter().for_each(|(t, n)| chat::notify(t, n));
            }
            rings |= ringing(&s, &mut p.rung) && !s.window && !quiet;
            // Se la finestra si sta collegando, quello che è nuovo adesso lo troverà lei.
            if (s.shares.is_empty() && p.seen.is_empty()) || (running && !s.window) {
                continue;
            }
            // Preferenze rilette solo quando servono: la finestra può averle cambiate.
            rooms.extend(choose(&s, &Prefs::load(), quiet, &mut p.seen));
        }
        if !running && (rings || !rooms.is_empty()) {
            child = window(&rooms, &seen(&posts));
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
