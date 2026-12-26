//! Le impostazioni, divise per argomento.

use super::parts;
use super::team::Squad;
use super::*;
use crate::audio::Named;
use crate::login::Auto;
use crate::team::{Phase, State};
use crate::voice::{self, Noise};
use egui::ComboBox;
use std::sync::atomic::Ordering::Relaxed;
use video::chat::{Rule, Status};
use video::look::{Accent, Clock, Density, Look, Part, Shape, Theme};
use video::team::Ask;

#[derive(Clone, Copy, Default, PartialEq)]
enum Topic {
    #[default]
    Profile,
    Look,
    Chat,
    Sound,
    Privacy,
    Screens,
    Keys,
    People,
}

const TOPICS: [(Topic, &str); 8] = [
    (Topic::Profile, "Profilo"),
    (Topic::Look, "Aspetto"),
    (Topic::Chat, "Messaggi e avvisi"),
    (Topic::Sound, "Audio"),
    (Topic::Privacy, "Privacy"),
    (Topic::Screens, "Schermi"),
    (Topic::Keys, "Scorciatoie"),
    (Topic::People, "Organizzazione"),
];

#[derive(Default)]
pub struct Setup {
    topic: Topic,
    /// Microfoni e altoparlanti, cercati quando si apre la pagina.
    devices: Option<(Vec<Named>, Vec<Named>)>,
    looking: Option<mpsc::Receiver<(Vec<Named>, Vec<Named>)>>,
    trying: Option<mpsc::Receiver<voice::Rehearsal>>,
    tried: Option<voice::Rehearsal>,
    note: Option<String>,
    code: String,
    show_code: bool,
    sure: bool,
    message: Option<(String, bool)>,
    people: super::people::People,
}

/// Vero se è cambiata.
fn pick<T: PartialEq + Copy>(ui: &mut egui::Ui, now: &mut T, all: &[T], name: impl Fn(T) -> &'static str) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for v in all {
            changed |= ui.selectable_value(now, *v, name(*v)).changed();
        }
    });
    changed
}

/// La regola la decide chi gestisce il server; qui si spiega e, se si può, si sceglie.
fn ruled(ui: &mut egui::Ui, rule: Rule, on: &mut bool, name: &str, what: &str) -> bool {
    match rule {
        Rule::Choice => return ui.checkbox(on, name).changed(),
        Rule::Off => ui.weak(format!("{what}: spenta da chi gestisce il server.")),
        Rule::On => ui.weak(format!("{what}: sempre attiva, lo ha deciso chi gestisce il server.")),
    };
    false
}

impl App {
    pub(super) fn settings_form(&mut self, ui: &mut egui::Ui) {
        let s = self.squad.lobby.as_ref().map(|l| l.state());
        let admin = s.as_ref().is_some_and(|s| s.office.admin);
        if !admin && self.setup.topic == Topic::People {
            self.setup.topic = Topic::Profile;
        }
        ui.horizontal_wrapped(|ui| {
            for (t, name) in TOPICS.into_iter().filter(|t| admin || t.0 != Topic::People) {
                if ui.selectable_label(self.setup.topic == t, name).clicked() {
                    (self.setup.topic, self.setup.message, self.editing) = (t, None, None);
                    self.setup.people = Default::default();
                }
            }
        });
        ui.separator();
        match self.setup.message.clone() {
            Some((m, true)) => drop(ui.label(m)),
            Some((m, false)) => alert(ui, &m),
            None => {}
        }
        match self.setup.topic {
            Topic::Profile => self.setup.profile(ui, &mut self.squad, s),
            Topic::Look => looks(ui, &mut self.squad),
            Topic::Chat => self.setup.messages(ui, &mut self.squad, s),
            Topic::Sound => self.setup.sound(ui, &mut self.squad),
            Topic::Privacy => self.setup.privacy(ui, &mut self.squad, s),
            Topic::Screens => screens(ui, &mut self.squad),
            Topic::People => {
                if let (Some(l), Some(s)) = (&self.squad.lobby, s) {
                    self.setup.people.show(ui, l, &s);
                }
            }
            Topic::Keys => self.settings.shortcuts.edit(ui, &mut self.editing),
        }
    }
}

