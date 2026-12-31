//! La scheda "Team" e tutto quello che succede da sé: schermi che si aprono, richieste, permessi.

use super::kit::{big, button, colors, does, face, hint, panel, person, primary, row, strong, u, weak};
use super::wall::question;
use super::*;
use crate::login;
use crate::source::Target;
use crate::team::{self, Granted, Phase, Wants};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable, Sizable};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Mutex;
use video::look::How;
use video::team::{Ask, Kind};

pub enum Step {
    Cast(Target, Granted),
    Refused(String),
}

pub struct Squad {
    pub prefs: Prefs,
    /// Il server che si sta guardando.
    pub lobby: Option<Rc<Lobby>>,
    /// Tutti quelli a cui si è collegati, lui compreso.
    all: Vec<Rc<Lobby>>,
    notify: Notify,
    /// Accesso in corso nel browser.
    signing: Option<mpsc::Receiver<Result<(), String>>>,
    /// Provider chiesto al server.
    asking: Option<mpsc::Receiver<Result<(String, String), String>>>,
    pub error: Option<String>,
    /// Schermi già proposti, per server.
    seen: HashMap<String, HashSet<String>>,
    /// Quelli che l'agente aveva già proposto.
    old: HashSet<String>,
    /// Richiesta di trasmettere mandata, a chi, in attesa del permesso.
    asked: Option<(Target, Instant, Rc<Lobby>)>,
    /// Il server della mia ultima trasmissione.
    casting: Option<Rc<Lobby>>,
    /// `tag` e nome di chi può vedere; vuoto = tutto il team. Chi si scollega resta scelto.
    pub only: BTreeMap<String, String>,
    /// La room a cui si trasmette: la vede chi ne fa parte.
    pub room: Option<String>,
    /// Schermi chiesti dall'agente; finiti quelli, la finestra si chiude.
    open: Vec<String>,
    own: Own,
    /// Da quando si vedono le domande di adesso.
    asked_at: Instant,
    pub alone: bool,
    alerted: usize,
    /// La chat è sullo schermo.
    pub chatting: bool,
    told: HashSet<(String, u64, bool)>,
    /// Chiamate a cui si è detto di no.
    ignored: HashSet<u32>,
    /// La chiamata di un'altra azienda in cui sono: da che server ci arrivo, dove, e se ci sono già entrato.
    far: Option<(String, Rc<Lobby>, bool)>,
    /// Riunioni proposte e rimandate.
    later: HashSet<(String, u64)>,
}

/// Le finestre dell'app in pixel, da sinistra e dall'alto (None = posizione ignota), e se una ha la tastiera.
type Own = Arc<Mutex<(Vec<Option<[f32; 4]>>, bool)>>;

