//! Interfaccia dell'app desktop.

mod agenda;
mod cast;
mod home;
mod jump;
mod later;
mod parts;
mod people;
mod record;
mod setup;
mod shapes;
mod shortcuts;
mod stage;
mod talk;
mod team;
mod wall;
mod watch;

use crate::caster::{self, Caster};
use crate::login::Prefs;
use crate::receiver::Receiver;
use crate::source::{self, Choice};
use crate::team::Lobby;
use crate::Notify;
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use shortcuts::Shortcuts;
use std::sync::{mpsc, Arc, OnceLock};
use video::look::Tab;
use video::{Frame, Params, Preset};

pub use shortcuts::Action;

/// Quello che si ricorda tra un avvio e l'altro. PIN e chiave restano fuori apposta.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    params: Params,
    remote: bool,
    /// Trasmette al team, se l'accesso è fatto.
    team: bool,
    server: String,
    room: String,
    watch_address: String,
    watch_room: String,
    /// Audio del computer e webcam insieme allo schermo.
    sound: bool,
    camera: Option<String>,
    shortcuts: Shortcuts,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            params: Preset::Text.params(),
            remote: false,
            team: true,
            server: String::new(),
            room: format!("stanza-{}", rand::random_range(1000..10000)),
            watch_address: String::new(),
            watch_room: caster::LAN_ROOM.into(),
            sound: false,
            camera: None,
            shortcuts: Shortcuts::default(),
        }
    }
}

enum Page {
    Home,
    Cast(Box<cast::View>),
    Watch(watch::View),
}

/// Nome interno e nome da mostrare.
type Cameras = Vec<(String, String)>;