fn looks(ui: &mut egui::Ui, q: &mut Squad) {
    let l = &mut q.prefs.look;
    let before = l.clone();
    ui.strong("Tema");
    pick(ui, &mut l.theme, Theme::ALL, Theme::label);
    ui.strong("Colore");
    pick(ui, &mut l.accent, Accent::ALL, Accent::label);
    ui.strong("Spazio");
    pick(ui, &mut l.density, Density::ALL, Density::label);
    ui.strong("Grandezza");
    ui.horizontal(|ui| {
        for (step, name) in [(-10, "Più piccolo"), (10, "Più grande")] {
            let to = l.zoom.saturating_add_signed(step);
            if ui.add_enabled(Look::ZOOM.contains(&to), egui::Button::new(name)).clicked() {
                l.zoom = to;
            }
        }
        ui.weak(format!("{}%", l.zoom));
    });
    ui.strong("Messaggi");
    pick(ui, &mut l.shape, Shape::ALL, Shape::label);
    ui.strong("Ora");
    pick(ui, &mut l.clock, Clock::ALL, Clock::label);
    ui.strong("Cosa mostrare");
    for p in Part::ALL {
        let mut on = l.shows(*p);
        if ui.checkbox(&mut on, p.label()).changed() {
            l.set(*p, on);
        }
    }
    if ui.button("Torna com'era all'inizio").clicked() {
        *l = Look { enter: l.enter, preview: l.preview, ..Look::default() };
    }
    if *l != before {
        parts::theme(ui.ctx(), l);
        q.save();
    }
}

fn screens(ui: &mut egui::Ui, q: &mut Squad) {
    ui.strong("Quando qualcuno trasmette");
    let all = [(Auto::Everyone, "Apri subito"), (Auto::Favorites, "Solo i preferiti"), (Auto::Never, "Non aprire")];
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (a, name) in all {
            changed |= ui.selectable_value(&mut q.prefs.auto, a, name).changed();
        }
    });
    ui.weak("I preferiti si scelgono nella sezione Team.");
    changed |= ui.checkbox(&mut q.prefs.listen, "Fammi sentire subito la voce").changed();
    ui.weak("Il tuo microfono resta chiuso finché non lo apri tu.");
    let direct = ui.checkbox(&mut q.prefs.direct, "In due, collegati direttamente senza passare dal server");
    if direct.on_hover_text("L'altro computer vede il tuo indirizzo di rete.").changed() {
        changed = true;
        crate::direct::ON.store(q.prefs.direct, Relaxed);
    }
    let start = || crate::agent::autostart().is_some_and(|a| a.is_enabled().unwrap_or(false));
    let mut on = *q.autostart.get_or_insert_with(start);
    if ui.checkbox(&mut on, "Resta in attesa anche a finestra chiusa, e all'avvio del computer").changed() {
        match crate::agent::autostart().map(|a| if on { a.enable() } else { a.disable() }) {
            Some(Ok(())) => {
                q.autostart = Some(on);
                if on {
                    crate::agent::spawn();
                }
            }
            _ => q.error = Some("Non riesco a cambiare l'avvio automatico.".into()),
        }
    }
    if changed {
        q.save();
    }
}

