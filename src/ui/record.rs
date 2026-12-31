//! Registrazione e trascrizione, uguali per chi trasmette e per chi guarda.

use super::kit::{button, does, modal, named, primary, progress, row, strong, u, weak};
use super::*;
use crate::recording::{Packet, Plan, Recording, Screen};
use crate::speech::{Model, LANGUAGES, MODELS};
use crate::summary;
use crate::team::State;
use gpui_kit::component::{Disableable, Sizable};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

/// Cosa si registra: la mia trasmissione, quella che guardo, uno schermo del team, una chiamata.
#[derive(Clone, Copy, PartialEq)]
pub enum From {
    Cast,
    Watch,
    Tile(u32),
    Call(u32),
}

pub struct Options {
    video: bool,
    audio: bool,
    text: bool,
    model: usize,
    language: String,
}

impl Default for Options {
    fn default() -> Self {
        Self { video: true, audio: true, text: false, model: 1, language: String::new() }
    }
}

/// Un lavoro lungo in un altro thread: millesimi fatti, e se va fermato.
struct Job<T> {
    done: Arc<(AtomicU32, AtomicBool)>,
    thread: JoinHandle<Result<T, String>>,
}

impl<T: Send + 'static> Job<T> {
    fn start(wake: Notify, f: impl FnOnce(&dyn Fn(f32) -> bool) -> Result<T, String> + Send + 'static) -> Job<T> {
        let done: Arc<(AtomicU32, AtomicBool)> = Arc::default();
        let d = done.clone();
        let step = move |p: f32| {
            d.0.store((p * 1000.0) as u32, Relaxed);
            !d.1.load(Relaxed)
        };
        let thread = std::thread::spawn(move || {
            let r = f(&step);
            // La sveglia parte dopo che il thread è finito davvero.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                wake();
            });
            r
        });
        Job { done, thread }
    }

    fn part(&self) -> f32 {
        self.done.0.load(Relaxed) as f32 / 1000.0
    }

    fn stop(&self) {
        self.done.1.store(true, Relaxed);
    }

    /// Il risultato, se è finito.
    fn take(job: &mut Option<Job<T>>, broken: &str) -> Option<Result<T, String>> {
        job.as_ref().filter(|j| j.thread.is_finished())?;
        Some(job.take()?.thread.join().unwrap_or_else(|_| Err(broken.into())))
    }
}

#[derive(Default)]
pub struct Panel {
    options: Options,
    now: Option<Recording>,
    /// Trasmissione del team a cui si è detto che si registra.
    told: bool,
    /// Un modello che si sta scaricando.
    loading: Option<Job<()>>,
    notice: Option<String>,
    folder: Option<PathBuf>,
    /// La trascrizione da riassumere, appena c'è il modello.
    transcript: Option<PathBuf>,
    working: Option<Job<(PathBuf, String)>>,
    picking: Option<mpsc::Receiver<Option<PathBuf>>>,
    summary: Option<String>,
}

impl Panel {
    /// Modello e lingua, se il modello c'è già su questo computer.
    pub fn speech(&self) -> Option<(PathBuf, String)> {
        let o = &self.options;
        let m = MODELS.get(o.model).filter(|m| m.ready()).or_else(|| MODELS.iter().find(|m| m.ready()))?;
        let language = if m.knows(&o.language) { o.language.clone() } else { String::new() };
        Some((m.path(), language))
    }

    /// Modello e lingua scelti, se il modello è pronto.
    pub fn chosen(&self) -> Option<(PathBuf, String)> {
        let m = MODELS.get(self.options.model).filter(|m| m.ready())?;
        Some((m.path(), self.options.language.clone()))
    }

    /// Da chiamare a ogni giro: raccoglie quello che è finito.
    pub fn tidy(&mut self, l: Option<&Lobby>) {
        if let Some(r) = Job::take(&mut self.loading, "scaricamento interrotto") {
            self.notice = r.err();
        }
        match Job::take(&mut self.working, "riassunto interrotto") {
            Some(Ok((path, text))) => {
                self.folder = path.parent().map(Into::into);
                (self.summary, self.notice) = (Some(text), None);
            }
            Some(Err(e)) => self.notice = Some(format!("Niente riassunto: {e}.")),
            None => {}
        }
        let Some(s) = self.now.as_ref().map(Recording::status) else { return };
        if s.stopped && std::mem::take(&mut self.told) {
            if let Some(l) = l {
                l.recording(None);
            }
        }
        if s.done {
            self.now = None;
            self.folder = s.files.first().and_then(|f| f.parent()).map(Into::into);
            self.transcript = s.files.iter().find(|f| f.extension().is_some_and(|e| e == "txt")).cloned();
            let names: Vec<_> = s.files.iter().filter_map(|f| f.file_name()).map(|f| f.to_string_lossy()).collect();
            self.notice = Some(match s.error {
                Some(e) => format!("Registrazione incompleta: {e}."),
                None if names.is_empty() => "Non c'era nulla da trascrivere.".into(),
                None => format!("Salvato: {}", names.join(", ")),
            });
        }
    }