pub struct App {
    settings: Settings,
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
    watch_pin: String,
    editing: Option<Action>,
    squad: team::Squad,
    setup: setup::Setup,
    jump: jump::Jump,
    /// Porta del relay in rete locale.
    pub port: u16,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let settings = cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default();
        Self::with(&cc.egui_ctx, settings)
    }

    pub fn with(ctx: &egui::Context, settings: Settings) -> Self {
        let ffmpeg = Arc::new(OnceLock::new());
        let (found, c) = (ffmpeg.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = found.set(video::ffmpeg_encoders().to_vec());
            c.request_repaint();
        });
        let prefs = Prefs::load();
        parts::theme(ctx, &prefs.look);
        let mut app = App {
            settings,
            page: Page::Home,
            tab: if prefs.signed_in || prefs.server.is_empty() { Tab::Team } else { Tab::Cast },
            notice: None,
            choices: Vec::new(),
            choice: 0,
            cameras: Vec::new(),
            scan: None,
            ffmpeg,
            pin: format!("{:06}", rand::random_range(0..1_000_000)),
            key: String::new(),
            watch_pin: String::new(),
            editing: None,
            squad: team::Squad::new(ctx, prefs),
            setup: Default::default(),
            jump: Default::default(),
            port: caster::PORT,
        };
        app.rescan(ctx);
        app
    }

    /// Avviata dall'agente per guardare uno schermo del team.
    pub fn watch_team(&mut self, rooms: Vec<String>, seen: Vec<String>) {
        self.squad.open(rooms, seen);
    }

    /// Cerca monitor e finestre senza bloccare l'interfaccia.
    fn rescan(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let found = std::panic::catch_unwind(|| (source::list(), crate::camera::list())).unwrap_or_default();
            let _ = tx.send(found);
            c.request_repaint();
        });
        self.scan = Some(rx);
    }

    fn collect_scan(&mut self) {
        let Some((found, cameras)) = self.scan.as_ref().and_then(|r| r.try_recv().ok()) else { return };
        let old = self.choices.get(self.choice).map(|c| c.target);
        self.choice = found.iter().position(|c| Some(c.target) == old).unwrap_or(0);
        self.squad.stage.cameras.clone_from(&cameras);
        (self.choices, self.cameras) = (found, cameras);
        self.scan = None;
    }

    fn home(&mut self, ctx: &egui::Context, notice: Option<String>) {
        let share = match &self.page {
            Page::Cast(v) => v.team,
            _ => None,
        };
        self.squad.stopped(share);
        self.page = Page::Home;
        self.notice = notice;
        self.rescan(ctx);
    }

    fn start_cast(&mut self, ctx: &egui::Context) {
        let Some(choice) = self.choices.get(self.choice) else { return };
        if self.to_team() {
            self.notice = None;
            return self.squad.ask_share(choice);
        }
        let s = &self.settings;
        let remote = s.remote.then(|| s.server.trim().to_string());
        let room = if s.remote { s.room.trim() } else { caster::LAN_ROOM };
        let cfg = caster::Config {
            target: choice.target,
            params: s.params.clone(),
            room: room.into(),
            pin: self.pin.trim().into(),
            server: remote.clone(),
            key: self.key.trim().into(),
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
        let mut view = cast::View::new(
            ctx,
            Caster::start(cfg.clone(), calm_waker(ctx)),
            cfg,
            address,
            link,
            tailscale,
            &self.settings.shortcuts,
        );
        view.cameras.clone_from(&self.cameras);
        self.notice = None;
        self.page = Page::Cast(Box::new(view));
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
    fn start_team_cast(&mut self, ctx: &egui::Context, target: crate::source::Target, g: crate::team::Granted) {
        let Some(l) = &self.squad.lobby else { return };
        let Ok(server) = crate::login::base(&l.server) else { return };
        let params = self.settings.params.clone();
        let (room, pin, key) = (g.room, g.pin, g.key);
        let cfg = caster::Config {
            target,
            params,
            room,
            pin,
            server: Some(server),
            key,
            port: self.port,
            sound: self.settings.sound,
            camera: self.camera(),
        };
        let caster = Caster::start(cfg.clone(), calm_waker(ctx));
        l.handle(Some((g.share, team::handler(target, caster.remote(), l, g.share, self.squad.own()))));
        let mut view = cast::View::new(ctx, caster, cfg, String::new(), String::new(), None, &self.settings.shortcuts);
        view.cameras.clone_from(&self.cameras);
        view.team = Some(g.share);
        self.page = Page::Cast(Box::new(view));
    }

    fn start_watch(&mut self, ctx: &egui::Context) {
        let s = &self.settings;
        let (address, room, pin) = home::parse_link(&s.watch_address, s.watch_room.trim(), self.watch_pin.trim());
        self.notice = None;
        self.page = Page::Watch(watch::View::new(Receiver::start(address, room, pin, waker(ctx))));
    }
}

impl eframe::App for App {
    /// Gira anche con la finestra ridotta a icona.
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let sharing = match &self.page {
            Page::Cast(v) => v.team,
            _ => None,
        };
        match self.squad.update(ctx, sharing) {
            Some(team::Step::Cast(target, g)) => self.start_team_cast(ctx, target, g),
            Some(team::Step::Refused(e)) => self.notice = Some(format!("Impossibile trasmettere: {e}.")),
            None => {}
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.collect_scan();
        let action = if self.editing.is_none() { self.settings.shortcuts.pressed(&ctx) } else { None };
        self.squad.open_mic(ui);
        self.squad.requests(ui, &ctx);
        let home = matches!(self.page, Page::Home) && !self.squad.watching();
        if home {
            match self.jump.bar(ui, &self.squad) {
                Some(jump::To::Tab(t)) => self.tab = t,
                Some(jump::To::Talk(tag)) => {
                    self.squad.talk.open(tag, None);
                    self.tab = Tab::Chat;
                }
                Some(jump::To::Message(tag, id)) => {
                    self.squad.talk.open(tag, Some(id));
                    self.tab = Tab::Chat;
                }
                None => {}
            }
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown)) && self.squad.next_unread() {
                self.tab = Tab::Chat;
            }
        }
        self.squad.soon(ui);
        self.squad.call_bar(ui, !home);
        self.squad.record.window(&ctx);
        let busy = self.squad.watching() || self.squad.lobby.as_ref().is_some_and(|l| l.state().call.is_some());
        if home && !busy && self.squad.record.speaks() {
            self.squad.record.tidy(None);
            egui::Panel::top("registrazione-finita").show(ui, |ui| self.squad.record.captions(ui));
        }
        if home {
            if let Some(t) = parts::rail(ui, self.tab, self.squad.unread()) {
                (self.tab, self.editing) = (t, None);
            }
        }
        self.squad.chatting = home && self.tab == Tab::Chat;
        if matches!(self.page, Page::Cast(_)) {
            // Mentre si trasmette, gli schermi degli altri stanno in una finestra a parte.
            self.squad.window(&ctx);
        }
        let leave = match &mut self.page {
            Page::Home if self.squad.watching() => {
                self.squad.show(ui);
                None
            }
            Page::Home => {
                if self.squad.drawing() {
                    self.squad.board(ui);
                } else {
                    self.show_home(ui, action);
                }
                None
            }
            Page::Cast(v) => {
                v.show(ui, action, &self.settings.shortcuts, self.squad.lobby.as_ref(), &mut self.squad.record)
            }
            Page::Watch(v) => v.show(ui, action, &mut self.squad.record),
        };
        if let Some(notice) = leave {
            self.home(&ctx, notice);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // Un link incollato contiene il PIN: si salva solo l'indirizzo.
        let mut s = self.settings.clone();
        s.watch_address.truncate(s.watch_address.find('#').unwrap_or(s.watch_address.len()));
        eframe::set_value(storage, eframe::APP_KEY, &s);
    }
}

