//! Interfaccia dell'app desktop.

mod abroad;
mod agenda;
mod cast;
mod home;
mod jump;
pub mod kit;
mod later;
mod nav;
mod people;
mod picture;
mod record;
mod room;
mod saved;
mod setup;
mod shelf;
mod shortcuts;
mod stage;
mod talk;
mod team;
mod together;
mod wall;
mod watch;

// GPUI ha un suo `test`: qui serve quello di sempre.
#[cfg(test)]
use core::prelude::v1::test;

use crate::caster::{self, Caster};
use crate::login::Prefs;
use crate::receiver::Receiver;
use crate::source::{self, Choice};
use crate::team::Lobby;
use crate::Notify;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::prelude::*;
use gpui_kit::{base::ObservedTextElement, base::TestSupportExt, base::TestTextExt, App as Gpui, *};
use kit::{say, Cx};
use picture::Picture;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};
use video::look::Tab;
use video::Frame;

pub use saved::Settings;
pub use shortcuts::Action;

enum Page {
    Home,
    Cast(Box<cast::View>),
    Watch(Box<watch::View>),
}

/// Nome interno e nome da mostrare.
type Cameras = Vec<(String, String)>;

/// Sveglia l'interfaccia da qualunque thread.
#[derive(Clone, Default)]
struct Waker {
    bell: Arc<tokio::sync::Notify>,
    /// Quando si è mosso il mouse sulla finestra, e quando è partita l'ultima sveglia calma.
    moved: Arc<AtomicU64>,
    calm: Arc<AtomicU64>,
}

impl Waker {
    fn all(&self) -> Notify {
        let bell = self.bell.clone();
        Arc::new(move || bell.notify_one())
    }

    /// Per chi trasmette: l'anteprima è fluida solo mentre si usa la finestra. Altrimenti, trasmettendo
    /// lo schermo intero, riprenderebbe se stessa senza sosta.
    fn calm(&self) -> Notify {
        let w = self.clone();
        Arc::new(move || {
            let now = crate::now_ms();
            if now < w.moved.load(Relaxed) + 2000 || now >= w.calm.load(Relaxed) + 700 {
                w.calm.store(now, Relaxed);
                w.bell.notify_one();
            }
        })
    }
}

pub struct App {
    settings: Settings,
    kept: Settings,
    page: Page,
    tab: Tab,
    notice: Option<String>,
    choices: Vec<Choice>,
    choice: usize,
    cameras: Cameras,
    scan: Option<mpsc::Receiver<(Vec<Choice>, Cameras)>>,
    ffmpeg: Arc<OnceLock<Vec<&'static str>>>,
    pin: String,
    key: String,
    keep_key: bool,
    watch_pin: String,
    editing: Option<Action>,
    squad: team::Squad,
    wall: wall::Wall,
    record: record::Panel,
    together: together::Together,
    /// Schermi annunciati e non ancora aperti.
    offers: Vec<room::Offer>,
    /// Si deve trasmettere come l'ultima volta, appena si può.
    recast: Option<Instant>,
    talk: talk::Talk,
    /// Le chat com'erano negli altri server, per ritrovarle tornandoci.
    talks: std::collections::HashMap<String, talk::Talk>,
    agenda: agenda::Agenda,
    stage: stage::Stage,
    setup: setup::Setup,
    jump: jump::Jump,
    fields: kit::Fields,
    /// Il riquadro aperto, e in che finestra.
    open: Option<(WindowId, String)>,
    /// Chi riceve i tasti quando non si sta scrivendo.
    focus: FocusHandle,
    waker: Waker,
    /// Fra quanto ridisegnare anche se non succede niente.
    again: Option<Duration>,
    timer: Option<Task<()>>,
    main: AnyWindowHandle,
    /// La finestra con gli schermi degli altri, mentre si trasmette.
    side: Option<AnyWindowHandle>,
    opening: bool,
    _life: Vec<Subscription>,
    /// Porta del relay in rete locale.
    pub port: u16,
}