    /// C'è qualcosa da dire sotto la barra della chiamata.
    pub fn speaks(&self) -> bool {
        let live = self.now.as_ref().map(|r| r.status());
        self.notice.is_some()
            || self.working.is_some()
            || live.is_some_and(|s| !s.lines.is_empty() || s.error.is_some())
    }
}

/// Dove mandare quello che si sente.
type Tap<'a> = Box<dyn FnOnce(Sender<Packet>) + 'a>;

impl App {
    /// La trasmissione del team da cui prendere le voci: in chiamata, quelle di tutta la chiamata.
    fn recorded(&self, from: From) -> Option<u32> {
        let share = match from {
            From::Cast => self.sharing()?,
            From::Watch => return None,
            From::Tile(id) | From::Call(id) => id,
        };
        self.at(share, |l| l.state().call.unwrap_or(share))
    }

    fn screen(&self, from: From) -> Option<(Screen, Tap<'_>)> {
        match (&self.page, from) {
            (Page::Cast(v), From::Cast) => Some((v.caster.screen(), Box::new(|to| v.caster.tap(to)))),
            (Page::Watch(v), From::Watch) => Some((v.receiver.screen(), Box::new(|to| v.receiver.tap(to)))),
            (_, From::Tile(id)) => self.wall.source(id).map(|r| (r.screen(), Box::new(|to| r.tap(to)) as Tap<'_>)),
            _ => None,
        }
    }

    /// Il pulsante e il suo menu.
    pub(super) fn record_bar(&mut self, from: From, w: &mut Window, cx: &mut Cx) -> AnyElement {
        if let Some(r) = &self.record.now {
            let s = r.status();
            self.later(500);
            if s.stopped {
                return say("Finisco la trascrizione…").into_any_element();
            }
            // Nome fisso: la scritta cambia ogni secondo e il clic si perderebbe.
            let b = Button::new("ferma-registrazione").danger().label(format!(
                "Ferma registrazione {:02}:{:02}",
                s.seconds / 60,
                s.seconds % 60
            ));
            return b
                .small()
                .on_click(does(cx, |a, _, _| a.record.now.iter().for_each(|r| r.stop())))
                .into_any_element();
        }
        let toggle = |a: &mut App, w: &mut Window, _: &mut Cx| a.toggle("registra", w);
        let b = match from {
            From::Call(_) => kit::big("circle-dot", "Registra", false, false, cx, toggle).into_any_element(),
            _ => button("Registra").small().on_click(does(cx, toggle)).into_any_element(),
        };
        self.pop("registra", b, 320.0, w, cx, move |a, _, cx| a.record_menu(from, cx)).into_any_element()
    }

    fn record_menu(&mut self, from: From, cx: &mut Cx) -> Div {
        let (team, screen) = (self.recorded(from).is_some(), !matches!(from, From::Call(_)));
        let o = &self.record.options;
        let mut ready = o.video && screen || o.audio || o.text;
        let (audio, text) = (o.audio, o.text);
        let mut form = kit::column().gap_2();
        if screen {
            form = form.child(kit::check("Schermo", o.video, cx, |a, on, _, _| a.record.options.video = on));
        }
        let name = if team { "Audio di tutti" } else { "Audio" };
        form = form.child(kit::check(name, audio, cx, |a, on, _, _| a.record.options.audio = on)).child(kit::check(
            "Trascrizione",
            text,
            cx,
            |a, on, _, _| a.record.options.text = on,
        ));
        if text {
            let (model, done) = self.model(cx);
            ready = done;
            form = form.child(weak("La fa questo computer: l'audio non va da nessuna parte.", cx)).child(model);
        }
        if team {
            form = form.child(weak("Tutti vedranno che stai registrando.", cx));
        }
        form.child(primary("Avvia").disabled(!ready).on_click(does(cx, move |a, _, _| {
            a.open = None;
            a.start_recording(from);
        })))
    }

    fn start_recording(&mut self, from: From) {
        let team = self.recorded(from).is_some();
        let (now, notice) = match self.begin(from) {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(format!("La registrazione non parte: {e}."))),
        };
        (self.record.told, self.record.folder) = (now.is_some() && team, None);
        (self.record.now, self.record.notice) = (now, notice);
    }

    fn begin(&self, from: From) -> Result<Recording, String> {
        let share = self.recorded(from);
        let (screen, tap) = self.screen(from).unzip();
        let o = &self.record.options;
        let text = o.text.then(|| (MODELS[o.model].path(), o.language.clone()));
        let plan = Plan { video: o.video && screen.is_some(), audio: o.audio, text, dir: None };
        let team = share.and_then(|s| Some((self.squad.at(s)?, s)));
        let names = team.as_ref().map_or_else(|| Box::new(|_| "Qualcuno".into()) as _, |(l, _)| l.names());
        let screen = screen.unwrap_or_else(|| Box::new(|| None));
        let (r, to) = Recording::start(plan, screen, names, self.waker.all()).map_err(|e| e.to_string())?;
        if let Some((l, share)) = team {
            l.tap(share, to.clone());
            l.recording(Some(share));
        }
        if let Some(tap) = tap {
            tap(to);
        }
        Ok(r)
    }

    /// Scarica un modello: il pulsante, o la barra se sta già arrivando.
    fn fetch(&mut self, m: &'static Model, cx: &mut Cx) -> Div {
        if let Some(l) = &self.record.loading {
            let part = l.part();
            self.later(200);
            let stop = button("Annulla").small().on_click(does(cx, |a, _, _| {
                a.record.loading.iter().for_each(Job::stop);
            }));
            let bar = div().w(u(150.0)).child(progress("scarico", part));
            return row().child(bar).child(say(format!("{:.0}%", part * 100.0))).child(stop);
        }
        let get =
            button(format!("Scarica {} MB", m.megabytes)).small().tooltip(m.hint).on_click(does(cx, |a, _, _| {
                a.record.notice = None;
                a.record.loading = Some(Job::start(a.waker.all(), |step| m.download(step)));
            }));
        kit::column()
            .gap_2()
            .child(weak("Il modello si scarica una volta sola, da huggingface.co.", cx))
            .child(row().child(get))
    }

    /// Con che modello e in che lingua trascrivere, e se è tutto pronto.
    pub(super) fn model(&mut self, cx: &mut Cx) -> (Div, bool) {
        let o = &mut self.record.options;
        o.model = o.model.min(MODELS.len() - 1);
        let m: &'static Model = &MODELS[o.model];
        if !m.knows(&o.language) {
            o.language.clear();
        }
        let one = |(i, x): (usize, &Model)| {
            let name = format!("{} ({} MB)", x.name, x.megabytes);
            kit::tick(name, i == o.model, move |a, _, _| a.record.options.model = i)
        };
        let models = kit::choose("Modello", m.name, MODELS.iter().enumerate().map(one).collect(), cx);
        let name = LANGUAGES.iter().find(|l| l.0 == o.language).unwrap_or(&LANGUAGES[0]).1;
        let known = LANGUAGES.into_iter().filter(|l| m.knows(l.0));
        let one = |(code, name): (&'static str, &'static str)| {
            kit::tick(name, code == o.language, move |a, _, _| a.record.options.language = code.into())
        };
        let languages = kit::choose("Lingua", name, known.map(one).collect(), cx);
        let mut form = kit::column().gap_2();
        form = form.child(named("Modello", models, cx)).child(weak(m.hint, cx)).child(named("Lingua", languages, cx));
        let ready = m.ready() && self.record.loading.is_none();
        if !ready {
            form = form.child(self.fetch(m, cx));
        }
        (form, ready)
    }

    /// Le ultime frasi trascritte, e com'è andata l'ultima registrazione.
    pub(super) fn captions(&mut self, w: &mut Window, cx: &mut Cx) -> Option<Div> {
        let mut all = kit::column().gap_1().flex_none().px_4().py_2();
        let mut some = false;
        if let Some(s) = self.record.now.as_ref().map(Recording::status) {
            for l in s.lines.iter().rev().take(2).rev() {
                (all, some) = (all.child(say(format!("{}: {}", l.who, l.text))), true);
            }
            if let Some(e) = s.error {
                (all, some) = (all.child(say(e)), true);
            }
        }
        if let Some(part) = self.record.working.as_ref().map(Job::part) {
            self.later(300);
            let stop = button("Annulla").small().on_click(does(cx, |a, _, _| {
                a.record.working.iter().for_each(Job::stop);
            }));
            let bar = div().w(u(140.0)).child(progress("riassumo", part));
            let line = row().child(say("Riassumo la riunione…")).child(bar);
            (all, some) = (all.child(line.child(say(format!("{:.0}%", part * 100.0))).child(stop)), true);
        }
        if let Some(n) = self.record.notice.clone() {
            let mut line = row().child(say(n)).children(self.open_folder(cx));
            if self.record.transcript.is_some() && self.record.working.is_none() {
                line = line.child(self.offer(w, cx));
            }
            let ok = button("Ok").small().on_click(does(cx, |a, _, _| {
                let r = &mut a.record;
                (r.notice, r.folder, r.transcript) = (None, None, None);
            }));
            (all, some) = (all.child(line.child(ok)), true);
        }
        some.then_some(all)
    }

    fn open_folder(&self, cx: &mut Cx) -> Option<Button> {
        let f = self.record.folder.clone()?;
        Some(button("Apri cartella").small().on_click(does(cx, move |_, _, _| drop(open::that_detached(&f)))))
    }

    fn offer(&mut self, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let b = button("Riassumi").small().tooltip("Lo fa questo computer, ci mette qualche minuto");
        if summary::MODEL.ready() {
            return b.on_click(does(cx, |a, _, _| a.summarize())).into_any_element();
        }
        let b = b.on_click(does(cx, |a, w, _| a.toggle("riassumi", w)));
        let pop = self.pop("riassumi", b, 300.0, w, cx, |a, _, cx| {
            let t = "Il riassunto lo fa questo computer: la trascrizione non va da nessuna parte.";
            kit::column().gap_2().child(say(t)).child(a.fetch(&summary::MODEL, cx))
        });
        pop.into_any_element()
    }

    fn summarize(&mut self) {
        let Some(from) = self.record.transcript.take() else { return };
        let work = Job::start(self.waker.all(), move |step| summary::write(&from, step).map_err(|e| e.to_string()));
        (self.record.working, self.record.notice) = (Some(work), None);
    }

    /// Nelle impostazioni: il riassunto di una trascrizione già salvata.
    pub(super) fn old_summary(&mut self, cx: &mut Cx) -> Option<Div> {
        if let Some(Ok(f)) = self.record.picking.as_ref().map(|p| p.try_recv()) {
            (self.record.picking, self.record.transcript) = (None, f);
            self.summarize();
        }
        if self.record.working.is_some() || self.record.loading.is_some() {
            return None;
        }
        if !summary::MODEL.ready() {
            return Some(self.fetch(&summary::MODEL, cx));
        }
        let b = button("Riassumi una trascrizione…").disabled(self.record.picking.is_some());
        Some(row().child(b.on_click(does(cx, |a, _, _| {
            // Su macOS la finestra di scelta va creata qui, e aspettata altrove.
            let ask = rfd::AsyncFileDialog::new().add_filter("Trascrizione", &["txt", "srt"]);
            let pick = ask.set_directory(crate::recording::folder().unwrap_or_default()).pick_file();
            let ((tx, rx), wake) = (mpsc::channel(), a.waker.all());
            a.record.picking = Some(rx);
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let _ = tx.send(rt.ok().and_then(|rt| rt.block_on(pick)).map(|f| f.path().to_path_buf()));
                wake();
            });
        }))))
    }

    /// Il riassunto pronto, in una finestra sopra a tutto.
    pub(super) fn summary_window(&mut self, w: &mut Window, cx: &mut Cx) -> Option<impl IntoElement> {
        let text = self.record.summary.clone()?;
        let mut page = kit::column().gap_1();
        for l in text.lines() {
            let l = l.replace("**", "");
            page = page.child(match l.strip_prefix("## ") {
                Some(t) => strong(t.to_string()).text_size(u(16.0)).pt_2(),
                None => match l.trim_start().strip_prefix("- ") {
                    Some(t) => say(format!("•  {t}")),
                    None => say(l.trim_matches('_').to_string()),
                },
            });
        }
        let page = div().id("riassunto").max_h(w.viewport_size().height * 0.6).overflow_y_scroll().child(page);
        let copy =
            primary("Copia").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())));
        let close = button("Chiudi").on_click(does(cx, |a, _, _| a.record.summary = None));
        let foot = row().child(copy).children(self.open_folder(cx)).child(close);
        let all = kit::column().child(kit::title("Riassunto della riunione")).child(page).child(foot);
        Some(modal(500.0, false, w, cx, |a| a.record.summary = None, all))
    }
}

/// Chi sta registrando, ben visibile a tutti.
pub fn who(s: &State, share: u32, cx: &Gpui) -> Vec<Div> {
    let me = s.me.as_ref().map_or(0, |m| m.id);
    let guests = s.share(share).into_iter().flat_map(|s| &s.guests);
    let guests = guests.filter(|g| g.recording && !g.is_me(me)).map(|g| g.person);
    let people = s.calls.iter().filter(|c| c.id == share).flat_map(|c| &c.people);
    let all = guests.chain(people.filter(|p| p.recording && !p.is_me(me)).map(|p| p.person));
    let one = |p| {
        let t = say(format!("{} sta registrando", s.name(p)));
        div().px_2().py_1().rounded_md().bg(kit::colors(cx).danger).text_color(white()).text_size(u(12.5)).child(t)
    };
    all.map(one).collect()
}