/// Con il controllo si usa il computer, non quest'app: altrimenti chi guarda potrebbe aprire il
/// microfono o darsi altri permessi da solo.
fn off_limits(own: &Own, area: crate::control::Area, i: &video::team::Input) -> bool {
    use video::team::Input;
    let own = own.lock().unwrap();
    match i {
        Input::Button { down: false, .. } | Input::Move { .. } | Input::Scroll { .. } => false,
        Input::Button { at, .. } => {
            let (x, y) = crate::control::point(area, *at);
            let (x, y) = (x as f32, y as f32);
            own.0
                .iter()
                .any(|r| r.is_none_or(|[l, t, r, b]| x >= l - 2.0 && x <= r + 2.0 && y >= t - 2.0 && y <= b + 2.0))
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
    pub fn new(prefs: Prefs, notify: Notify) -> Self {
        let mut s = Squad {
            prefs,
            lobby: None,
            all: Vec::new(),
            notify,
            signing: None,
            asking: None,
            error: None,
            seen: HashMap::new(),
            old: HashSet::new(),
            asked: None,
            casting: None,
            only: BTreeMap::new(),
            room: None,
            open: Vec::new(),
            own: Own::default(),
            asked_at: Instant::now(),
            alone: false,
            alerted: 0,
            chatting: false,
            told: HashSet::new(),
            ignored: HashSet::new(),
            far: None,
            later: HashSet::new(),
        };
        s.connect();
        s
    }

    /// Avviata dall'agente per guardare questo schermo.
    pub fn open(&mut self, rooms: Vec<String>, seen: Vec<String>) {
        (self.open, self.alone) = (rooms, true);
        self.old.extend(seen);
    }

    /// Si collega ai server in cui si è entrati, lascia gli altri, e guarda quello scelto.
    pub fn connect(&mut self) {
        let on: Vec<_> = self.prefs.sites().filter(|s| s.signed_in && !s.server.is_empty()).cloned().collect();
        self.all.retain(|l| l.away() || on.iter().any(|s| s.server == l.server));
        for s in on {
            if !self.all.iter().any(|l| l.server == s.server) {
                let l = Lobby::start(s.server, s.device, Kind::Window, self.notify.clone());
                l.tune(self.prefs.sound.clone());
                self.all.push(Rc::new(l));
            }
        }
        self.lobby = self.all.iter().find(|l| l.server == self.prefs.site.server).cloned();
        self.only.clear();
        self.room = None;
    }

    /// Dopo un accesso nuovo: il collegamento di prima non serve più.
    fn reconnect(&mut self) {
        self.all.retain(|l| l.server != self.prefs.site.server);
        self.connect();
    }

    pub fn all(&self) -> &[Rc<Lobby>] {
        &self.all
    }

    /// I miei server, senza la chiamata di un'altra azienda.
    pub fn homes(&self) -> impl Iterator<Item = &Rc<Lobby>> {
        self.all.iter().filter(|l| !l.away())
    }

    pub fn live(&self) -> Option<Rc<Lobby>> {
        self.all.iter().find(|l| l.calling()).or(self.lobby.as_ref()).cloned()
    }

    pub fn at(&self, share: u32) -> Option<Rc<Lobby>> {
        self.all.iter().find(|l| l.has(share)).cloned().or_else(|| self.live())
    }

    /// Chi ha dato il permesso di trasmettere.
    pub fn asked_to(&self) -> Option<Rc<Lobby>> {
        self.casting.clone()
    }

    /// Entra in una chiamata, uscendo da quelle degli altri server.
    pub fn enter(&mut self, l: &Lobby, call: u32) {
        // Chi ha risposto e poi esce non va richiamato.
        self.ignored.insert(call);
        self.all.iter().filter(|o| o.server != l.server).for_each(|o| o.hang_up());
        let away = l.state().calls.into_iter().find(|c| c.id == call).and_then(|c| c.away);
        let Some(ticket) = away else { return l.enter(call) };
        l.hang_up();
        self.all.retain(|l| !l.away());
        let device = self.prefs.sites().find(|s| s.server == l.server).map(|s| s.device.clone()).unwrap_or_default();
        let far = format!("{}/away/{ticket}", l.server.trim_end_matches('/'));
        let far = Rc::new(Lobby::start(far, device, Kind::Window, self.notify.clone()));
        far.tune(self.prefs.sound.clone());
        self.all.push(far.clone());
        self.far = Some((l.server.clone(), far, false));
    }

    /// La chiamata di un'altra azienda che è finita, o da cui sono uscito, e perché.
    fn parted(&mut self) -> Option<(Rc<Lobby>, Option<String>)> {
        let (home, far, inside) = self.far.as_mut()?;
        let (s, ticket) = (far.state(), far.server.rsplit('/').next().unwrap_or_default());
        *inside |= s.call.is_some();
        let there = self.all.iter().find(|l| l.server == *home).is_some_and(|l| {
            let s = l.state();
            s.phase != Phase::Online || s.calls.iter().any(|c| c.away.as_deref() == Some(ticket))
        });
        let why = match &s.phase {
            Phase::Denied(e) | Phase::Cut(e) => Some(e.clone()),
            _ => None,
        };
        let left = *inside && s.call.is_none();
        let replaced = !self.all.iter().any(|l| l.server == far.server);
        if there && !left && !replaced && why.is_none() {
            return None;
        }
        let far = self.far.take()?.1;
        self.all.retain(|l| l.server != far.server);
        self.seen.remove(&far.server);
        self.casting.take_if(|c| c.server == far.server);
        self.asked.take_if(|a| a.2.server == far.server);
        Some((far, why))
    }

    /// Chiama, uscendo prima dalle chiamate degli altri server.
    pub fn call(&self, l: &Lobby, title: String, only: Vec<String>, meeting: Option<String>) {
        self.all.iter().filter(|o| o.server != l.server).for_each(|o| o.hang_up());
        l.call(title, only, meeting);
    }

    /// Un microfono solo alla volta, anche tra server diversi.
    pub fn mic(&self, l: &Lobby, share: Option<u32>) {
        if share.is_some() {
            self.all.iter().filter(|o| o.server != l.server).for_each(|o| o.mic(None));
        }
        l.mic(share);
    }

    /// Il nome del server, da mettere accanto alle chat. Vuoto se ce n'è uno solo.
    pub fn label(&self, l: &Lobby) -> String {
        if l.away() || self.prefs.sites().count() < 2 {
            return String::new();
        }
        let team = l.state().team;
        // Due server con lo stesso nome si distinguono dall'indirizzo.
        let twin = self.homes().any(|o| o.server != l.server && o.state().team == team);
        if team.is_empty() || twin {
            l.server.split("://").last().unwrap_or_default().into()
        } else {
            team
        }
    }

    pub fn save(&mut self) {
        if let Err(e) = self.prefs.save() {
            self.error = Some(e);
        }
    }

    pub fn online(&self) -> bool {
        self.lobby.as_ref().is_some_and(|l| l.state().phase == Phase::Online)
    }

    pub fn asking(&self) -> bool {
        self.asked.is_some()
    }

    pub fn ask_share(&mut self, c: &Choice) {
        // In chiamata si mostra a chi è in chiamata.
        let Some(l) = self.live() else { return };
        let title = c.label.split(" (").next().unwrap_or("Schermo").to_string();
        l.take(|s| &mut s.granted);
        let group = self.room.clone().filter(|_| !l.calling());
        l.ask(Ask::Share { title, only: self.only.keys().cloned().collect(), group });
        self.asked = Some((c.target, Instant::now(), l));
    }

    /// La mia trasmissione è finita: microfono chiuso e nessun comando in sospeso.
    pub fn stopped(&self, share: Option<u32>) {
        let Some(l) = self.casting.clone().or_else(|| self.lobby.clone()) else { return };
        l.handle(None);
        if let Some(s) = share {
            l.leave(s);
        }
    }

    pub fn own(&self) -> Own {
        self.own.clone()
    }
}

/// Dov'è una finestra, in pixel. Su Wayland non si può sapere.
fn place(w: &Window, cx: &Gpui) -> Option<[f32; 4]> {
    if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let (mut b, zoom) = (w.bounds(), w.scale_factor());
    if cfg!(target_os = "macos") {
        // Qui la posizione è dentro lo schermo su cui sta la finestra.
        b.origin += w.display(cx)?.bounds().origin;
    }
    // Su Linux la barra del titolo resta fuori dal conto.
    let bar = if cfg!(target_os = "linux") { 48.0 } else { 0.0 };
    let (x, y) = (b.origin.x.as_f32(), b.origin.y.as_f32());
    Some([x, y - bar, x + b.size.width.as_f32(), y + b.size.height.as_f32()].map(|v| v * zoom))
}

impl App {
    pub(super) fn sign_out(&mut self) {
        let old = self.squad.prefs.site.server.clone();
        login::sign_out(&old);
        self.wall.leave(&old);
        self.squad.prefs.site.signed_in = false;
        if let Some(next) = self.squad.prefs.others.first().map(|o| o.server.clone()) {
            self.squad.prefs.pick(&next);
            self.squad.prefs.others.retain(|o| o.server != old);
        }
        self.squad.save();
        self.moved(old.clone());
        self.talks.remove(&old);
    }

    /// Prepara il posto per un server in più.
    pub(super) fn add_server(&mut self) {
        let old = self.squad.prefs.site.server.clone();
        self.squad.prefs.add();
        self.moved(old);
        self.tab = Tab::Team;
    }

    /// Un altro mio dispositivo ha scollegato questo: si riparte dall'accesso.
    fn unplugged(&mut self, server: &str, why: String) {
        login::sign_out(server);
        self.wall.leave(server);
        if let Some(s) = self.squad.prefs.site_mut(server) {
            s.unplugged();
        }
        self.squad.save();
        self.squad.connect();
        self.squad.error = Some(why);
    }

    /// Da chiamare a ogni giro.
    pub(super) fn follow(&mut self, w: &mut Window, cx: &mut Cx) -> Option<Step> {
        if let Some(r) = self.squad.signing.as_ref().and_then(|s| s.try_recv().ok()) {
            self.squad.signing = None;
            match r {
                Ok(()) => {
                    let s = &mut self.squad.prefs.site;
                    (s.signed_in, s.fresh) = (true, false);
                    self.squad.save();
                    self.squad.reconnect();
                    w.activate_window();
                }
                Err(e) => self.squad.error = Some(e),
            }
        }
        if let Some(r) = self.squad.asking.as_ref().and_then(|a| a.try_recv().ok()) {
            self.squad.asking = None;
            match r {
                Ok(v) => (self.squad.prefs.site.issuer, self.squad.prefs.site.client_id) = v,
                Err(e) => self.squad.error = Some(e),
            }
        }
        // Dove sono le finestre dell'app, per non farle toccare a chi ha il controllo.
        let mut focused = w.is_window_active();
        let mut own = vec![place(w, cx)];
        if let Some(side) = self.side {
            if let Ok((at, on)) = side.update(cx, |_, w, cx| (place(w, cx), w.is_window_active())) {
                own.push(at);
                focused |= on;
            }
        }
        *self.squad.own.lock().unwrap() = (own, focused);

        let showing = self.squad.casting.as_ref().map(|l| l.server.clone());
        if let Some((far, why)) = self.squad.parted() {
            self.wall.leave(&far.server);
            if let (Page::Cast(v), true) = (&self.page, showing.is_some_and(|s| s == far.server)) {
                if v.team.is_some() {
                    v.caster.remote().stop();
                }
            }
            self.notice = why.or(self.notice.take());
        }

        let all = self.squad.all.clone();
        let (mut front, mut ended, mut asks) = (false, false, 0);
        for l in &all {
            let s = l.state();
            if let Phase::Cut(why) = &s.phase {
                self.unplugged(&l.server, why.clone());
                continue;
            }
            self.news(l, &s, focused, w);
            ended |= self.wall.tidy(l, &s);
            let seen = self.squad.seen.entry(l.server.clone()).or_insert_with(|| self.squad.old.clone());
            for (x, o) in crate::agent::choose(&s, &self.squad.prefs, false, seen) {
                front |= self.propose(l, x, o, focused, w);
            }
            let rooms: Vec<_> = self.squad.open.extract_if(.., |r| s.shares.iter().any(|x| x.room == *r)).collect();
            for x in s.shares.iter().filter(|x| rooms.contains(&x.room)) {
                // L'agente ha già scelto quanto è grande la finestra.
                let o = self.squad.prefs.opening(x);
                if o.how == How::Full {
                    self.whole(w);
                }
                self.wall.open(self.waker.all(), l, x, o.sound);
            }
            if l.take(|s| &mut s.stop).is_some_and(|x| self.sharing() == Some(x)) {
                if let Page::Cast(v) = &self.page {
                    v.caster.remote().stop();
                }
            }
            asks += s.requests.len();
        }
        if !self.squad.open.is_empty() && all.iter().all(|l| l.state().listed) {
            // Se intanto sono finiti tutti, la finestra non serve più.
            ended = true;
            self.squad.open.clear();
        }
        if ended && self.wall.is_empty() && self.wall.full && self.side.is_none() {
            self.wall_flip(w);
        }
        self.tidy_offers();
        self.arrived();
        self.met();
        self.record.tidy(self.squad.live().as_deref());
        self.tend_captions();
        let sharing = self.sharing();
        if front {
            w.activate_window();
        } else if self.squad.alone && ended && self.wall.is_empty() && sharing.is_none() {
            cx.quit();
        }
        if asks > self.squad.alerted {
            w.request_attention();
        }
        if asks != self.squad.alerted {
            self.squad.asked_at = Instant::now();
        }
        self.squad.alerted = asks;

        let (target, since, l) = self.squad.asked.clone()?;
        if let Some(g) = l.take(|s| &mut s.granted) {
            (self.squad.asked, self.squad.casting) = (None, Some(l));
            return Some(Step::Cast(target, g));
        }
        let refused = l.take(|s| &mut s.refused);
        if refused.is_some() || since.elapsed() > Duration::from_secs(10) {
            self.squad.asked = None;
            return Some(Step::Refused(refused.unwrap_or("il server non risponde".into())));
        }
        None
    }

    /// Le novità di un server: notifiche, riunioni, e la mia trasmissione lì.
    fn news(&mut self, l: &Rc<Lobby>, s: &team::State, focused: bool, w: &mut Window) {
        if s.post.is_some() && s.level >= 4 && s.front != focused {
            l.front(focused);
        }
        let mut notes = l.take_notes();
        let soon = crate::chat::remind(&s.meetings, &mut self.squad.told);
        let bell = !soon.is_empty();
        let here = self.squad.chatting && self.squad.lobby.as_ref().is_some_and(|c| c.server == l.server);
        if !focused || !here {
            notes.extend(soon);
        }
        if !focused && !notes.is_empty() {
            w.request_attention();
        }
        // Un messaggio di un server che non si sta guardando altrimenti passerebbe inosservato.
        if !focused || bell || !here && self.squad.homes().count() > 1 {
            let label = self.squad.label(l);
            let named = |(t, n)| (if label.is_empty() { t } else { format!("{t} · {label}") }, n);
            let notes = self.squad.prefs.hush(notes).into_iter().map(named);
            notes.for_each(|(t, n)| crate::chat::notify(t, n));
        }
        if s.mic.is_some() && l.voice_status().failed {
            l.mic(None);
        }
        if let Some(id) = self.sharing() {
            // Anche chi trasmette entra: per la voce e i puntatori.
            let me = s.me.as_ref().map(|m| m.id);
            if s.share(id).is_some_and(|x| !x.guests.iter().any(|g| me.is_some_and(|m| g.is_me(m)))) {
                let seen = self.squad.seen.entry(l.server.clone()).or_default();
                if seen.insert(format!("mio-{id}")) {
                    l.join(id, true);
                }
            }
        }
        if self.squad.lobby.as_ref().is_some_and(|c| c.server == l.server) {
            self.agenda_news(s);
        }
    }

    /// Il microfono aperto si vede sempre, qualunque pagina sia aperta.
    pub(super) fn open_mic(&self, cx: &mut Cx) -> Option<Div> {
        let l = self.squad.all.iter().find(|l| l.state().mic.is_some())?;
        let s = l.state();
        let share = s.mic?;
        let me = s.me.as_ref().map(|m| m.id);
        let of = match s.share(share) {
            _ if s.call == Some(share) => "chi è in chiamata".into(),
            Some(x) if Some(x.by.id) == me => "chi guarda il tuo schermo".into(),
            Some(x) => format!("chi guarda lo schermo di {}", x.by.name),
            None => "chi guarda".to_string(),
        };
        let close = button("Chiudi il microfono").small().on_click(does(cx, |a, _, _| {
            a.squad.all.iter().for_each(|l| l.mic(None));
        }));
        let bar = row().flex_none().px_3().py_1().bg(colors(cx).danger).text_color(white());
        Some(bar.child(say(format!("Il tuo microfono è aperto: ti sente {of}."))).child(close))
    }

    /// La riunione che sta per cominciare, con un pulsante solo per entrare.
    pub(super) fn soon(&mut self, cx: &mut Cx) -> Option<Div> {
        let now = crate::now_ms() / 1000;
        let next = |l: &Rc<Lobby>| {
            let s = l.state();
            let inside = s.in_call().and_then(|c| c.meeting.clone());
            let later = &self.squad.later;
            let fresh =
                |m: &&video::chat::Meeting| Some(&m.id) != inside.as_ref() && !later.contains(&(m.id.clone(), m.start));
            let mut all = s.meetings.iter().filter(|_| s.phase == Phase::Online).filter(fresh);
            all.find_map(|m| Some((m.soon(now)?, m.id.clone(), m.start, l.clone())))
        };
        let (what, id, start, l) = self.squad.all.iter().find_map(next)?;
        let key = (id.clone(), start);
        let enter = primary("Entra ora").on_click(does(cx, move |a, _, _| {
            a.squad.call(&l, String::new(), vec![], Some(id.clone()));
        }));
        let after = button("Dopo").on_click(does(cx, move |a, _, _| {
            a.squad.later.insert(key.clone());
        }));
        Some(strip(cx).child(strong(what)).child(enter).child(after))
    }

    /// Apre la prossima conversazione da leggere: prima quelle in cui mi hanno nominato.
    pub(super) fn next_unread(&mut self) -> bool {
        let here = self.squad.prefs.site.server.clone();
        let mut all = self.squad.all.clone();
        all.sort_by_key(|l| l.server != here);
        let next = all.iter().find_map(|l| {
            let me = l.state().me.map(|m| m.tag).unwrap_or_default();
            let with = self.talk.with.as_ref().filter(|_| l.server == here);
            let next = l.book(|b| {
                let new = b.threads().iter().filter(|(w, t)| t.unread() > 0 && with != Some(w));
                new.min_by_key(|(_, t)| (!t.called(&me), t.messages.last().map(|m| m.at))).map(|(w, _)| w.clone())
            });
            Some((l.server.clone(), next.flatten()?))
        });
        next.map(|(server, with)| self.open_chat(&server, with, None)).is_some()
    }

    /// Apre una conversazione, passando al suo server.
    pub(super) fn open_chat(&mut self, server: &str, with: String, message: Option<String>) {
        self.go_to(server);
        self.talk.open(with, message);
    }

    /// Chi sta chiamando e la chiamata in corso, qualunque pagina sia aperta. `side`: la chat sta di lato.
    pub(super) fn call_bar(&mut self, side: bool, w: &mut Window, cx: &mut Cx) -> Vec<AnyElement> {
        let mut all = Vec::new();
        let ringing: Vec<_> = self.squad.all.iter().map(|l| (l.clone(), l.state())).collect();
        self.squad.ignored.retain(|i| ringing.iter().any(|(_, s)| s.calls.iter().any(|c| c.id == *i)));
        for (l, s) in &ringing {
            let me = s.me.as_ref().map(|m| m.id);
            for c in s.calls.iter().filter(|c| c.ring && Some(c.by.id) != me && Some(c.id) != s.call) {
                if self.squad.ignored.contains(&c.id) || c.people.iter().any(|p| Some(p.person) == me) {
                    continue;
                }
                let (id, from) = (c.id, l.clone());
                let yes = primary("Rispondi").on_click(does(cx, move |a, _, _| a.squad.enter(&from, id)));
                let no = button("Ignora").on_click(does(cx, move |a, _, _| {
                    a.squad.ignored.insert(id);
                }));
                let bell = kit::icon("phone", 18.0, colors(cx).ok);
                let who = strong(format!("{} ti sta chiamando", c.by.name));
                let from = Some(self.squad.label(l)).filter(|t| !t.is_empty()).map(|t| weak(t, cx));
                all.push(strip(cx).child(bell).child(who).children(from).child(yes).child(no).into_any_element());
            }
        }
        let Some(l) = self.squad.live() else { return all };
        let (unread, s) = (self.unread(), l.state());
        let me = s.me.as_ref().map_or(0, |m| m.id);
        let Some(c) = s.in_call() else { return all };
        let mut people: Vec<_> = c.people.iter().filter(|p| !p.is_me(me)).collect();
        people.sort_by_key(|p| (!p.hand, !p.mic));
        let mut top = row().child(strong(c.title.clone()));
        for p in &people {
            let talks = super::wall::talking(&s, c.id, p.seat());
            let tag = s.people.iter().find(|x| x.id == p.person).map_or(p.name.as_str(), |x| &x.tag);
            let ring = if talks { colors(cx).ok } else { transparent_black() };
            let hand = if p.hand { "✋ " } else { "" };
            let cheer = s.cheer(c.id, p.seat()).map(|e| format!("{e} ")).unwrap_or_default();
            let name = say(format!("{cheer}{hand}{}{}", p.label(), if p.mic { "" } else { " (muto)" }));
            let seat = div().rounded_full().border_2().border_color(ring).child(face(tag, &p.name, 24.0));
            top = top.child(div().flex().items_center().gap_1().child(seat).child(name));
        }
        let mine = c.people.iter().find(|p| p.is_me(me)).and_then(|p| s.cheer(c.id, p.seat()));
        top = top.children(mine.map(|e| say(format!("Tu {e}"))));
        if s.cheers.keys().any(|k| k.0 == c.id && s.cheer(k.0, k.1).is_some()) {
            self.later(500);
        }
        if people.is_empty() {
            top = top.child(weak("Per ora ci sei solo tu.", cx));
        }
        if people.iter().any(|p| p.mic) {
            self.later(300);
        }
        top = top.children(super::record::who(&s, c.id, cx));
        if let Some(t) = s.twin(c.id).filter(|_| !l.listening(c.id)) {
            let other = if t.seat.device.is_empty() { "un altro dispositivo" } else { &t.seat.device };
            top = top.child(weak(format!("Sei dentro anche da {other}: qui l'audio è spento per non fischiare."), cx));
        }

        if c.direct && people.len() == 1 {
            let t = match l.near(c.id) {
                Some((k, rtt)) => {
                    self.later(1000);
                    format!("Collegati direttamente: {k}, {} ms. Vi mostrate l'indirizzo di rete.", rtt.as_millis())
                }
                None => "Per ora si passa dal server.".into(),
            };
            top = top.child(weak(t, cx));
        }

        let up = c.people.iter().any(|p| p.is_me(me) && p.hand);
        let mut tools = row().children(self.mic_button(c.id, w, cx));
        let (hear, call) = (l.listening(c.id), c.id);
        let name = if hear { "Audio acceso" } else { "Audio spento" };
        tools = tools.child(big(if hear { "volume-2" } else { "volume-x" }, name, false, !hear, cx, move |a, _, _| {
            a.live(|l| l.listen(call, !hear));
        }));
        tools = tools.children(self.camera_button(cx));
        let hand = if up { "Abbassa la mano" } else { "Alza la mano" };
        let id = c.id;
        tools = tools.child(big("hand", hand, up, false, cx, move |a, _, _| {
            a.live(|l| l.ask(Ask::Hand { share: id, on: !up }));
        }));
        let known = s.level >= 6;
        if known {
            tools = tools.child(self.cheer_button(c.id, w, cx));
        }
        if known || s.private() {
            tools = tools.child(self.captions_button(&s, c, w, cx));
        }
        if side {
            let name = if unread > 0 { format!("Chat ({unread})") } else { "Chat".into() };
            let on = self.talk.side;
            tools = tools.child(big("message-square", name, on, false, cx, move |a, _, _| a.talk.side = !on));
        } else {
            // Se c'è uno schermo aperto, il pulsante è lì.
            tools = tools.child(self.record_bar(super::record::From::Call(c.id), w, cx));
        }
        tools = tools.children(self.stage_tools(c, w, cx));
        if c.rule {
            let on = c.direct;
            tools = tools.child(big("cable", "Diretta in due", on, false, cx, move |a, _, _| {
                a.live(|l| l.ask(Ask::Direct { share: call, on: !on }));
            }));
        }
        // Lontano dal microfono: così non si esce per sbaglio.
        tools = tools.child(div().w(u(12.0)));
        tools = tools.child(big("phone-off", "Esci dalla chiamata", false, true, cx, |a, _, _| {
            a.live(|l| l.hang_up());
        }));
        all.push(strip(cx).flex_col().items_start().child(top).child(tools).into_any_element());
        if !side && self.record.speaks() {
            all.extend(self.captions(w, cx).map(|c| c.into_any_element()));
        }
        all.extend(self.faces(&s, c, side, w, cx).map(|f| f.into_any_element()));
        all.extend(self.subtitles(&s, c, cx).map(|f| f.into_any_element()));
        all
    }

    /// Lavagna e chat accanto a uno schermo, durante una chiamata.
    pub(super) fn beside(&mut self, w: &mut Window, cx: &mut Cx) -> Vec<AnyElement> {
        let mut all = Vec::new();
        if self.live(|l| l.calling()) != Some(true) {
            return all;
        }
        let edge = colors(cx).line;
        let part = |d: Div| div().h_full().flex_none().border_l_1().border_color(edge).child(d);
        if self.drawing() {
            let half = w.viewport_size().width * 0.45;
            all.push(part(self.board(w, cx)).w(half).into_any_element());
        }
        if self.talk.side {
            all.push(part(self.chat_beside(w, cx)).w(u(330.0)).max_w(relative(0.5)).into_any_element());
        }
        all
    }

    pub(super) fn unread(&self) -> usize {
        self.squad.all.iter().filter_map(|l| l.book(|b| b.unread())).sum()
    }

    /// Le domande degli altri, sopra a tutto.
    pub(super) fn requests(&mut self, cx: &mut Cx) -> Option<Div> {
        let ask = |l: &Rc<Lobby>| l.state().requests.into_iter().map(|r| (l.clone(), r)).collect::<Vec<_>>();
        let all: Vec<_> = self.squad.all.iter().flat_map(ask).collect();
        if all.is_empty() {
            return None;
        }
        // Una domanda comparsa sotto il puntatore non deve prendersi un clic destinato ad altro.
        let ready = self.squad.asked_at.elapsed() > Duration::from_millis(800);
        if !ready {
            self.later(200);
        }
        Some(strip(cx).flex_col().items_start().children(all.into_iter().map(|(l, r)| {
            let (text, yes) = question(&r);
            let (r, no) = (Rc::new((l, r)), button("No"));
            let q = r.clone();
            let accept = primary(yes).disabled(!ready).on_click(does(cx, move |a, _, _| {
                let (l, q) = &*q;
                match q.wants {
                    Wants::Voice => a.squad.mic(l, Some(q.share)),
                    Wants::Control => l.let_control(q.share, q.by.id, true),
                }
                l.answered(q);
            }));
            let refuse = no.on_click(does(cx, move |_, _, _| r.0.answered(&r.1)));
            row().child(strong(text)).child(accept).child(refuse)
        })))
    }

    /// Chi potrà vedere la trasmissione.
    pub(super) fn audience(&mut self, cx: &mut Cx) -> Option<Div> {
        let s = self.live(|l| l.state())?;
        if let Some(c) = s.in_call() {
            return Some(div().child(weak(format!("Lo vede solo chi è in chiamata: {}.", c.title), cx)));
        }
        let only = &self.squad.only;
        let others: Vec<_> = s.people.iter().filter(|p| s.me.as_ref().is_none_or(|m| m.id != p.id)).collect();
        let team = only.is_empty() && self.squad.room.is_none();
        let mut all = row().child(kit::pill("Tutto il team", team, cx, |a, _, _| {
            a.squad.only.clear();
            a.squad.room = None;
        }));
        all = all.children(self.room_pills(&s, cx));
        for p in &others {
            let (tag, name) = (p.tag.clone(), p.name.clone());
            all = all.child(kit::pick(
                SharedString::from(p.tag.clone()),
                p.name.clone(),
                only.contains_key(&p.tag),
                cx,
                move |a, _, _| {
                    a.squad.room = None;
                    if a.squad.only.remove(&tag).is_none() {
                        a.squad.only.insert(tag.clone(), name.clone());
                    }
                },
            ));
        }
        for (tag, name) in only.iter().filter(|(t, _)| !others.iter().any(|p| p.tag == **t)) {
            let tag = tag.clone();
            all = all.child(kit::pill(format!("{name} (non collegato)"), true, cx, move |a, _, _| {
                a.squad.only.remove(&tag);
            }));
        }
        Some(kit::named("Chi può vedere", all, cx))
    }

    pub(super) fn team_form(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let state = self.with(|l| l.state());
        let adding = !self.squad.prefs.site.signed_in && !self.squad.prefs.others.is_empty();
        let error = self.squad.error.clone().map(|e| kit::alert(e, cx));
        kit::column()
            .gap_4()
            .children(error)
            .child(match state {
                Some(s) if !matches!(s.phase, Phase::Login) => self.members(s, cx),
                s => self.sign_in(s.is_some(), w, cx),
            })
            .children(adding.then(|| {
                let back = button("Torna agli altri server").on_click(does(cx, |a, _, _| a.drop_server()));
                row().child(back)
            }))
    }

    /// I server in cui si è entrati, per passare da uno all'altro.
    fn servers(&mut self, cx: &mut Cx) -> Div {
        let mut all = row();
        let mut sites: Vec<_> = self.squad.homes().cloned().collect();
        sites.sort_by(|a, b| a.server.cmp(&b.server));
        for l in sites.iter().filter(|_| sites.len() > 1) {
            let mut name = self.squad.label(l);
            if l.state().phase != Phase::Online {
                name += " (non collegato)";
            }
            let (on, server) = (l.server == self.squad.prefs.site.server, l.server.clone());
            all = all.child(kit::pill(name, on, cx, move |a, _, _| a.go_to(&server)));
        }
        all.child(button("Aggiungi un server").on_click(does(cx, |a, _, _| a.add_server())))
    }

    /// Lascia perdere il server che si stava aggiungendo.
    fn drop_server(&mut self) {
        let old = std::mem::take(&mut self.squad.prefs.site.server);
        let Some(next) = self.squad.prefs.others.first().map(|o| o.server.clone()) else { return };
        self.squad.prefs.pick(&next);
        self.squad.signing = None;
        self.squad.save();
        self.moved(old.clone());
        self.talks.remove(&old);
    }

    fn sign_in(&mut self, expired: bool, w: &mut Window, cx: &mut Cx) -> Div {
        let p = self.squad.prefs.site.clone();
        let mut form = kit::column().gap_4().child(say(if expired {
            "L'accesso è scaduto: rifallo per tornare nel team."
        } else {
            "Vedi subito gli schermi dei colleghi appena li trasmettono, senza link né PIN."
        }));
        let shape = hint("https://schermo.esempio.it");
        form =
            form.child(self.entry("team-server", "Server del team", &p.server, shape, w, cx, |a, t| {
                a.squad.prefs.site.server = t
            }));
        if self.squad.signing.is_some() {
            let stop = button("Annulla").on_click(does(cx, |a, _, _| a.squad.signing = None));
            return form.child(row().child(Spinner::new()).child(say("Completa l'accesso nel browser…")).child(stop));
        }
        let shape = hint("https://accesso.esempio.it");
        form = form
            .child(self.entry("oidc", "Provider OIDC", &p.issuer, shape, w, cx, |a, t| a.squad.prefs.site.issuer = t))
            .child(
                self.entry("client", "Client ID", &p.client_id, hint(""), w, cx, |a, t| {
                    a.squad.prefs.site.client_id = t
                }),
            );
        let known = !p.server.trim().is_empty();
        let ready = known && !p.issuer.trim().is_empty() && !p.client_id.trim().is_empty();
        let ask = button("Chiedili al server").disabled(!known || self.squad.asking.is_some());
        let ask = ask.on_click(does(cx, |a, _, _| {
            let (tx, rx) = mpsc::channel();
            let (server, wake) = (a.squad.prefs.site.server.trim().to_string(), a.waker.all());
            (a.squad.asking, a.squad.error) = (Some(rx), None);
            std::thread::spawn(move || {
                let r = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let _ = tx.send(r.map_err(|e| e.to_string()).and_then(|rt| rt.block_on(login::ask(&server))));
                wake();
            });
        }));
        let enter = primary("Accedi").disabled(!ready).on_click(does(cx, |a, _, _| {
            let (tx, rx) = mpsc::channel();
            let p = &mut a.squad.prefs.site;
            let fresh = p.fresh;
            for v in [&mut p.server, &mut p.issuer, &mut p.client_id] {
                *v = v.trim().to_string();
            }
            let (server, issuer, id) = (p.server.clone(), p.issuer.clone(), p.client_id.clone());
            if a.squad.prefs.others.iter().any(|o| o.server == server) {
                a.squad.error = Some("Questo server c'è già.".into());
                return;
            }
            let wake = a.waker.all();
            (a.squad.signing, a.squad.error) = (Some(rx), None);
            std::thread::spawn(move || {
                let open = |u: &str| open::that_detached(u).map_err(|e| format!("il browser non si apre: {e}"));
                let r = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let r = r
                    .map_err(|e| e.to_string())
                    .and_then(|rt| rt.block_on(login::sign_in(&server, Some((&issuer, &id)), fresh, open)));
                let _ = tx.send(r);
                wake();
            });
        }));
        form.child(row().child(enter).child(ask))
    }

    fn members(&mut self, s: team::State, cx: &mut Cx) -> Div {
        let me = s.me.as_ref().map(|m| m.id);
        let state = match &s.phase {
            Phase::Online if s.team.is_empty() => strong("Collegato"),
            Phase::Online => strong(s.team.clone()),
            Phase::Connecting => say("Collegamento…"),
            Phase::Offline(e) => say(format!("Non collegato, riprovo da solo ({e})")),
            Phase::Denied(e) => say(format!("Accesso negato: {e}")),
            Phase::Login | Phase::Cut(_) => say(""),
        };
        let refused =
            matches!(s.phase, Phase::Denied(_)).then(|| self.get_update(cx).label("Scarica l'app da questo server"));
        let mut form = kit::column().gap_4().child(self.servers(cx));
        form =
            form.child(row().child(state).children(s.me.as_ref().map(|m| weak(m.name.clone(), cx))).children(refused));

        let live: Vec<_> = s.shares.iter().filter(|x| Some(x.by.id) != me).collect();
        let mut part = panel(cx).child(strong("In onda adesso"));
        if live.is_empty() {
            part = part.child(weak("Nessuno sta trasmettendo.", cx));
        }
        for x in live {
            let share = x.clone();
            let look = primary("Guarda").on_click(does(cx, move |a, w, cx| {
                if let Some(l) = a.squad.lobby.clone() {
                    a.look_at(&l, &share, w, cx);
                }
            }));
            let line = row().id(("in-onda", x.id as usize)).child(look);
            part = part.child(line.child(say(format!("{}: {}", x.by.name, x.title))));
        }
        form = form.child(part);

        // Le stanze di una riunione si scelgono da dentro.
        let calls: Vec<_> = s.calls.iter().filter(|c| Some(c.id) != s.call && c.of.is_none()).collect();
        if !calls.is_empty() {
            let mut part = panel(cx).child(strong("Chiamate in corso"));
            for c in calls {
                let id = c.id;
                let enter = primary("Entra").on_click(does(cx, move |a, _, _| {
                    if let Some(l) = a.squad.lobby.clone() {
                        a.squad.enter(&l, id);
                    }
                }));
                let who: Vec<&str> = c.people.iter().map(|p| p.name.as_str()).collect();
                let line = row().id(("in-corso", id as usize)).child(enter);
                part = part.child(line.child(say(format!("{}: {}", c.title, who.join(", ")))));
            }
            form = form.child(part);
        }

        let mut part = panel(cx).child(strong("Persone collegate"));
        for p in s.people.iter().filter(|p| Some(p.id) != me) {
            let card = s.card(&p.tag).cloned().unwrap_or_default();
            let state = card.status.label();
            let state = if card.note.is_empty() { state.into() } else { format!("{state}: {}", card.note) };
            let fav = self.squad.prefs.favorites.contains(&p.tag);
            let tag = p.tag.clone();
            let star = kit::check("preferito", fav, cx, move |a, on, _, _| {
                a.squad.prefs.favorites.retain(|f| *f != tag);
                if on {
                    a.squad.prefs.favorites.push(tag.clone());
                }
                a.squad.save();
            });
            let dot = kit::state_color(true, card.status);
            let names = div().flex_1().min_w_0().child(say(p.name.clone())).child(weak(state, cx));
            let line = div().id(("persona", p.id as usize)).flex().items_center().gap_3();
            part = part.child(line.child(person(&p.tag, &p.name, 34.0, Some(dot), cx)).child(names).child(star));
        }
        if s.people.len() <= 1 {
            part = part.child(weak("Per ora ci sei solo tu.", cx));
        }
        form.child(part)
    }
}

/// Una fascia larga quanto la finestra.
pub(super) fn strip(cx: &Gpui) -> Div {
    let c = colors(cx);
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px_4()
        .py_2()
        .bg(c.card)
        .border_b_1()
        .border_color(c.line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use video::team::{Button, Input};

    #[test]
    fn chi_ha_il_controllo_non_tocca_l_app() {
        let area = [0, 0, 1000, 1000];
        let mine = [100.0, 100.0, 300.0, 300.0];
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
