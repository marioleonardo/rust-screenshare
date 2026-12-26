//! La scheda "Team" e tutto quello che succede da sé: schermi che si aprono, richieste, permessi.

use super::wall::{question, Wall};
use super::*;
use crate::login;
use crate::source::Target;
use crate::team::{self, Granted, Phase, Request, Wants};
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use video::look::Icon;
use video::team::{Ask, Kind};

pub enum Step {
    Cast(Target, Granted),
    Refused(String),
}

pub struct Squad {
    pub prefs: Prefs,
    pub lobby: Option<Lobby>,
    wall: Wall,
    pub record: super::record::Panel,
    /// Accesso in corso nel browser.
    signing: Option<mpsc::Receiver<Result<(), String>>>,
    /// Provider chiesto al server.
    asking: Option<mpsc::Receiver<Result<(String, String), String>>>,
    pub(super) error: Option<String>,
    seen: HashSet<String>,
    /// Richiesta di trasmettere mandata, in attesa del permesso.
    asked: Option<(Target, Instant)>,
    /// `tag` e nome di chi può vedere; vuoto = tutto il team. Chi si scollega resta scelto.
    only: BTreeMap<String, String>,
    /// Schermi chiesti dall'agente; finiti quelli, la finestra si chiude.
    open: Vec<String>,
    own: Own,
    /// Da quando si vedono le domande di adesso.
    asked_at: Instant,
    alone: bool,
    alerted: usize,
    pub(super) autostart: Option<bool>,
    pub(super) talk: super::talk::Talk,
    agenda: super::agenda::Agenda,
    pub(super) stage: super::stage::Stage,
    /// La chat è sullo schermo.
    pub chatting: bool,
    told: HashSet<(String, u64, bool)>,
    /// Chiamate a cui si è detto di no.
    ignored: HashSet<u32>,
    /// Riunioni proposte e rimandate.
    later: HashSet<(String, u64)>,
}

/// Le finestre dell'app in pixel (None = posizione ignota), e se una ha la tastiera.
type Own = Arc<Mutex<(Vec<Option<egui::Rect>>, bool)>>;

/// Con il controllo si usa il computer, non quest'app: altrimenti chi guarda potrebbe aprire il
/// microfono o darsi altri permessi da solo.
fn off_limits(own: &Own, area: crate::control::Area, i: &video::team::Input) -> bool {
    use video::team::Input;
    let own = own.lock().unwrap();
    match i {
        Input::Button { down: false, .. } | Input::Move { .. } | Input::Scroll { .. } => false,
        Input::Button { at, .. } => {
            let (x, y) = crate::control::point(area, *at);
            let at = egui::pos2(x as f32, y as f32);
            own.0.iter().any(|r| r.is_none_or(|r| r.expand(2.0).contains(at)))
        }
        Input::Text { .. } | Input::Key { .. } => own.1,
    }
}

/// Disegni e comandi degli altri sulla mia trasmissione. Il controllo vale solo a schermo visibile.
pub fn handler(
    target: Target,
    caster: crate::caster::Remote,
    lobby: &Lobby,
    share: u32,
    own: Own,
) -> Box<dyn FnMut(team::Remote) + Send> {
    let mut control = None;
    let mut area = (None, Instant::now());
    let deny = lobby.asker();
    let (given, state) = (lobby.control_open(share), caster.clone());
    let open = move |by| given(by) && state.state() == video::proto::State::Live;
    Box::new(move |e| match e {
        team::Remote::Shape(s) => caster.draw(|all| all.push(s)),
        team::Remote::Input(by, i) => {
            if !open(by) {
                return;
            }
            if area.0.is_none() || area.1.elapsed() > Duration::from_secs(1) {
                area = (crate::source::area(target, caster.crop()), Instant::now());
            }
            let Some(a) = area.0 else { return };
            if off_limits(&own, a, &i) {
                return;
            }
            if control.is_none() {
                control = crate::control::Control::start(open.clone()).map_err(|e| log::warn!("{e}")).ok();
            }
            match &control {
                Some(c) => c.act(by, a, i),
                None => deny(Ask::LetControl { share, people: Vec::new() }),
            }
        }
    })
}

