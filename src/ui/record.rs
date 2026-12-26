//! Registrazione e trascrizione, uguali per chi trasmette e per chi guarda.

use super::*;
use crate::recording::{Packet, Plan, Recording, Screen};
use crate::speech::{Model, LANGUAGES, MODELS};
use crate::summary;
use crate::team::State;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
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

/// Scaricamento di un modello: millesimi già arrivati, e se va fermato.
struct Loading {
    done: Arc<(AtomicU32, AtomicBool)>,
    thread: JoinHandle<Result<(), String>>,
}

/// Un riassunto in corso: millesimi fatti, e se va fermato.
struct Working {
    done: Arc<(AtomicU32, AtomicBool)>,
    thread: JoinHandle<Result<(std::path::PathBuf, String), String>>,
}

#[derive(Default)]
pub struct Panel {
    pub options: Options,
    now: Option<Recording>,
    /// Trasmissione del team a cui si è detto che si registra.
    told: bool,
    loading: Option<Loading>,
    notice: Option<String>,
    folder: Option<std::path::PathBuf>,
    /// La trascrizione da riassumere, appena c'è il modello.
    transcript: Option<std::path::PathBuf>,
    working: Option<Working>,
    picking: Option<std::sync::mpsc::Receiver<Option<std::path::PathBuf>>>,
    summary: Option<String>,
}