fn waker(ctx: &egui::Context) -> Notify {
    let ctx = ctx.clone();
    Arc::new(move || ctx.request_repaint())
}

/// Per chi trasmette: l'anteprima è fluida solo mentre si usa la finestra. Altrimenti, trasmettendo
/// lo schermo intero, riprenderebbe se stessa senza sosta.
fn calm_waker(ctx: &egui::Context) -> Notify {
    let ctx = ctx.clone();
    Arc::new(move || match ctx.input(|i| i.pointer.has_pointer() && i.pointer.time_since_last_movement() < 2.0) {
        true => ctx.request_repaint(),
        false => ctx.request_repaint_after(std::time::Duration::from_millis(700)),
    })
}

/// Immagine sullo schermo, ricaricata solo quando cambia.
#[derive(Default)]
struct Picture {
    texture: Option<egui::TextureHandle>,
    version: u64,
}

impl Picture {
    fn update(&mut self, ctx: &egui::Context, frame: &Frame, version: u64) {
        if version == self.version || frame.rgba.is_empty() {
            return;
        }
        self.version = version;
        let size = [frame.width as usize, frame.height as usize];
        let image = egui::ColorImage::from_rgba_premultiplied(size, &frame.rgba);
        match &mut self.texture {
            Some(t) => t.set(image, egui::TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("schermo", image, egui::TextureOptions::LINEAR)),
        }
    }

    /// Centrata e intera nello spazio libero.
    fn show(&self, ui: &mut egui::Ui, sense: egui::Sense) -> Option<egui::Response> {
        let t = self.texture.as_ref()?;
        let area = ui.available_rect_before_wrap();
        let size = t.resolution_vec2();
        let zoom = (area.width() / size.x).min(area.height() / size.y);
        let rect = egui::Rect::from_center_size(area.center(), size * zoom);
        let r = ui.allocate_rect(rect, sense);
        egui::Image::new((t.id(), rect.size())).paint_at(ui, rect);
        Some(r)
    }
}

const RED: Color32 = Color32::from_rgb(0xb3, 0x26, 0x1e);

fn accent(ui: &egui::Ui) -> Color32 {
    ui.visuals().hyperlink_color
}

fn primary(ui: &egui::Ui, text: &str) -> egui::Button<'static> {
    let on = parts::rgb(parts::colors(ui).on);
    egui::Button::new(RichText::new(text).color(on).strong()).fill(accent(ui))
}

fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(RED)
}

fn card(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(12).inner_margin(20)
}

fn alert(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new().fill(RED).corner_radius(8).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).color(Color32::WHITE));
    });
}