impl Setup {
    fn profile(&mut self, ui: &mut egui::Ui, q: &mut Squad, s: Option<State>) {
        let Some((s, me)) = s.and_then(|s| s.me.clone().map(|m| (s, m))) else {
            ui.label("Per il profilo entra prima nel team, dalla sezione Team.");
            return;
        };
        let card = s.card(&me.tag).cloned().unwrap_or_default();
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(52.0, 52.0), egui::Sense::hover());
            let dot = parts::state_color(s.phase == Phase::Online, card.status);
            parts::avatar(ui.painter(), r.center(), 48.0, &me.tag, &me.name, Some(dot), &parts::colors(ui));
            ui.vertical(|ui| {
                ui.strong(&me.name);
                ui.weak(if s.team.is_empty() { &q.prefs.server } else { &s.team });
            });
        });
        ui.strong("Stato");
        let mut status = card.status;
        let mut send = pick(ui, &mut status, &Status::ALL, Status::label);
        ui.weak("Con \"Non disturbare\" non arrivano notifiche.");
        let label = ui.weak("Una frase per gli altri");
        let note = self.note.get_or_insert_with(|| card.note.clone());
        let r = ui.add(egui::TextEdit::singleline(note).char_limit(80).hint_text("In riunione fino alle 15"));
        send |= r.labelled_by(label.id).lost_focus() && *note != card.note;
        if send {
            if let Some(l) = &q.lobby {
                l.ask(Ask::Status { status, note: note.clone() });
            }
        }
        ui.separator();
        if ui.button("Esci dal team").clicked() {
            q.sign_out();
        }
    }

    fn messages(&mut self, ui: &mut egui::Ui, q: &mut Squad, s: Option<State>) {
        let look = &mut q.prefs.look;
        let mut changed = ui.checkbox(&mut look.enter, "Invio manda il messaggio").changed();
        ui.weak(if look.enter { "Con Maiusc+Invio vai a capo." } else { "Con Ctrl+Invio mandi il messaggio." });
        changed |= ui.checkbox(&mut look.preview, "Mostra il testo nelle notifiche").changed();
        if changed {
            parts::theme(ui.ctx(), look);
            q.save();
        }
        let (Some(s), Some(l)) = (s, &q.lobby) else { return };
        ui.separator();
        ui.strong("Avvisi per posta");
        if !s.office.rules.mail {
            ui.weak("Il server non ha la posta configurata.");
        } else if !s.office.email {
            ui.weak("Il tuo accesso non dice un indirizzo di posta verificato.");
        } else {
            let mail = s.office.mine.mail;
            let mut on = mail.is_some();
            let mut minutes = mail.unwrap_or(30);
            if ui.checkbox(&mut on, "Scrivimi se non leggo un messaggio e non sono collegato").changed() {
                l.prefer(|w| w.mail = on.then_some(minutes));
            }
            if on {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Dopo");
                    for (m, name) in [(5, "5 minuti"), (30, "mezz'ora"), (120, "2 ore"), (480, "8 ore")] {
                        if ui.selectable_value(&mut minutes, m, name).changed() {
                            l.prefer(|w| w.mail = Some(minutes));
                        }
                    }
                });
                ui.weak("L'avviso dice solo chi ha scritto, non cosa.");
            }
        }
    }

    fn privacy(&mut self, ui: &mut egui::Ui, q: &mut Squad, s: Option<State>) {
        let (Some(s), Some(l)) = (s, &q.lobby) else {
            ui.label("Queste scelte valgono nel team: entra prima dalla sezione Team.");
            return;
        };
        let (rules, mine) = (&s.office.rules, &s.office.mine);
        ui.strong("Cronologia sul server");
        let mut keep = mine.keep_all;
        if ruled(ui, rules.history, &mut keep, "Conserva tutte le mie conversazioni", "Cronologia") {
            l.prefer(|w| w.keep_all = keep);
        }
        if rules.history != Rule::Off {
            ui.weak(format!(
                "Serve per ritrovare i messaggi da un altro computer o dal browser. Restano {} giorni. Si può accendere anche per una sola conversazione, dal suo menu Altro.",
                rules.days
            ));
        }
        ui.separator();
        ui.strong("Cifratura completa");
        let mut on = mine.seal_all;
        if ruled(ui, rules.seal, &mut on, "Cifra tutte le mie conversazioni", "Cifratura") {
            l.prefer(|w| w.seal_all = on);
        }
        if rules.seal == Rule::Off {
            return;
        }
        ui.weak("Vale anche per chi ti scrive: il server non può leggere nulla. Il canale di tutto il team resta in chiaro. Si può accendere anche per una sola conversazione.");
        let standing = l.book(|b| (b.ring.standing(&s.office), b.code()));
        let Some((standing, code)) = standing else { return };
        if standing == seal::Standing::Elsewhere {
            alert(ui, "La cifratura è stata attivata su un altro computer. Scrivi qui il tuo codice di recupero per leggere i messaggi.");
            let label = ui.weak("Codice di recupero");
            ui.add(egui::TextEdit::singleline(&mut self.code).desired_width(f32::INFINITY)).labelled_by(label.id);
            if ui.add_enabled(!self.code.trim().is_empty(), primary(ui, "Usa questo codice")).clicked() {
                self.message = l.book(|b| b.enter_code(&self.code)).map(|r| match r {
                    Ok(()) => ("Fatto: adesso i messaggi cifrati si leggono anche qui.".into(), true),
                    Err(e) => (e, false),
                });
                self.code.clear();
            }
        }
        if let Some(c) = code.filter(|_| standing != seal::Standing::Elsewhere) {
            ui.strong("Il tuo codice di recupero");
            ui.weak("Serve per leggere i messaggi cifrati da un altro computer o dal browser. Scrivilo in un posto sicuro: se lo perdi non lo può recuperare nessuno.");
            if self.show_code {
                ui.add(egui::Label::new(RichText::new(&c).monospace().size(16.0)).selectable(true).wrap());
            }
            let mut saved = false;
            ui.horizontal_wrapped(|ui| {
                if ui.button(if self.show_code { "Nascondi" } else { "Mostra" }).clicked() {
                    self.show_code = !self.show_code;
                }
                if ui.button("Copia").clicked() {
                    ui.ctx().copy_text(c.clone());
                }
                saved = !q.prefs.code_saved && ui.add(primary(ui, "L'ho messo al sicuro")).clicked();
            });
            if saved {
                q.prefs.code_saved = true;
                q.save();
                return;
            }
        }
        let Some(l) = &q.lobby else { return };
        if self.sure {
            ui.label("Con un codice nuovo i messaggi cifrati di prima non si leggono più, e gli altri dovranno ricontrollare le cifre con te. Farlo?");
            ui.horizontal(|ui| {
                let ok = ui.add(danger("Sì, codice nuovo")).clicked();
                if ok {
                    match l.book(|b| b.new_code()) {
                        Some(Ok(a)) => {
                            l.ask(a);
                            (self.show_code, self.message) = (true, None);
                        }
                        Some(Err(e)) => self.message = Some((e, false)),
                        None => {}
                    }
                }
                if ok || ui.button("No").clicked() {
                    self.sure = false;
                }
            });
        } else if ui.button("Ho perso il codice").clicked() {
            self.sure = true;
        }
    }

    fn sound(&mut self, ui: &mut egui::Ui, q: &mut Squad) {
        if self.devices.is_none() && self.looking.is_none() {
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            self.looking = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio::devices());
                ctx.request_repaint();
            });
        }
        if let Some(d) = self.looking.as_ref().and_then(|l| l.try_recv().ok()) {
            (self.devices, self.looking) = (Some(d), None);
        }
        let (mics, speakers) = self.devices.clone().unwrap_or_default();
        let t = &mut q.prefs.sound;
        let before = t.clone();
        device(ui, "Microfono", &mics, &mut t.mic);
        device(ui, "Altoparlanti o cuffie", &speakers, &mut t.speaker);
        if ui.add_enabled(self.looking.is_none(), egui::Button::new("Cerca di nuovo")).clicked() {
            self.devices = None;
        }
        ui.strong("Riduzione del rumore");
        pick(ui, &mut t.noise, &Noise::ALL, Noise::label);
        ui.weak("Toglie ventole, tastiera e brusio. Troppo forte può rendere la voce metallica.");
        ui.checkbox(&mut t.echo, "Togli l'eco").on_hover_text("Con le cuffie si può spegnere.");
        ui.checkbox(&mut t.gain, "Volume automatico").on_hover_text("Alza chi parla piano, abbassa chi grida.");
        ui.checkbox(&mut t.low_cut, "Togli i rimbombi").on_hover_text("Colpi sulla scrivania, traffico, vento.");
        let label = ui.weak("Volume delle voci");
        let mut v = (t.volume * 100.0).round();
        if ui.add(egui::Slider::new(&mut v, 0.0..=200.0).suffix("%")).labelled_by(label.id).changed() {
            t.volume = v / 100.0;
        }
        if ui.button("Valori consigliati").clicked() {
            *t = voice::Tuning { mic: t.mic.take(), speaker: t.speaker.take(), ..Default::default() };
        }
        let cam = q.prefs.camera.clone();
        let label = ui.weak("Webcam per le chiamate");
        let first = "La prima collegata";
        let all = &q.stage.cameras;
        let text = q.prefs.camera.as_ref().and_then(|c| all.iter().find(|x| x.0 == *c)).map_or(first, |c| &c.1);
        let c = ComboBox::from_id_salt("webcam").selected_text(text).truncate().show_ui(ui, |ui| {
            ui.selectable_value(&mut q.prefs.camera, None, first);
            for (id, name) in all {
                ui.selectable_value(&mut q.prefs.camera, Some(id.clone()), name);
            }
        });
        c.response.labelled_by(label.id);
        ui.strong("Trascrizione");
        ui.weak("Per i messaggi vocali e le registrazioni. La fa questo computer: l'audio non va da nessuna parte.");
        if q.lobby.is_none() {
            q.record.tidy(None);
        }
        q.record.model(ui);
        ui.strong("Riassunto delle riunioni");
        ui.weak("Dalla trascrizione ricava decisioni e cose da fare, sempre su questo computer.");
        q.record.old(ui);
        q.record.captions(ui);
        let t = &q.prefs.sound;
        let (now, changed) = (t.clone(), *t != before || q.prefs.camera != cam);
        if changed {
            if let Some(l) = &q.lobby {
                l.tune(now.clone());
            }
            q.save();
        }
        ui.separator();
        if let Some(r) = self.trying.as_ref().and_then(|t| t.try_recv().ok()) {
            self.tried = Some(r);
        }
        ui.horizontal_wrapped(|ui| {
            let busy = matches!(self.tried, Some(voice::Rehearsal::Speak(_) | voice::Rehearsal::Listen));
            if ui.add_enabled(!busy, primary(ui, "Prova la mia voce")).clicked() {
                let (tx, rx) = mpsc::channel();
                let ctx = ui.ctx().clone();
                (self.trying, self.tried) = (Some(rx), Some(voice::Rehearsal::Speak(0.0)));
                std::thread::spawn(move || {
                    voice::rehearse(&now, |r| {
                        let _ = tx.send(r);
                        ctx.request_repaint();
                    })
                });
            }
            match &self.tried {
                Some(voice::Rehearsal::Speak(level)) => {
                    ui.label("Parla adesso…");
                    ui.add(egui::ProgressBar::new((level * 6.0).min(1.0).sqrt()).desired_width(120.0));
                }
                Some(voice::Rehearsal::Listen) => drop(ui.label("Così ti sentono gli altri.")),
                Some(voice::Rehearsal::Failed(e)) => drop(ui.label(format!("Non riesco: {e}"))),
                Some(voice::Rehearsal::Done) | None => {
                    ui.weak("Parli per 4 secondi e ti riascolti, con le scelte qui sopra.");
                }
            }
        });
    }
}

fn device(ui: &mut egui::Ui, name: &str, all: &[Named], now: &mut Option<String>) {
    let label = ui.weak(name);
    let system = "Quello del sistema";
    let text = match now {
        None => system,
        Some(n) => all.iter().find(|d| d.0 == *n).map_or("Non collegato: uso quello del sistema", |d| &d.1),
    };
    let c = ComboBox::from_id_salt(name).selected_text(text).truncate().show_ui(ui, |ui| {
        ui.selectable_value(now, None, system);
        for (id, name) in all {
            ui.selectable_value(now, Some(id.clone()), name);
        }
    });
    c.response.labelled_by(label.id);
}