impl Squad {
    pub fn new(ctx: &egui::Context, prefs: Prefs) -> Self {
        let mut s = Squad {
            prefs,
            lobby: None,
            wall: Wall::default(),
            record: Default::default(),
            signing: None,
            asking: None,
            error: None,
            seen: HashSet::new(),
            asked: None,
            only: BTreeMap::new(),
            open: Vec::new(),
            own: Own::default(),
            asked_at: Instant::now(),
            alone: false,
            alerted: 0,
            autostart: None,
            talk: Default::default(),
            agenda: Default::default(),
            stage: Default::default(),
            chatting: false,
            told: HashSet::new(),
            ignored: HashSet::new(),
            later: HashSet::new(),
        };
        s.connect(ctx);
        s
    }

    /// Avviata dall'agente per guardare questo schermo.
    pub fn open(&mut self, rooms: Vec<String>, seen: Vec<String>) {
        (self.open, self.alone) = (rooms, true);
        self.seen.extend(seen);
    }

    /// Dove sono le finestre dell'app, per non farle toccare a chi ha il controllo.
    fn locate(&mut self, ctx: &egui::Context) {
        let child = egui::ViewportId::from_hash_of("team");
        let scale = ctx.zoom_factor();
        let (area, focused) = ctx.input(|i| {
            let mut area = Vec::new();
            let mut focused = i.focused;
            for (id, v) in &i.raw.viewports {
                if *id == child && self.wall.is_empty() || v.minimized == Some(true) {
                    continue;
                }
                focused |= v.focused == Some(true);
                let zoom = v.native_pixels_per_point.unwrap_or(1.0) * scale;
                area.push(v.outer_rect.map(|r| egui::Rect::from_min_max(r.min * zoom, r.max * zoom)));
            }
            (area, focused)
        });
        *self.own.lock().unwrap() = (area, focused);
    }

    fn connect(&mut self, ctx: &egui::Context) {
        let p = &self.prefs;
        self.lobby = (p.signed_in && !p.server.is_empty())
            .then(|| Lobby::start(p.server.clone(), p.device.clone(), Kind::Window, waker(ctx)));
        if let Some(l) = &self.lobby {
            l.tune(p.sound.clone());
        }
    }

    pub(super) fn sign_out(&mut self) {
        login::sign_out(&self.prefs.server);
        (self.lobby, self.wall, self.prefs.signed_in) = (None, Wall::default(), false);
        self.save();
    }