/// Scarica in un altro thread. Il pulsante e la barra.
fn fetch(ui: &mut egui::Ui, loading: &mut Option<Loading>, m: &'static Model) -> bool {
    if let Some(l) = loading {
        ui.add(egui::ProgressBar::new(l.done.0.load(Relaxed) as f32 / 1000.0).show_percentage());
        if ui.button("Annulla").clicked() {
            l.done.1.store(true, Relaxed);
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        return false;
    }
    ui.weak("Il modello si scarica una volta sola, da huggingface.co.");
    let go = ui.button(format!("Scarica {} MB", m.megabytes)).on_hover_text(m.hint).clicked();
    if go {
        let done: Arc<(AtomicU32, AtomicBool)> = Arc::default();
        let d = done.clone();
        let step = move |p: f32| {
            d.0.store((p * 1000.0) as u32, Relaxed);
            !d.1.load(Relaxed)
        };
        *loading = Some(Loading { done, thread: std::thread::spawn(move || m.download(step)) });
    }
    go
}

impl Panel {
    /// Il pulsante e il suo menu. `team`: dove avvisare e da dove prendere le voci.
    pub fn bar(
        &mut self,
        ui: &mut egui::Ui,
        team: Option<(&Lobby, u32)>,
        screen: Option<Screen>,
        tap: impl FnOnce(Sender<Packet>),
    ) {
        // In chiamata si registrano le voci di tutta la chiamata.
        let team = team.map(|(l, share)| (l, l.state().call.unwrap_or(share)));
        self.tidy(team.map(|t| t.0));
        if let Some(r) = &self.now {
            let s = r.status();
            if s.stopped {
                ui.label("Finisco la trascrizione…");
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            } else if ui
                .add(danger(&format!("Ferma registrazione {:02}:{:02}", s.seconds / 60, s.seconds % 60)))
                .clicked()
            {
                r.stop();
            }
            return;
        }
        let menu = egui::PopupCloseBehavior::CloseOnClickOutside;
        let button = egui::containers::menu::MenuButton::new("Registra")
            .config(egui::containers::menu::MenuConfig::new().close_behavior(menu));
        let mut start = false;
        button.ui(ui, |ui| {
            ui.set_width(300.0);
            start = self.menu(ui, team.is_some(), screen.is_some());
        });
        if !start {
            return;
        }
        let o = &self.options;
        let text = o.text.then(|| (MODELS[o.model].path(), o.language.clone()));
        let plan = Plan { video: o.video && screen.is_some(), audio: o.audio, text, dir: None };
        let names = team.map_or_else(|| Box::new(|_| "Qualcuno".into()) as _, |(l, _)| l.names());
        self.folder = None;
        match Recording::start(plan, screen.unwrap_or_else(|| Box::new(|| None)), names, waker(ui.ctx())) {
            Ok((r, to)) => {
                if let Some((l, share)) = team {
                    l.tap(share, to.clone());
                    l.recording(Some(share));
                    self.told = true;
                }
                tap(to);
                (self.now, self.notice) = (Some(r), None);
            }
            Err(e) => self.notice = Some(format!("La registrazione non parte: {e}.")),
        }
    }

    /// Vero se si è premuto Avvia.
    fn menu(&mut self, ui: &mut egui::Ui, team: bool, screen: bool) -> bool {
        let o = &mut self.options;
        if screen {
            ui.checkbox(&mut o.video, "Schermo");
        }
        ui.checkbox(&mut o.audio, if team { "Audio di tutti" } else { "Audio" });
        ui.checkbox(&mut o.text, "Trascrizione")
            .on_hover_text("La fa questo computer: l'audio non va da nessuna parte");
        let mut ready = o.video && screen || o.audio || o.text;
        if o.text {
            ready = self.model(ui);
        }
        if team {
            ui.weak("Tutti vedranno che stai registrando.");
        }
        let start = ui.add_enabled(ready, primary(ui, "Avvia")).clicked();
        if start {
            ui.close();
        }
        start
    }

    /// Modello e lingua, se il modello c'è già su questo computer.
    pub fn speech(&self) -> Option<(std::path::PathBuf, String)> {
        let o = &self.options;
        let m = MODELS.get(o.model).filter(|m| m.ready()).or_else(|| MODELS.iter().find(|m| m.ready()))?;
        let language = if m.knows(&o.language) { o.language.clone() } else { String::new() };
        Some((m.path(), language))
    }

    /// Con che modello e in che lingua trascrivere. Vero se è tutto pronto.
    pub fn model(&mut self, ui: &mut egui::Ui) -> bool {
        let mut ready = true;
        let o = &mut self.options;
        {
            o.model = o.model.min(MODELS.len() - 1);
            let l = ui.weak("Modello");
            egui::ComboBox::from_id_salt("modello")
                .selected_text(MODELS[o.model].name)
                .show_ui(ui, |ui| {
                    for (i, m) in MODELS.iter().enumerate() {
                        ui.selectable_value(&mut o.model, i, format!("{} ({} MB)", m.name, m.megabytes))
                            .on_hover_text(m.hint);
                    }
                })
                .response
                .labelled_by(l.id);
            let m: &'static Model = &MODELS[o.model];
            if !m.knows(&o.language) {
                o.language.clear();
            }
            let name = LANGUAGES.iter().find(|l| l.0 == o.language).unwrap_or(&LANGUAGES[0]).1;
            let l = ui.weak("Lingua");
            egui::ComboBox::from_id_salt("lingua")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (code, name) in LANGUAGES.into_iter().filter(|l| m.knows(l.0)) {
                        ui.selectable_value(&mut o.language, code.into(), name);
                    }
                })
                .response
                .labelled_by(l.id);
            let m: &'static Model = &MODELS[o.model];
            if self.loading.is_some() || !m.ready() {
                ready = false;
                if fetch(ui, &mut self.loading, m) {
                    self.notice = None;
                }
            }
        }
        ready
    }

    /// Da chiamare a ogni giro: raccoglie quello che è finito.
    pub fn tidy(&mut self, l: Option<&Lobby>) {
        if self.loading.as_ref().is_some_and(|l| l.thread.is_finished()) {
            let r = self.loading.take().unwrap().thread.join();
            self.notice = r.unwrap_or_else(|_| Err("scaricamento interrotto".into())).err();
        }
        if self.working.as_ref().is_some_and(|w| w.thread.is_finished()) {
            match self.working.take().unwrap().thread.join().unwrap_or_else(|_| Err("riassunto interrotto".into())) {
                Ok((path, text)) => {
                    self.folder = path.parent().map(Into::into);
                    (self.summary, self.notice) = (Some(text), None);
                }
                Err(e) => self.notice = Some(format!("Niente riassunto: {e}.")),
            }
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

    /// Le ultime frasi trascritte, e com'è andata l'ultima registrazione.
    /// C'è qualcosa da dire sotto la barra della chiamata.
    pub fn speaks(&self) -> bool {
        let live = self.now.as_ref().map(|r| r.status());
        self.notice.is_some()
            || self.working.is_some()
            || live.is_some_and(|s| !s.lines.is_empty() || s.error.is_some())
    }

    pub fn captions(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = &self.now {
            let s = r.status();
            for l in s.lines.iter().rev().take(2).rev() {
                ui.label(RichText::new(format!("{}: {}", l.who, l.text)));
            }
            if let Some(e) = s.error {
                ui.label(e);
            }
        }
        self.progress(ui);
        let Some(n) = self.notice.clone() else { return };
        ui.horizontal_wrapped(|ui| {
            ui.label(n);
            if let Some(f) = self.folder.clone() {
                if ui.button("Apri cartella").clicked() {
                    let _ = open::that_detached(f);
                }
            }
            if self.transcript.is_some() && self.working.is_none() {
                self.offer(ui);
            }
            if ui.button("Ok").clicked() {
                (self.notice, self.folder, self.transcript) = (None, None, None);
            }
        });
    }

    fn offer(&mut self, ui: &mut egui::Ui) {
        if !summary::MODEL.ready() {
            ui.menu_button("Riassumi", |ui| {
                ui.set_width(280.0);
                ui.label("Il riassunto lo fa questo computer: la trascrizione non va da nessuna parte.");
                fetch(ui, &mut self.loading, &summary::MODEL);
            });
        } else if ui.button("Riassumi").on_hover_text("Lo fa questo computer, ci mette qualche minuto").clicked() {
            self.summarize(ui.ctx());
        }
    }

    fn summarize(&mut self, ctx: &egui::Context) {
        let Some(from) = self.transcript.take() else { return };
        let done: Arc<(AtomicU32, AtomicBool)> = Arc::default();
        let (d, wake) = (done.clone(), waker(ctx));
        let thread = std::thread::spawn(move || {
            let step = |p: f32| {
                d.0.store((p * 1000.0) as u32, Relaxed);
                !d.1.load(Relaxed)
            };
            let r = summary::write(&from, step);
            wake();
            r
        });
        (self.working, self.notice) = (Some(Working { done, thread }), None);
    }

    fn progress(&self, ui: &mut egui::Ui) {
        let Some(w) = &self.working else { return };
        ui.horizontal(|ui| {
            ui.label("Riassumo la riunione…");
            let bar = egui::ProgressBar::new(w.done.0.load(Relaxed) as f32 / 1000.0);
            ui.add(bar.desired_width(140.0).show_percentage());
            if ui.button("Annulla").clicked() {
                w.done.1.store(true, Relaxed);
            }
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }

    /// Nelle impostazioni: il riassunto di una trascrizione già salvata.
    pub fn old(&mut self, ui: &mut egui::Ui) {
        if self.working.is_some() || self.loading.is_some() {
            return;
        }
        if !summary::MODEL.ready() {
            fetch(ui, &mut self.loading, &summary::MODEL);
        } else if ui.add_enabled(self.picking.is_none(), egui::Button::new("Riassumi una trascrizione…")).clicked() {
            // Su macOS la finestra di scelta va creata qui, e aspettata altrove.
            let ask = rfd::AsyncFileDialog::new().add_filter("Trascrizione", &["txt", "srt"]);
            let pick = ask.set_directory(crate::recording::folder().unwrap_or_default()).pick_file();
            let ((tx, rx), wake) = (std::sync::mpsc::channel(), waker(ui.ctx()));
            self.picking = Some(rx);
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
                let _ = tx.send(rt.ok().and_then(|rt| rt.block_on(pick)).map(|f| f.path().to_path_buf()));
                wake();
            });
        }
        if let Some(Ok(f)) = self.picking.as_ref().map(|p| p.try_recv()) {
            (self.picking, self.transcript) = (None, f);
            self.summarize(ui.ctx());
        }
    }

    /// Il riassunto pronto, in una finestra sopra a tutto.
    pub fn window(&mut self, ctx: &egui::Context) {
        let Some(text) = &self.summary else { return };
        let (mut open, mut close) = (true, false);
        egui::Window::new("Riassunto della riunione")
            .open(&mut open)
            .collapsible(false)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.6).show(ui, |ui| {
                    for l in text.lines() {
                        let l = l.replace("**", "");
                        match l.strip_prefix("## ") {
                            Some(t) => ui.label(RichText::new(t).strong().size(16.0)),
                            None => match l.trim_start().strip_prefix("- ") {
                                Some(t) => ui.label(format!("•  {t}")),
                                None => ui.label(l.trim_matches('_')),
                            },
                        };
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary(ui, "Copia")).clicked() {
                        ui.ctx().copy_text(text.clone());
                    }
                    if let Some(f) = &self.folder {
                        if ui.button("Apri cartella").clicked() {
                            let _ = open::that_detached(f);
                        }
                    }
                    close = ui.button("Chiudi").clicked();
                });
            });
        if !open || close {
            self.summary = None;
        }
    }
}

/// Chi sta registrando, ben visibile a tutti.
pub fn who(ui: &mut egui::Ui, s: &State, share: u32) {
    let me = s.me.as_ref().map(|m| m.id);
    let guests = s.share(share).into_iter().flat_map(|s| &s.guests).filter(|g| g.recording).map(|g| g.person);
    let people = s.calls.iter().filter(|c| c.id == share).flat_map(|c| &c.people);
    for p in guests.chain(people.filter(|p| p.recording).map(|p| p.person)).filter(|p| Some(*p) != me) {
        ui.add(danger(&format!("{} sta registrando", s.name(p)))).on_hover_text("Schermo, voci o trascrizione");
    }
}