impl App {
    pub fn new(w: &mut Window, cx: &mut Cx) -> Self {
        let waker = Waker::default();
        let ffmpeg = Arc::new(OnceLock::new());
        let (found, wake) = (ffmpeg.clone(), waker.all());
        std::thread::spawn(move || {
            let _ = found.set(video::ffmpeg_encoders().to_vec());
            wake();
        });
        let prefs = Prefs::load();
        kit::dress(&prefs.look, w, cx);
        let bell = waker.bell.clone();
        cx.spawn_in(w, async move |app, cx| loop {
            // Ogni tanto si guarda anche se non succede niente: per avvisare delle riunioni.
            let pause =
                app.update(cx, |a, _| if a.squad.asking() || a.recast.is_some() { 1 } else { 20 }).unwrap_or(20);
            let timer = cx.background_executor().timer(Duration::from_secs(pause));
            futures_util::future::select(Box::pin(bell.notified()), timer).await;
            let alive = app.update_in(cx, |a, w, cx| {
                a.tick(w, cx);
                cx.notify();
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        let app = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |e, w, cx| {
            let used = app.update(cx, |a, cx| {
                let used = a.pressed(&e.keystroke, w, cx);
                if used {
                    cx.notify();
                }
                used
            });
            if used.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let life = vec![
            keys,
            cx.observe_window_appearance(w, |a, w, cx| kit::dress(&a.squad.prefs.look, w, cx)),
            cx.observe_window_activation(w, |_, _, cx| cx.notify()),
            cx.on_app_quit(|a, _| {
                a.settings.save();
                std::future::ready(())
            }),
        ];
        let settings = Settings::load();
        let mut app = App {
            kept: settings.clone(),
            settings,
            page: Page::Home,
            tab: if prefs.site.signed_in || prefs.site.server.is_empty() { Tab::Team } else { Tab::Cast },
            notice: None,
            choices: Vec::new(),
            choice: 0,
            cameras: Vec::new(),
            scan: None,
            ffmpeg,
            pin: format!("{:06}", rand::random_range(0..1_000_000)),
            key: String::new(),
            keep_key: false,
            watch_pin: String::new(),
            editing: None,
            squad: team::Squad::new(prefs, waker.all()),
            wall: Default::default(),
            record: Default::default(),
            together: Default::default(),
            offers: Vec::new(),
            recast: None,
            talk: Default::default(),
            talks: Default::default(),
            agenda: Default::default(),
            stage: Default::default(),
            setup: Default::default(),
            jump: Default::default(),
            fields: Default::default(),
            open: None,
            focus: cx.focus_handle(),
            waker,
            again: None,
            timer: None,
            main: w.window_handle(),
            side: None,
            opening: false,
            _life: life,
            port: caster::PORT,
        };
        app.focus.focus(w, cx);
        app.rescan();
        app
    }

    /// Avviata dall'agente per guardare uno schermo del team.
    pub fn watch_team(&mut self, rooms: Vec<String>, seen: Vec<String>) {
        self.squad.open(rooms, seen);
    }

    /// Avviata da «Trasmetti» nell'icona.
    pub fn cast_again(&mut self) {
        self.tab = Tab::Cast;
        self.recast = self.settings.last.is_some().then(Instant::now);
        // Senza aspettare il prossimo giro, che può essere tra venti secondi.
        self.waker.all()();
    }

    /// Stesso schermo e stesse persone dell'ultima volta. Se qualcosa manca si sceglie a mano.
    fn recast(&mut self) {
        let (Some(since), Some(last)) = (self.recast, self.settings.last.clone()) else { return };
        if self.squad.prefs.sites().any(|s| s.server == last.server) {
            self.go_to(&last.server);
        }
        let s = self.with(|l| l.state()).unwrap_or_default();
        let room = last.room.as_ref().is_none_or(|r| s.office.groups.iter().any(|g| g.id == *r));
        // La trasmissione di prima può essere ancora in chiusura: chiedere adesso andrebbe perso.
        let free = matches!(self.page, Page::Home);
        // Se quello schermo è già in elenco non serve aspettare la nuova ricerca, che su certi computer è lenta.
        let found = self.scan.is_none() || self.choices.iter().any(|c| c.label == last.screen);
        let ready = free && found && self.squad.online() && s.listed && room;
        if !ready && since.elapsed() < Duration::from_secs(15) {
            return;
        }
        self.recast = None;
        let screen = self.choices.iter().position(|c| c.label == last.screen);
        let why = match screen {
            _ if self.squad.prefs.site.server != last.server || !self.squad.online() => "Non sei collegato al server.",
            _ if !room => "La room dell'ultima volta non c'è più.",
            None => "Lo schermo dell'ultima volta non c'è.",
            Some(at) => {
                (self.choice, self.settings.team) = (at, true);
                (self.squad.room, self.squad.only) = (last.room, last.only);
                return self.start_cast();
            }
        };
        self.notice = Some(format!("{why} Scegli tu cosa mostrare e a chi."));
    }

    /// Il team, se si è entrati.
    fn with<T>(&self, f: impl FnOnce(&Lobby) -> T) -> Option<T> {
        self.squad.lobby.as_deref().map(f)
    }

    /// Il server in cui si è in chiamata; se no, quello che si sta guardando.
    fn live<T>(&self, f: impl FnOnce(&Lobby) -> T) -> Option<T> {
        self.squad.live().as_deref().map(f)
    }

    /// Il server a cui appartiene uno schermo o una chiamata.
    fn at<T>(&self, share: u32, f: impl FnOnce(&Lobby) -> T) -> Option<T> {
        self.squad.at(share).as_deref().map(f)
    }

    /// Guarda un altro server. Quelli lasciati restano collegati, e le chiamate continuano.
    fn go_to(&mut self, server: &str) {
        let old = self.squad.prefs.site.server.clone();
        if old == server {
            return;
        }
        self.squad.prefs.pick(server);
        self.squad.save();
        self.moved(old);
    }

    /// Dopo aver cambiato server: ognuno ha le sue chat, il resto riparte da capo.
    fn moved(&mut self, old: String) {
        self.squad.connect();
        self.talk.pause();
        let new = self.talks.remove(&self.squad.prefs.site.server).unwrap_or_default();
        let old_talk = std::mem::replace(&mut self.talk, new);
        self.talk.side = old_talk.side;
        self.talks.insert(old, old_talk);
        (self.agenda, self.squad.error) = (Default::default(), None);
        self.setup.other_server();
        self.fields = Default::default();
    }

    /// Ridisegna tra poco: qualcosa cambia col passare del tempo.
    fn later(&mut self, ms: u64) {
        let d = Duration::from_millis(ms);
        self.again = Some(self.again.map_or(d, |a| a.min(d)));
    }

    /// Cerca monitor e finestre senza bloccare l'interfaccia.
    fn rescan(&mut self) {
        let (tx, rx) = mpsc::channel();
        let wake = self.waker.all();
        std::thread::spawn(move || {
            let found = std::panic::catch_unwind(|| (source::list(), crate::camera::list())).unwrap_or_default();
            let _ = tx.send(found);
            wake();
        });
        self.scan = Some(rx);
    }

    fn collect_scan(&mut self) {
        let Some((found, cameras)) = self.scan.as_ref().and_then(|r| r.try_recv().ok()) else { return };
        let old = self.choices.get(self.choice).map(|c| c.target);
        self.choice = found.iter().position(|c| Some(c.target) == old).unwrap_or(0);
        (self.choices, self.cameras) = (found, cameras);
        self.scan = None;
    }

    /// La mia trasmissione nel team, se c'è.
    fn sharing(&self) -> Option<u32> {
        match &self.page {
            Page::Cast(v) => v.team,
            _ => None,
        }
    }

    /// Torna alla pagina iniziale, con un eventuale messaggio.
    fn home(&mut self, notice: Option<String>, w: &mut Window, cx: &mut Cx) {
        let share = self.sharing();
        self.squad.stopped(share);
        match std::mem::replace(&mut self.page, Page::Home) {
            Page::Home => {}
            Page::Cast(mut v) => v.picture.clear(w, cx),
            Page::Watch(mut v) => {
                v.picture.clear(w, cx);
                if v.full && w.is_fullscreen() {
                    w.toggle_fullscreen();
                }
            }
        }
        self.notice = notice;
        self.focus.focus(w, cx);
        self.rescan();
    }

    fn start_cast(&mut self) {
        let Some(choice) = self.choices.get(self.choice) else { return };
        if self.to_team() {
            self.notice = None;
            if self.live(|l| l.calling()) != Some(true) {
                self.settings.last = Some(saved::Last {
                    screen: choice.label.clone(),
                    server: self.squad.prefs.site.server.clone(),
                    room: self.squad.room.clone(),
                    only: self.squad.only.clone(),
                });
            }
            return self.squad.ask_share(choice);
        }
        let key = match self.server_key() {
            Ok(k) => k,
            Err(e) => return self.notice = Some(e),
        };
        let Some(choice) = self.choices.get(self.choice) else { return };
        let s = &self.settings;
        let remote = s.remote.then(|| s.server.trim().to_string());
        let room = if s.remote { s.room.trim() } else { caster::LAN_ROOM };
        let cfg = caster::Config {
            target: choice.target,
            params: s.params.clone(),
            room: room.into(),
            pin: self.pin.trim().into(),
            server: remote.clone(),
            key,
            port: self.port,
            sound: s.sound,
            camera: self.camera(),
        };
        let tailscale = if remote.is_none() { crate::direct::tailscale_ip() } else { None };
        let address = remote.unwrap_or_else(|| {
            let ip = local_ip_address::local_ip().map_or("127.0.0.1".into(), |i| i.to_string());
            if self.port == caster::PORT {
                ip
            } else {
                format!("{ip}:{}", self.port)
            }
        });
        let link = relay::client::page_url(&address, &cfg.room, &cfg.pin);
        let tailscale =
            tailscale.map(|ip| relay::client::page_url(&format!("{ip}:{}", self.port), &cfg.room, &cfg.pin));
        let caster = Caster::start(cfg.clone(), self.waker.calm());
        let view = cast::View::new(caster, cfg, address, link, tailscale, &self.settings.shortcuts);
        self.notice = None;
        self.page = Page::Cast(Box::new(view));
    }

    /// La chiave del server: quella scritta, o quella messa da parte.
    fn server_key(&mut self) -> Result<String, String> {
        let server = self.settings.server.trim().to_string();
        if !self.settings.remote {
            return Ok(String::new());
        }
        if self.settings.key_for == server {
            return crate::login::key(&server).ok_or_else(|| {
                self.settings.key_for.clear();
                "La chiave salvata non si trova più: riscrivila.".into()
            });
        }
        let key = self.key.trim().to_string();
        if self.keep_key && !key.is_empty() {
            crate::login::set_key(&server, Some(&key))?;
            self.settings.key_for = server;
            self.key.clear();
        }
        Ok(key)
    }

    fn forget_key(&mut self) {
        let _ = crate::login::set_key(&std::mem::take(&mut self.settings.key_for), None);
        self.key.clear();
    }

    /// La webcam scelta, se c'è ancora e non è già lei a riempire lo schermo.
    fn camera(&self) -> Option<String> {
        let alone = self.choices.get(self.choice).is_some_and(|c| matches!(c.target, source::Target::Camera(_)));
        let id = self.settings.camera.as_ref().filter(|_| !alone)?;
        self.cameras.iter().any(|c| c.0 == *id).then(|| id.clone())
    }

    fn to_team(&self) -> bool {
        self.settings.team && self.squad.online()
    }

    /// Il server ha dato il permesso: si trasmette nella stanza riservata al team.
    fn start_team_cast(&mut self, target: source::Target, g: crate::team::Granted) {
        let Some(l) = &self.squad.asked_to() else { return };
        let Ok(server) = crate::login::base(&l.server) else { return };
        let cfg = caster::Config {
            target,
            params: self.settings.params.clone(),
            room: g.room,
            pin: g.pin,
            server: Some(server),
            key: g.key,
            port: self.port,
            sound: self.settings.sound,
            camera: self.camera(),
        };
        let caster = Caster::start(cfg.clone(), self.waker.calm());
        l.handle(Some((g.share, team::handler(target, caster.remote(), l, g.share, self.squad.own()))));
        let mut view = cast::View::new(caster, cfg, String::new(), String::new(), None, &self.settings.shortcuts);
        view.team = Some(g.share);
        self.page = Page::Cast(Box::new(view));
    }

    fn start_watch(&mut self) {
        let s = &self.settings;
        let (address, room, pin) = home::parse_link(&s.watch_address, s.watch_room.trim(), self.watch_pin.trim());
        self.notice = None;
        self.page = Page::Watch(Box::new(watch::View::new(Receiver::start(address, room, pin, self.waker.all()))));
    }

    /// Gira anche con la finestra ridotta a icona.
    fn tick(&mut self, w: &mut Window, cx: &mut Cx) {
        self.collect_scan();
        self.recast();
        match self.follow(w, cx) {
            Some(team::Step::Cast(target, g)) => self.start_team_cast(target, g),
            Some(team::Step::Refused(e)) => self.notice = Some(format!("Impossibile trasmettere: {e}.")),
            None => {}
        }
        let leave = match &self.page {
            Page::Home => None,
            Page::Cast(v) => v.over(),
            Page::Watch(v) => v.over(),
        };
        if let Some(notice) = leave {
            self.home(notice, w, cx);
        }
        self.side_window(cx);
        if self.settings != self.kept {
            self.kept = self.settings.clone();
            self.settings.save();
        }
    }

    /// Mentre si trasmette, gli schermi degli altri stanno in una finestra a parte.
    fn side_window(&mut self, cx: &mut Cx) {
        self.wall.small &= !self.wall.is_empty();
        let wanted = !self.wall.is_empty() && (self.wall.small || matches!(self.page, Page::Cast(_)));
        if let Some(side) = self.side.filter(|_| !wanted) {
            self.side = None;
            cx.defer(move |cx| drop(side.update(cx, |_, w, _| w.remove_window())));
        }
        if !wanted || self.side.is_some() || self.opening {
            return;
        }
        self.opening = true;
        let (app, tiny) = (cx.entity(), self.wall.small);
        cx.defer(move |cx| {
            let name = "Schermi del team";
            let big = Bounds::centered(None, size(px(1000.0), px(640.0)), cx);
            let how = if tiny { small(name, cx) } else { window(name, big) };
            open_window(how, cx, move |w, cx| {
                let handle = w.window_handle();
                app.update(cx, |a, _| (a.side, a.opening) = (Some(handle), false));
                let all = app.downgrade();
                w.on_window_should_close(cx, move |_, cx| {
                    let _ = all.update(cx, |a, cx| {
                        a.side = None;
                        a.close_wall();
                        cx.notify();
                    });
                    true
                });
                cx.new(|cx| Side { _follow: cx.observe(&app, |_, _, cx| cx.notify()), app })
            })
            .detach();
        });
    }

    /// Un tasto premuto, prima che lo veda chiunque altro. Vero se è stato usato.
    fn pressed(&mut self, k: &Keystroke, w: &mut Window, cx: &mut Cx) -> bool {
        let main = w.window_handle() == self.main;
        if !main && Some(w.window_handle()) != self.side {
            return false;
        }
        if let Some(a) = self.editing.filter(|_| main) {
            if self.settings.shortcuts.choose(a, k) {
                self.editing = None;
            }
            return true;
        }
        if (!main || self.wall.here() && matches!(self.page, Page::Home)) && self.wall_key(k, w) {
            return true;
        }
        if self.call_key(k) {
            return true;
        }
        if !main {
            return false;
        }
        let plain = !k.modifiers.modified();
        let action = self.settings.shortcuts.pressed(k);
        match &mut self.page {
            Page::Cast(v) => return v.key(k, action),
            Page::Watch(v) => {
                if action == Some(Action::Stop) {
                    self.home(None, w, cx);
                    return true;
                }
                return v.key(k, w);
            }
            Page::Home => {}
        }
        if self.jump.key(k) {
            if self.jump.go {
                self.jump_there(cx);
            }
            return true;
        }
        if self.wall.here() {
            return false;
        }
        let ctrl = shortcuts::command(&k.modifiers) && !k.modifiers.shift && !k.modifiers.alt;
        if ctrl && k.key == "k" {
            self.jump.open();
            return true;
        }
        if ctrl && k.key == "/" {
            self.setup.show_keys();
            self.tab = Tab::Settings;
            return true;
        }
        let number = k.key.parse::<usize>().ok().filter(|_| k.modifiers.alt && k.modifiers.number_of_modifiers() == 1);
        if let Some(n) = number {
            let look = kit::look(cx);
            if let Some(t) = Tab::ALL.into_iter().filter(|t| t.shown(&look)).nth(n.wrapping_sub(1)) {
                self.tab = t;
                return true;
            }
        }
        if k.modifiers.alt && !k.modifiers.shift && k.key == "down" && self.next_unread() {
            self.tab = Tab::Chat;
            return true;
        }
        if plain && k.key == "escape" && self.open.take().is_some() {
            return true;
        }
        if action == Some(Action::Start) && self.tab == Tab::Cast && self.cast_problem().is_none() {
            self.start_cast();
            return true;
        }
        self.tab == Tab::Chat && self.talk_key(k, w)
    }
}

impl Render for App {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let c = kit::colors(cx);
        let watching = self.wall.here();
        let home = matches!(self.page, Page::Home) && !watching;
        self.squad.chatting = home && self.tab == Tab::Chat;
        let wide = w.viewport_size().width > px(620.0);

        let mut all = div().id("app").track_focus(&self.focus).size_full().flex().flex_col().overflow_hidden();
        all = all.bg(c.side).text_color(c.text).text_size(kit::u(14.5));
        let moved = self.waker.moved.clone();
        all = all.on_mouse_move(move |_, _, _| moved.store(crate::now_ms(), Relaxed));
        all = all.children(self.open_mic(cx)).children(self.requests(cx));
        if home {
            all = all.child(self.top_bar(w, cx));
        }
        all = all.children(self.knock_bars(cx)).children(self.offer_bars(cx));
        all = all.children(self.soon(cx)).children(self.update_bar(cx));
        all = all.children(self.call_bar(!home, w, cx));
        let busy = watching || self.live(|l| l.calling()).unwrap_or(false);
        if home && !busy && self.record.speaks() {
            all = all.children(self.captions(w, cx));
        }
        let page = match self.page {
            Page::Home if watching => self.show_wall(w, cx).into_any_element(),
            Page::Home if self.drawing() => self.board(w, cx).into_any_element(),
            Page::Home => self.show_home(w, cx).into_any_element(),
            Page::Cast(_) => self.show_cast(w, cx).into_any_element(),
            Page::Watch(_) => self.show_watch(w, cx).into_any_element(),
        };
        let page =
            div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col().bg(c.back).overflow_hidden().child(page);
        let page = if home && wide { page.rounded_tl_xl() } else { page };
        let mut body = div().flex_1().min_h_0().flex();
        if home && wide {
            body = body.child(self.rail(false, cx));
        }
        body = body.child(page);
        if !home {
            body = body.children(self.beside(w, cx));
        }
        all = all.child(body);
        if home && !wide {
            all = all.child(self.rail(true, cx));
        }
        all = all.children(self.jump_window(w, cx)).children(self.summary_window(w, cx));
        self.fields.tidy(w);
        if let Some(d) = self.again.take() {
            self.timer = Some(cx.spawn(async move |app, cx| {
                cx.background_executor().timer(d).await;
                let _ = app.update(cx, |_, cx| cx.notify());
            }));
        }
        all
    }
}

/// La finestra con gli schermi degli altri.
struct Side {
    app: Entity<App>,
    _follow: Subscription,
}

impl Render for Side {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = kit::colors(cx);
        let page = self.app.update(cx, |a, cx| {
            let page = a.show_wall(w, cx).into_any_element();
            a.fields.tidy(w);
            page
        });
        div().size_full().flex().flex_col().bg(c.back).text_color(c.text).text_size(kit::u(14.5)).child(page)
    }
}

/// Com'è fatta una finestra dell'app.
pub fn window(title: &'static str, size: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(size)),
        window_min_size: Some(gpui_kit::size(px(420.0), px(480.0))),
        titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
        app_id: Some("rustrovo".into()),
        // Altrimenti il video rallenta appena si guarda un'altra finestra.
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// Una finestrella nell'angolo, che non ruba la tastiera a quello che si sta facendo.
pub fn small(title: &'static str, cx: &Gpui) -> WindowOptions {
    let area = size(px(480.0), px(322.0));
    let screen = cx.primary_display().map(|d| d.visible_bounds());
    let at = screen.map_or(point(px(0.0), px(0.0)), |s| s.bottom_right() - point(area.width, area.height));
    let at = at - point(px(24.0), px(24.0));
    WindowOptions {
        window_min_size: Some(size(px(360.0), px(240.0))),
        focus: false,
        ..window(title, Bounds::new(at, area))
    }
}