    pub(super) fn save(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.error = Some(e);
        }
    }

    pub fn online(&self) -> bool {
        self.lobby.as_ref().is_some_and(|l| l.state().phase == Phase::Online)
    }

    pub fn watching(&self) -> bool {
        !self.wall.is_empty()
    }

    pub fn asking(&self) -> bool {
        self.asked.is_some()
    }

    pub fn ask_share(&mut self, c: &Choice) {
        let Some(l) = &self.lobby else { return };
        let title = c.label.split(" (").next().unwrap_or("Schermo").to_string();
        l.take(|s| &mut s.granted);
        l.ask(Ask::Share { title, only: self.only.keys().cloned().collect() });
        self.asked = Some((c.target, Instant::now()));
    }

    /// Da chiamare a ogni giro. `sharing` è la mia trasmissione, se c'è.
    pub fn update(&mut self, ctx: &egui::Context, sharing: Option<u32>) -> Option<Step> {
        if let Some(r) = self.signing.as_ref().and_then(|s| s.try_recv().ok()) {
            self.signing = None;
            match r {
                Ok(()) => {
                    self.prefs.signed_in = true;
                    self.save();
                    self.connect(ctx);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Err(e) => self.error = Some(e),
            }
        }
        self.locate(ctx);
        let l = self.lobby.as_ref()?;
        let s = l.state();
        let mut notes = l.take_notes();
        let soon = crate::chat::remind(&s.meetings, &mut self.told);
        let (focused, bell) = (ctx.input(|i| i.focused), !soon.is_empty());
        if !focused || !self.chatting {
            notes.extend(soon);
        }
        if !focused && !notes.is_empty() {
            let kind = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(kind));
        }
        if !focused || bell {
            self.prefs.hush(notes).into_iter().for_each(|(t, n)| crate::chat::notify(t, n));
        }
        if !s.meetings.is_empty() {
            // Per avvisare delle riunioni anche se non succede altro.
            ctx.request_repaint_after(Duration::from_secs(20));
        }
        if s.mic.is_some() && l.voice_status().failed {
            l.mic(None);
        }
        if let Some(id) = sharing {
            // Anche chi trasmette entra: per la voce e i puntatori.
            let me = s.me.as_ref().map(|m| m.id);
            if s.share(id).is_some_and(|x| !x.guests.iter().any(|g| Some(g.person) == me))
                && self.seen.insert(format!("mio-{id}"))
            {
                l.join(id, true);
            }
        }
        self.record.tidy(Some(l));
        let mut ended = self.wall.tidy(l, &s);
        let mut rooms = crate::agent::choose(&s, &self.prefs, false, &mut self.seen);
        if s.listed && !self.open.is_empty() {
            // Se intanto sono finiti tutti, la finestra non serve più.
            ended = true;
            rooms.append(&mut self.open);
        }
        let new: Vec<_> = s.shares.iter().filter(|x| rooms.contains(&x.room)).collect();
        if !new.is_empty() {
            for x in new {
                self.wall.open(ctx, l, x, self.prefs.listen);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        } else if self.alone && ended && self.wall.is_empty() && sharing.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if s.requests.len() > self.alerted {
            let kind = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(kind));
        }
        if s.requests.len() != self.alerted {
            self.asked_at = Instant::now();
        }
        self.alerted = s.requests.len();

        let (target, since) = self.asked?;
        if let Some(g) = l.take(|s| &mut s.granted) {
            self.asked = None;
            return Some(Step::Cast(target, g));
        }
        let refused = l.take(|s| &mut s.refused);
        if refused.is_some() || since.elapsed() > Duration::from_secs(10) {
            self.asked = None;
            return Some(Step::Refused(refused.unwrap_or("il server non risponde".into())));
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        None
    }

    /// Il microfono aperto si vede sempre, qualunque pagina sia aperta.
    pub fn open_mic(&self, ui: &mut egui::Ui) {
        let Some(l) = &self.lobby else { return };
        let s = l.state();
        let Some(share) = s.mic else { return };
        egui::Panel::top("microfono").frame(egui::Frame::new().fill(RED).inner_margin(6.0)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let me = s.me.as_ref().map(|m| m.id);
                let of = match s.share(share) {
                    _ if s.call == Some(share) => "chi è in chiamata".into(),
                    Some(x) if Some(x.by.id) == me => "chi guarda il tuo schermo".into(),
                    Some(x) => format!("chi guarda lo schermo di {}", x.by.name),
                    None => "chi guarda".to_string(),
                };
                ui.colored_label(Color32::WHITE, format!("Il tuo microfono è aperto: ti sente {of}."));
                if ui.button("Chiudi il microfono").clicked() {
                    l.mic(None);
                }
            });
        });
    }

    /// La riunione che sta per cominciare, con un pulsante solo per entrare.
    pub fn soon(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.lobby else { return };
        let s = l.state();
        let inside = s.in_call().and_then(|c| c.meeting.clone());
        let fresh = |m: &&video::chat::Meeting| {
            Some(&m.id) != inside.as_ref() && !self.later.contains(&(m.id.clone(), m.start))
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let next = s.meetings.iter().filter(fresh).find_map(|m| Some((m.soon(now)?, m)));
        let Some((what, m)) = next.filter(|_| s.phase == Phase::Online) else { return };
        egui::Panel::top("tra-poco").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(what);
                if ui.add(primary(ui, "Entra ora")).clicked() {
                    l.call(String::new(), vec![], Some(m.id.clone()));
                }
                if ui.button("Dopo").clicked() {
                    self.later.insert((m.id.clone(), m.start));
                }
            });
        });
    }

    /// Apre la prossima conversazione da leggere: prima quelle in cui mi hanno nominato.
    pub fn next_unread(&mut self) -> bool {
        let Some(l) = &self.lobby else { return false };
        let me = l.state().me.map(|m| m.tag).unwrap_or_default();
        let next = l.book(|b| {
            let new = b.threads().iter().filter(|(w, t)| t.unread() > 0 && self.talk.with.as_ref() != Some(w));
            new.min_by_key(|(_, t)| (!t.called(&me), t.messages.last().map(|m| m.at))).map(|(w, _)| w.clone())
        });
        next.flatten().map(|w| self.talk.open(w, None)).is_some()
    }

    /// Chi sta chiamando e la chiamata in corso, qualunque pagina sia aperta. `side`: la chat sta di lato.
    pub fn call_bar(&mut self, ui: &mut egui::Ui, side: bool) {
        let unread = self.unread();
        let Some(l) = &self.lobby else { return };
        let s = l.state();
        let me = s.me.as_ref().map(|m| m.id);
        self.ignored.retain(|i| s.calls.iter().any(|c| c.id == *i));
        for c in s.calls.iter().filter(|c| c.ring && Some(c.by.id) != me && Some(c.id) != s.call) {
            if self.ignored.contains(&c.id) || c.people.iter().any(|p| Some(p.person) == me) {
                continue;
            }
            egui::Panel::top(egui::Id::unique(("squilla", c.id))).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("{} ti sta chiamando", c.by.name));
                    if ui.add(primary(ui, "Rispondi")).clicked() {
                        l.enter(c.id);
                    }
                    if ui.button("Ignora").clicked() {
                        self.ignored.insert(c.id);
                    }
                });
            });
        }
        if let Some(c) = s.in_call() {
            egui::Panel::top("chiamata").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&c.title);
                    let mut all: Vec<_> = c.people.iter().filter(|p| Some(p.person) != me).collect();
                    all.sort_by_key(|p| (!p.hand, !p.mic));
                    for p in &all {
                        let talking = super::wall::talking(&s, c.id, p.person);
                        let tag = s.people.iter().find(|x| x.id == p.person).map_or(p.name.as_str(), |x| &x.tag);
                        parts::seat(ui, tag, &p.name, talking);
                        let hand = if p.hand { "✋ " } else { "" };
                        ui.label(format!("{hand}{}{}", p.name, if p.mic { "" } else { " (muto)" }));
                    }
                    if all.is_empty() {
                        ui.weak("Per ora ci sei solo tu.");
                    }
                    super::record::who(ui, &s, c.id);
                });
                ui.horizontal_wrapped(|ui| {
                    super::wall::mic(ui, l, &s, c.id);
                    self.stage.camera(ui, l, &s, &self.prefs.camera);
                    let up = c.people.iter().any(|p| Some(p.person) == me && p.hand);
                    if parts::big(ui, Icon::Hand, if up { "Abbassa la mano" } else { "Alza la mano" }, up, false)
                        .clicked()
                    {
                        l.ask(Ask::Hand { share: c.id, on: !up });
                    }
                    if side {
                        let name = if unread > 0 { format!("Chat ({unread})") } else { "Chat".into() };
                        if parts::big_with(ui, Tab::Chat.icon(), &name, self.talk.side, false).clicked() {
                            self.talk.side = !self.talk.side;
                        }
                    } else {
                        // Se c'è uno schermo aperto, il pulsante è lì.
                        self.record.bar(ui, Some((l, c.id)), None, |_| {});
                    }
                    self.stage.tools(ui, l, &s, c);
                    // Lontano dal microfono: così non si esce per sbaglio.
                    ui.add_space(16.0);
                    if parts::big(ui, Icon::Hang, "Esci dalla chiamata", false, true).clicked() {
                        l.hang_up();
                    }
                });
            });
            if !side && self.record.speaks() {
                egui::Panel::top("registrazione").show(ui, |ui| self.record.captions(ui));
            }
            self.stage.faces(ui, l, &s, c, side);
            if side && self.stage.drawing(&s) {
                let half = ui.available_width() * 0.5;
                egui::Panel::right("lavagna-di-lato").default_size(half).show(ui, |ui| self.stage.board(ui, l, &s));
            }
            if side && self.talk.side {
                self.talk.speech = self.record.speech();
                self.talk.sound.clone_from(&self.prefs.sound);
                egui::Panel::right("chat-di-lato").default_size(320.0).show(ui, |ui| self.talk.show(ui, l, true));
            }
        }
    }

    /// La lavagna prende il posto della sezione aperta.
    pub fn drawing(&self) -> bool {
        self.lobby.as_ref().is_some_and(|l| self.stage.drawing(&l.state()))
    }

    pub fn board(&mut self, ui: &mut egui::Ui) {
        if let Some(l) = &self.lobby {
            let s = l.state();
            egui::CentralPanel::default().show(ui, |ui| self.stage.board(ui, l, &s));
        }
    }

    pub fn unread(&self) -> usize {
        self.lobby.as_ref().and_then(|l| l.book(|b| b.unread())).unwrap_or(0)
    }

    pub fn chat(&mut self, ui: &mut egui::Ui) {
        self.talk.speech = self.record.speech();
        self.talk.sound.clone_from(&self.prefs.sound);
        match &self.lobby {
            Some(l) => self.talk.show(ui, l, ui.available_width() < 600.0),
            None => drop(ui.label("Per scrivere ai colleghi entra prima nel team.")),
        }
    }

    pub fn calendar(&mut self, ui: &mut egui::Ui) {
        match &self.lobby {
            Some(l) => self.agenda.show(ui, l),
            None => drop(ui.label("Per vedere le riunioni entra prima nel team.")),
        }
    }

    /// La mia trasmissione è finita: microfono chiuso e nessun comando in sospeso.
    pub fn stopped(&self, share: Option<u32>) {
        let Some(l) = &self.lobby else { return };
        l.handle(None);
        if let Some(s) = share {
            l.leave(s);
        }
    }

    pub fn own(&self) -> Own {
        self.own.clone()
    }

    /// Le domande degli altri, sopra a tutto.
    pub fn requests(&mut self, ui: &mut egui::Ui, _: &egui::Context) {
        let Some(l) = &self.lobby else { return };
        let all = l.state().requests;
        if all.is_empty() {
            return;
        }
        // Una domanda comparsa sotto il puntatore non deve prendersi un clic destinato ad altro.
        let ready = self.asked_at.elapsed() > Duration::from_millis(800);
        if !ready {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        egui::Panel::top("richieste").show(ui, |ui| {
            for r in &all {
                ui.horizontal_wrapped(|ui| {
                    let (text, yes) = question(r);
                    ui.label(RichText::new(text).strong());
                    let accept = ui.add_enabled(ready, primary(ui, yes)).clicked();
                    if accept {
                        self.accept(r);
                    }
                    if ui.button("No").clicked() || accept {
                        l.answered(r);
                    }
                });
            }
        });
    }

    fn accept(&self, r: &Request) {
        let Some(l) = &self.lobby else { return };
        match r.wants {
            Wants::Voice => l.mic(Some(r.share)),
            Wants::Control => l.let_control(r.share, r.by.id, true),
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        if let Some(l) = &self.lobby {
            self.wall.show(ui, l, &mut self.record);
            if self.wall.is_empty() {
                // Chiusa a mano: la finestra resta, non è più dell'agente.
                self.alone = false;
            }
        }
    }

    pub fn window(&mut self, ctx: &egui::Context) {
        if self.wall.is_empty() {
            return;
        }
        let b = egui::ViewportBuilder::default().with_title("Schermi del team").with_inner_size([1000.0, 640.0]);
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("team"), b, |ui, _| {
            let close = ui.ctx().input(|i| i.viewport().close_requested());
            if let (Some(l), true) = (&self.lobby, close) {
                for s in l.state().shares {
                    if self.wall.has(s.id) {
                        self.wall.close(l, s.id);
                    }
                }
            }
            self.show(ui);
        });
    }

    /// Chi potrà vedere la trasmissione.
    pub fn audience(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.lobby else { return };
        let s = l.state();
        if let Some(c) = s.in_call() {
            ui.weak(format!("Lo vede solo chi è in chiamata: {}.", c.title));
            return;
        }
        let others: Vec<_> = s.people.iter().filter(|p| s.me.as_ref().is_none_or(|m| m.id != p.id)).collect();
        let away: Vec<(String, String)> = self.only.clone().into_iter().collect();
        let away: Vec<_> = away.into_iter().filter(|(t, _)| !others.iter().any(|p| p.tag == *t)).collect();
        ui.weak("Chi può vedere");
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.only.is_empty(), "Tutto il team").clicked() {
                self.only.clear();
            }
            for p in others {
                let on = self.only.contains_key(&p.tag);
                if ui.selectable_label(on, &p.name).clicked() && self.only.remove(&p.tag).is_none() {
                    self.only.insert(p.tag.clone(), p.name.clone());
                }
            }
            for (tag, name) in away {
                if ui.selectable_label(true, format!("{name} (non collegato)")).clicked() {
                    self.only.remove(&tag);
                }
            }
        });
    }

    pub fn form(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = &self.error {
            alert(ui, e);
        }
        let state = self.lobby.as_ref().map(|l| l.state());
        match state {
            Some(s) if !matches!(s.phase, Phase::Login) => self.members(ui, s),
            s => self.sign_in(ui, s.is_some()),
        }
    }

    fn sign_in(&mut self, ui: &mut egui::Ui, expired: bool) {
        if expired {
            ui.label("L'accesso è scaduto: rifallo per tornare nel team.");
        } else {
            ui.label("Vedi subito gli schermi dei colleghi appena li trasmettono, senza link né PIN.");
        }
        let l = ui.weak("Server del team");
        let hint = egui::TextEdit::singleline(&mut self.prefs.server).hint_text("https://schermo.esempio.it");
        ui.add(hint.desired_width(f32::INFINITY)).labelled_by(l.id);
        if self.signing.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Completa l'accesso nel browser…");
                if ui.button("Annulla").clicked() {
                    self.signing = None;
                }
            });
            return;
        }
        if let Some(r) = self.asking.as_ref().and_then(|a| a.try_recv().ok()) {
            self.asking = None;
            match r {
                Ok(v) => (self.prefs.issuer, self.prefs.client_id) = v,
                Err(e) => self.error = Some(e),
            }
        }
        let l = ui.weak("Provider OIDC");
        let hint = egui::TextEdit::singleline(&mut self.prefs.issuer).hint_text("https://accesso.esempio.it");
        ui.add(hint.desired_width(f32::INFINITY)).labelled_by(l.id);
        let l = ui.weak("Client ID");
        ui.add(egui::TextEdit::singleline(&mut self.prefs.client_id).desired_width(f32::INFINITY)).labelled_by(l.id);
        let known = !self.prefs.server.trim().is_empty();
        if ui.add_enabled(known && self.asking.is_none(), egui::Button::new("Chiedili al server")).clicked() {
            let (tx, rx) = mpsc::channel();
            let (server, ctx) = (self.prefs.server.trim().to_string(), ui.ctx().clone());
            (self.asking, self.error) = (Some(rx), None);
            std::thread::spawn(move || {
                let r = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let _ = tx.send(r.map_err(|e| e.to_string()).and_then(|rt| rt.block_on(login::ask(&server))));
                ctx.request_repaint();
            });
        }
        ui.add_space(6.0);
        let ready = known && !self.prefs.issuer.trim().is_empty() && !self.prefs.client_id.trim().is_empty();
        let b = primary(ui, "Accedi");
        if ui.add_enabled(ready, b).clicked() {
            let (tx, rx) = mpsc::channel();
            let (server, ctx) = (self.prefs.server.trim().to_string(), ui.ctx().clone());
            self.prefs.server.clone_from(&server);
            let (issuer, id) = (self.prefs.issuer.trim().to_string(), self.prefs.client_id.trim().to_string());
            (self.prefs.issuer, self.prefs.client_id) = (issuer.clone(), id.clone());
            (self.signing, self.error) = (Some(rx), None);
            std::thread::spawn(move || {
                let open = |u: &str| open::that_detached(u).map_err(|e| format!("il browser non si apre: {e}"));
                let r = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let r = r
                    .map_err(|e| e.to_string())
                    .and_then(|rt| rt.block_on(login::sign_in(&server, Some((&issuer, &id)), open)));
                let _ = tx.send(r);
                ctx.request_repaint();
            });
        }
    }

    fn members(&mut self, ui: &mut egui::Ui, s: team::State) {
        let me = s.me.as_ref().map(|m| m.id);
        ui.horizontal_wrapped(|ui| {
            match &s.phase {
                Phase::Online if s.team.is_empty() => ui.strong("Collegato"),
                Phase::Online => ui.strong(&s.team),
                Phase::Connecting => ui.label("Collegamento…"),
                Phase::Offline(e) => ui.label(format!("Non collegato, riprovo da solo ({e})")),
                Phase::Denied(e) => ui.label(format!("Accesso negato: {e}")),
                Phase::Login => ui.label(""),
            };
            if let Some(m) = &s.me {
                ui.weak(&m.name);
            }
        });

        let live: Vec<_> = s.shares.iter().filter(|x| Some(x.by.id) != me).collect();
        ui.separator();
        ui.strong("In onda adesso");
        if live.is_empty() {
            ui.weak("Nessuno sta trasmettendo.");
        }
        for x in live {
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary(ui, "Guarda")).clicked() {
                    if let Some(l) = &self.lobby {
                        self.wall.open(ui.ctx(), l, x, self.prefs.listen);
                    }
                }
                ui.label(format!("{}: {}", x.by.name, x.title));
            });
        }

        // Le stanze di una riunione si scelgono da dentro.
        let calls: Vec<_> = s.calls.iter().filter(|c| Some(c.id) != s.call && c.of.is_none()).collect();
        if !calls.is_empty() {
            ui.separator();
            ui.strong("Chiamate in corso");
        }
        for c in calls {
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary(ui, "Entra")).clicked() {
                    if let Some(l) = &self.lobby {
                        l.enter(c.id);
                    }
                }
                let who: Vec<&str> = c.people.iter().map(|p| p.name.as_str()).collect();
                ui.label(format!("{}: {}", c.title, who.join(", ")));
            });
        }

        ui.separator();
        ui.strong("Persone collegate");
        let mut changed = false;
        for p in s.people.iter().filter(|p| Some(p.id) != me) {
            ui.horizontal(|ui| {
                let card = s.card(&p.tag).cloned().unwrap_or_default();
                let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                let dot = parts::state_color(true, card.status);
                parts::avatar(ui.painter(), r.center(), 32.0, &p.tag, &p.name, Some(dot), &parts::colors(ui));
                ui.label(&p.name);
                let state = card.status.label();
                ui.weak(if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) });
                let mut fav = self.prefs.favorites.contains(&p.tag);
                if ui.checkbox(&mut fav, "preferito").changed() {
                    self.prefs.favorites.retain(|f| *f != p.tag);
                    if fav {
                        self.prefs.favorites.push(p.tag.clone());
                    }
                    changed = true;
                }
            });
        }
        if s.people.len() <= 1 {
            ui.weak("Per ora ci sei solo tu.");
        }

        if changed {
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use video::team::{Button, Input};

    #[test]
    fn chi_ha_il_controllo_non_tocca_l_app() {
        let area = [0, 0, 1000, 1000];
        let mine = egui::Rect::from_min_max(egui::pos2(100.0, 100.0), egui::pos2(300.0, 300.0));
        let click = |at| Input::Button { at, button: Button::Left, down: true };
        let own = Arc::new(Mutex::new((vec![Some(mine)], false)));
        assert!(off_limits(&own, area, &click([0.2, 0.2])));
        assert!(!off_limits(&own, area, &click([0.5, 0.5])));
        assert!(!off_limits(&own, area, &Input::Text { text: "a".into() }));
        // Tastiera sull'app, o finestra che non si sa dov'è: nel dubbio no.
        *own.lock().unwrap() = (vec![None], true);
        assert!(off_limits(&own, area, &Input::Text { text: "a".into() }));
        assert!(off_limits(&own, area, &click([0.5, 0.5])));
        *own.lock().unwrap() = (vec![], false);
        assert!(!off_limits(&own, area, &click([0.2, 0.2])));
    }
}
