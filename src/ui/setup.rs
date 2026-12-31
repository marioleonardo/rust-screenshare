//! Le impostazioni, divise per argomento.

use super::kit::{
    alert, button, check, colors, danger, does, icon, named, pills, primary, row, strong, u, weak, Shape as Input,
};
use super::*;
use crate::audio::Named;
use crate::login::Auto;
use crate::team::{Phase, State};
use crate::voice::{self, Noise};
use gpui_kit::component::{Disableable, Sizable};
use video::chat::{Rule, Status};
use video::look::{Accent, Clock, Density, How, Look, Part, Shape, Show, Theme};
use video::team::Ask;

#[derive(Clone, Copy, Default, PartialEq)]
enum Topic {
    #[default]
    Profile,
    Devices,
    Look,
    Chat,
    Sound,
    Privacy,
    Screens,
    Keys,
    People,
    Allies,
    About,
}

const TOPICS: [(Topic, &str, &str); 11] = [
    (Topic::Profile, "Profilo", "user-round"),
    (Topic::Devices, "I miei dispositivi", "monitor-smartphone"),
    (Topic::Look, "Aspetto", "palette"),
    (Topic::Chat, "Messaggi e avvisi", "bell"),
    (Topic::Sound, "Audio", "headphones"),
    (Topic::Privacy, "Privacy", "shield"),
    (Topic::Screens, "Schermi", "monitor-up"),
    (Topic::Keys, "Scorciatoie", "keyboard"),
    (Topic::People, "Organizzazione", "building-2"),
    (Topic::Allies, "Altre aziende", "handshake"),
    (Topic::About, "Informazioni", "info"),
];

impl Setup {
    pub fn show_keys(&mut self) {
        self.topic = Topic::Keys;
    }
}

#[derive(Default)]
pub struct Setup {
    topic: Topic,
    /// I parametri della compressione, nella sezione Trasmetti.
    pub codec: bool,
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
    autostart: Option<bool>,
    /// Il dispositivo a cui si sta cambiando nome, e quello che si sta per scollegare.
    naming: Option<(String, String)>,
    cutting: Option<String>,
    pub people: super::people::People,
    pub abroad: super::abroad::Abroad,
}

impl Setup {
    /// Si passa a un altro server: quello che si stava scrivendo per questo non vale.
    pub fn other_server(&mut self) {
        (self.note, self.code, self.show_code, self.sure) = (None, String::new(), false, false);
        (self.naming, self.cutting, self.message, self.people) = (None, None, None, Default::default());
        self.abroad = Default::default();
    }
}

impl App {
    /// Cambia le preferenze e le salva.
    fn prefer(&mut self, f: impl FnOnce(&mut Prefs)) {
        f(&mut self.squad.prefs);
        self.squad.save();
    }

    fn dressed(&mut self, w: &mut Window, cx: &mut Cx, f: impl FnOnce(&mut Look)) {
        self.prefer(|p| f(&mut p.look));
        kit::dress(&self.squad.prefs.look, w, cx);
    }

    fn sounding(&mut self, f: impl FnOnce(&mut voice::Tuning)) {
        self.prefer(|p| f(&mut p.sound));
        let t = self.squad.prefs.sound.clone();
        self.squad.all().iter().for_each(|l| l.tune(t.clone()));
    }

    pub(super) fn settings_form(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let s = self.with(|l| l.state());
        let admin = s.as_ref().is_some_and(|s| s.office.admin);
        let links = s.as_ref().and_then(|s| s.office.links.clone());
        let shown = |t: Topic| match t {
            Topic::People => admin,
            Topic::Allies => links.is_some(),
            _ => true,
        };
        if !shown(self.setup.topic) {
            self.setup.topic = Topic::Profile;
        }
        let c = colors(cx);
        let wide = w.viewport_size().width > px(760.0);
        let mut list = div().flex().flex_none().gap_1().p_3().bg(c.card).border_color(c.line);
        list = if wide { list.flex_col().w(u(220.0)).h_full().border_r_1() } else { list.flex_wrap().border_b_1() };
        if wide {
            list = list.child(kit::title("Impostazioni").px_2().pb_2());
        }
        for (t, name, drawing) in TOPICS.into_iter().filter(|t| shown(t.0)) {
            let on = self.setup.topic == t;
            let ink = if on { c.accent } else { c.text };
            let b = div().id(name).role(Role::Button).aria_label(name).aria_selected(on).test_support();
            let b = b.flex().items_center().gap_2().px_3().h(u(36.0)).rounded_lg().cursor_pointer().text_color(ink);
            let b = b.when(on, |b| b.bg(c.accent.opacity(0.14)).font_weight(FontWeight::SEMIBOLD));
            let b = b.hover(move |s| s.bg(c.accent.opacity(0.08))).focusable().tab_stop(true);
            let b = b.focus_visible(move |s| s.border_2().border_color(c.accent));
            let b = b.child(icon(drawing, 17.0, ink)).child(name);
            list = list.child(b.on_click(does(cx, move |a, _, _| {
                (a.setup.topic, a.setup.message, a.editing) = (t, None, None);
                a.setup.people = Default::default();
            })));
        }
        let message = self.setup.message.clone().map(|(m, ok)| if ok { say(m) } else { alert(m, cx) });
        let error = self.squad.error.clone().map(|e| alert(e, cx));
        let page = match self.setup.topic {
            Topic::Profile => self.profile(s, w, cx),
            Topic::Devices => self.my_devices(s, w, cx),
            Topic::Look => self.looks(cx),
            Topic::Chat => self.messages(s, cx),
            Topic::Sound => self.sounds(w, cx),
            Topic::Privacy => self.privacy(s, w, cx),
            Topic::Screens => self.screens(cx),
            Topic::People => s.map_or(div(), |s| self.show_people(&s, w, cx)),
            Topic::Allies => s.zip(links.clone()).map_or(div(), |(s, k)| self.show_allies(&s, &k, w, cx)),
            Topic::Keys => self.shortcuts_form(cx),
            Topic::About => self.info(s, w, cx),
        };
        let name = TOPICS.iter().find(|t| t.0 == self.setup.topic).map_or("", |t| t.1);
        let sheet =
            kit::column().w_full().max_w(u(660.0)).p_5().gap_4().child(div().text_size(u(18.0)).child(strong(name)));
        let sheet = sheet.children(message).children(error).child(page);
        let scroll = div().id(name).flex_1().min_h_0().min_w_0().h_full().overflow_y_scroll().child(sheet);
        let all = div().size_full().flex();
        if wide { all } else { all.flex_col() }.child(list).child(scroll)
    }

    fn looks(&mut self, cx: &mut Cx) -> Div {
        let l = self.squad.prefs.look.clone();
        let mut zoom = row();
        for (step, name) in [(-10, "Più piccolo"), (10, "Più grande")] {
            let to = l.zoom.saturating_add_signed(step);
            let b = button(name).small().disabled(!Look::ZOOM.contains(&to));
            zoom = zoom.child(b.on_click(does(cx, move |a, w, cx| a.dressed(w, cx, |l| l.zoom = to))));
        }
        let zoom = zoom.child(weak(format!("{}%", l.zoom), cx));
        let theme = pills(Theme::ALL, l.theme, Theme::label, cx, |a, v, w, cx| a.dressed(w, cx, |l| l.theme = v));
        let accent = pills(Accent::ALL, l.accent, Accent::label, cx, |a, v, w, cx| a.dressed(w, cx, |l| l.accent = v));
        let space =
            pills(Density::ALL, l.density, Density::label, cx, |a, v, w, cx| a.dressed(w, cx, |l| l.density = v));
        let shape = pills(Shape::ALL, l.shape, Shape::label, cx, |a, v, w, cx| a.dressed(w, cx, |l| l.shape = v));
        let clock = pills(Clock::ALL, l.clock, Clock::label, cx, |a, v, w, cx| a.dressed(w, cx, |l| l.clock = v));
        let mut parts = kit::column().gap_2();
        for p in Part::ALL {
            let on = l.shows(*p);
            parts = parts.child(check(p.label(), on, cx, move |a, on, w, cx| a.dressed(w, cx, |l| l.set(*p, on))));
        }
        let again = button("Torna com'era all'inizio").on_click(does(cx, |a, w, cx| {
            a.dressed(w, cx, |l| *l = Look { enter: l.enter, show: l.show, ..Look::default() })
        }));
        kit::column()
            .gap_4()
            .child(part("Tema", theme))
            .child(part("Colore", accent))
            .child(part("Spazio", space))
            .child(part("Grandezza", zoom))
            .child(part("Messaggi", shape))
            .child(part("Ora", clock))
            .child(part("Cosa mostrare", parts))
            .child(row().child(again))
    }

    fn screens(&mut self, cx: &mut Cx) -> Div {
        let p = self.squad.prefs.clone();
        let name = |a| match a {
            Auto::Everyone => "Chiunque",
            Auto::Favorites => "Solo i preferiti",
            Auto::Never => "Nessuno",
        };
        let all = [Auto::Everyone, Auto::Favorites, Auto::Never];
        let auto = pills(&all, p.auto, name, cx, |a, v, _, _| a.prefer(|p| p.auto = v));
        let how = pills(&How::ALL[..3], p.how, How::label, cx, |a, v, _, _| a.prefer(|p| p.how = v));
        let start = || crate::agent::autostart().is_some_and(|a| a.is_enabled().unwrap_or(false));
        let on = *self.setup.autostart.get_or_insert_with(start);
        let listen = check("Fammi sentire subito la voce", p.listen, cx, |a, on, _, _| a.prefer(|p| p.listen = on));
        let name = "Fuori dalle room, se guarda uno solo, collegati direttamente";
        let direct = check(name, p.direct, cx, |a, on, _, _| {
            a.prefer(|p| p.direct = on);
            crate::direct::ON.store(on, Relaxed);
        });
        let name = "Resta in attesa anche a finestra chiusa, e all'avvio del computer";
        let stay = check(name, on, cx, |a, on, _, _| {
            match crate::agent::autostart().map(|x| if on { x.enable() } else { x.disable() }) {
                Some(Ok(())) => {
                    a.setup.autostart = Some(on);
                    if on {
                        crate::agent::spawn();
                    }
                }
                _ => a.squad.error = Some("Non riesco a cambiare l'avvio automatico.".into()),
            }
        });
        kit::column()
            .gap_4()
            .child(
                part("Avvisami quando trasmette", auto).child(weak("I preferiti si scelgono nella sezione Team.", cx)),
            )
            .child(part("Come si apre", how).child(weak("In ogni room si può scegliere altro.", cx)))
            .child(
                kit::column()
                    .gap_1()
                    .child(listen)
                    .child(weak("Il tuo microfono resta chiuso finché non lo apri tu.", cx)),
            )
            .child(
                kit::column().gap_1().child(direct).child(weak("L'altro computer vede il tuo indirizzo di rete.", cx)),
            )
            .child(stay)
    }

    fn profile(&mut self, s: Option<State>, w: &mut Window, cx: &mut Cx) -> Div {
        let mut page = kit::column().gap_4();
        let Some((s, me)) = s.and_then(|s| s.me.clone().map(|m| (s, m))) else {
            return page.child(say("Per il profilo entra prima nel team, dalla sezione Team."));
        };
        let card = s.card(&me.tag).cloned().unwrap_or_default();
        let dot = kit::state_color(s.phase == Phase::Online, card.status);
        let team = if s.team.is_empty() { self.squad.prefs.site.server.clone() } else { s.team.clone() };
        let names = div().child(strong(me.name.clone())).child(weak(team, cx));
        let face = kit::person(&me.tag, &me.name, 52.0, Some(dot), cx);
        page = page.child(div().flex().items_center().gap_4().child(face).child(names));
        let status = pills(&Status::ALL, card.status, Status::label, cx, |a, v, _, _| a.tell(Some(v)));
        let note = self.setup.note.get_or_insert_with(|| card.note.clone()).clone();
        let changed = note != card.note;
        let hint = "In riunione fino alle 15".into();
        let shape = Input { hint, most: 80, enter: Some(kit::run(|a, _, _| a.tell(None))), ..Input::default() };
        let field = self.field("frase", "Una frase per gli altri", &note, shape, w, cx, |a, t| a.setup.note = Some(t));
        let save = button("Salva").disabled(!changed).on_click(does(cx, |a, _, _| a.tell(None)));
        let line = div().flex().w_full().gap_2().child(div().flex_1().child(field)).child(save);
        page.child(part("Stato", status).child(weak("Con \"Non disturbare\" non arrivano notifiche.", cx)))
            .child(named("Una frase per gli altri", line, cx).w_full())
            .child(kit::line(cx))
            .child(row().child(button("Esci dal team").on_click(does(cx, |a, _, _| a.sign_out()))))
    }

    fn my_devices(&mut self, s: Option<State>, w: &mut Window, cx: &mut Cx) -> Div {
        let mut page = kit::column().gap_3();
        let Some(s) = s.filter(|s| s.phase == Phase::Online) else {
            return page.child(say("I tuoi dispositivi si vedono quando sei collegato al team."));
        };
        if s.level < 2 {
            return page.child(say("Questo server è di una versione che non tiene l'elenco dei dispositivi."));
        }
        page = page.child(weak("I computer e i browser da cui entri. Se ne perdi uno, scollegalo da qui.", cx));
        let how = "Inquadra il codice col telefono e accedi: vale come secondo dispositivo, anche in chiamata.";
        let link = relay::client::site_url(&self.squad.prefs.site.server) + "?entra";
        let text = kit::column().flex_1().min_w_0().gap_1().child(strong("Aggiungi il telefono")).child(weak(how, cx));
        let phone = div().flex().items_center().gap_3().child(text).children(super::cast::qr(&link));
        page = page.child(kit::panel(cx).child(phone));
        for d in &s.office.devices {
            let id = d.id.clone();
            let mut card = kit::panel(cx).id(SharedString::from(id.clone())).flex().flex_col().gap_2();
            if let Some((_, now)) = self.setup.naming.clone().filter(|n| n.0 == id) {
                let save = |a: &mut App| {
                    let Some((device, name)) = a.setup.naming.take() else { return };
                    a.with(|l| l.ask(Ask::Rename { device, name }));
                };
                let enter = Some(kit::run(move |a, _, _| save(a)));
                let shape = Input { most: 40, focus: true, enter, ..Input::default() };
                let field = self.field("nome-dispositivo", "Nome del dispositivo", &now, shape, w, cx, |a, t| {
                    if let Some(n) = &mut a.setup.naming {
                        n.1 = t;
                    }
                });
                let ok = primary("Salva").disabled(now.trim().is_empty()).on_click(does(cx, move |a, _, _| save(a)));
                let no = button("Annulla").on_click(does(cx, |a, _, _| a.setup.naming = None));
                let line = div().flex().w_full().gap_2().child(div().flex_1().child(field)).child(ok).child(no);
                page = page.child(card.child(line));
                continue;
            }
            let kind = if d.web { "Browser" } else { "Computer" };
            let when = match (d.here, d.online) {
                (true, _) => "è questo".into(),
                (_, true) => "collegato adesso".into(),
                _ => format!("visto {}", super::talk::local(d.seen * 1000).strftime("%d/%m/%Y")),
            };
            let icon = icon(if d.web { "globe" } else { "monitor" }, 20.0, colors(cx).soft);
            let text = div().flex_1().min_w_0().child(strong(d.name.clone()));
            let text = text.child(weak(format!("{kind}, {when} · codice {}", d.code()), cx));
            let (key, name) = (id.clone(), d.name.clone());
            let change = button("Cambia nome").small().on_click(does(cx, move |a, _, _| {
                (a.setup.naming, a.setup.cutting) = (Some((key.clone(), name.clone())), None);
            }));
            let mut line = div().flex().items_center().gap_3().child(icon).child(text).child(change);
            if !d.here {
                let key = id.clone();
                let cut = danger("Scollega").small();
                line = line.child(cut.on_click(does(cx, move |a, _, _| a.setup.cutting = Some(key.clone()))));
            }
            card = card.child(line);
            if self.setup.cutting.as_ref() == Some(&id) {
                let why = "Per rientrare da lì servirà di nuovo la password. Le chat già salvate su quel computer restano sul suo disco.";
                let yes = danger("Sì, scollegalo").on_click(does(cx, move |a, _, _| {
                    a.setup.cutting = None;
                    a.with(|l| l.ask(Ask::Unplug { device: id.clone() }));
                }));
                let no = button("No").on_click(does(cx, |a, _, _| a.setup.cutting = None));
                card = card.child(weak(why, cx)).child(row().child(yes).child(no));
            }
            page = page.child(card);
        }
        page
    }

    /// Dice agli altri lo stato e la frase.
    fn tell(&mut self, status: Option<Status>) {
        let note = self.setup.note.clone().unwrap_or_default();
        self.with(|l| {
            let s = l.state();
            let now = s.me.as_ref().and_then(|m| s.card(&m.tag)).map_or(Status::Free, |c| c.status);
            l.ask(Ask::Status { status: status.unwrap_or(now), note });
        });
    }

    fn messages(&mut self, s: Option<State>, cx: &mut Cx) -> Div {
        let l = self.squad.prefs.look.clone();
        let enter = check("Invio manda il messaggio", l.enter, cx, |a, on, w, cx| a.dressed(w, cx, |l| l.enter = on));
        let how = if l.enter { "Con Maiusc+Invio vai a capo." } else { "Con Ctrl+Invio mandi il messaggio." };
        let show = pills(Show::ALL, l.show, Show::label, cx, |a, v, w, cx| a.dressed(w, cx, |l| l.show = v));
        let show = kit::column().gap_2().child(strong("Cosa si vede nelle notifiche")).child(show.flex_wrap());
        let page = kit::column().gap_4();
        let page = page.child(kit::column().gap_1().child(enter).child(weak(how, cx))).child(show);
        let Some(s) = s else { return page };
        let mut mail = kit::column().gap_2().child(strong("Avvisi per posta"));
        if !s.office.rules.mail {
            mail = mail.child(weak("Il server non ha la posta configurata.", cx));
        } else if !s.office.email {
            mail = mail.child(weak("Il tuo accesso non dice un indirizzo di posta verificato.", cx));
        } else {
            let now = s.office.mine.mail;
            let name = "Scrivimi se non leggo un messaggio e non sono collegato";
            mail = mail.child(check(name, now.is_some(), cx, |a, on, _, _| {
                a.with(|l| l.prefer(|w| w.mail = on.then_some(30)));
            }));
            if let Some(now) = now {
                let name = |m| match m {
                    5 => "5 minuti",
                    30 => "mezz'ora",
                    120 => "2 ore",
                    _ => "8 ore",
                };
                let after = pills(&[5, 30, 120, 480], now, name, cx, |a, m, _, _| {
                    a.with(|l| l.prefer(|w| w.mail = Some(m)));
                });
                mail = mail.child(row().child(say("Dopo")).child(after));
                mail = mail.child(weak("L'avviso dice solo chi ha scritto, non cosa.", cx));
            }
        }
        page.child(kit::line(cx)).child(mail)
    }

    fn info(&mut self, s: Option<State>, w: &mut Window, cx: &mut Cx) -> Div {
        let news = self.update().map(|v| format!("Dal tuo server si può scaricare la {v}."));
        let version = kit::column().gap_2().child(strong(format!("Rustrovo {}", video::APP)));
        let version = version.child(weak(news.unwrap_or("Non risultano versioni più nuove.".into()), cx));
        let get = self.update().map(|_| row().child(self.get_update(cx)));
        let mut facts = vec![("Finestra", format!("{:?}", w.viewport_size()))];
        if let Some(g) = w.gpu_specs() {
            facts.push(("Scheda video", format!("{} ({})", g.device_name, g.driver_name)));
        }
        if let Some(s) = s {
            let phase = match s.phase {
                Phase::Online => "collegato",
                Phase::Connecting => "si sta collegando",
                Phase::Offline(_) => "non collegato",
                Phase::Denied(_) => "rifiutato",
                Phase::Login | Phase::Cut(_) => "da rifare l'accesso",
            };
            facts.push(("Team", format!("{phase}, livello {}", s.level)));
        }
        let save = button("Salva diagnosi").on_click(does(cx, move |a, _, _| {
            a.setup.message = Some(match crate::diary::save(&facts) {
                Ok(file) => (format!("Salvata: {}", file.display()), true),
                Err(e) => (format!("Non si salva: {e}"), false),
            });
        }));
        let why = "Un file con gli ultimi errori, da mandare a chi ti aiuta. Dentro non ci sono messaggi, nomi, indirizzi né chiavi.";
        let help =
            kit::column().gap_2().child(strong("Qualcosa non va?")).child(weak(why, cx)).child(row().child(save));
        kit::column().gap_4().child(version.children(get)).child(kit::line(cx)).child(help)
    }

    /// La versione nuova che offre il server, se c'è.
    fn update(&self) -> Option<String> {
        self.with(|l| l.state().app).filter(|v| video::newer(v))
    }

    pub(super) fn get_update(&self, cx: &Cx) -> Button {
        let server = self.squad.prefs.site.server.clone();
        primary("Scarica").on_click(does(cx, move |_, _, cx| {
            if let Ok(b) = crate::login::base(&server) {
                cx.open_url(&format!("{b}/app"));
            }
        }))
    }

    /// Avvisa una volta per versione.
    pub(super) fn update_bar(&mut self, cx: &mut Cx) -> Option<Div> {
        let v = self.update().filter(|v| *v != self.squad.prefs.skip)?;
        let text = say(format!("C'è una versione nuova di Rustrovo: {v}"));
        let later = button("Non ora").small().on_click(does(cx, move |a, _, _| {
            let v = v.clone();
            a.prefer(move |p| p.skip = v);
        }));
        Some(row().px_4().py_1().child(text).child(self.get_update(cx).small()).child(later))
    }

    fn privacy(&mut self, s: Option<State>, w: &mut Window, cx: &mut Cx) -> Div {
        let mut page = kit::column().gap_4();
        let Some(s) = s else {
            return page.child(say("Queste scelte valgono nel team: entra prima dalla sezione Team."));
        };
        let (rules, mine) = (&s.office.rules, &s.office.mine);
        let name = "Conserva tutte le mie conversazioni";
        let keep = ruled(rules.history, mine.keep_all, name, "Cronologia", cx, |a, on| {
            a.with(|l| l.prefer(|w| w.keep_all = on));
        });
        let mut history = kit::column().gap_2().child(strong("Cronologia sul server")).child(keep);
        if rules.history != Rule::Off {
            history = history.child(weak(format!(
                "Serve per ritrovare i messaggi da un altro computer o dal browser. Restano {} giorni. Si può accendere anche per una sola conversazione, dal suo menu Altro.",
                rules.days
            ), cx));
        }
        let name = "Cifra tutte le mie conversazioni";
        let all = self.with(|l| l.book(|b| b.ring.all(&s.office))).flatten().unwrap_or(mine.seal_all);
        // Accesa qui: si deve poter spegnere anche se il server intanto l'ha vietata.
        let rule = if all && rules.seal == Rule::Off { Rule::Choice } else { rules.seal };
        let seal = ruled(rule, all, name, "Cifratura", cx, |a, on| {
            a.with(|l| l.prefer(|w| w.seal_all = on));
        });
        let sealed = kit::column().gap_2().child(strong("Cifratura completa")).child(seal);
        page = page.child(history).child(kit::line(cx));
        if rules.seal == Rule::Off {
            return page.child(sealed);
        }
        page = page.child(sealed.child(weak("Vale anche per chi ti scrive: il server non può leggere nulla. La chat di tutto il team resta in chiaro. Si può accendere anche per una sola conversazione.", cx)));
        let standing = self.with(|l| l.book(|b| (b.ring.standing(&s.office), b.code()))).flatten();
        let Some((standing, code)) = standing else { return page };
        let elsewhere = standing == seal::Standing::Elsewhere;
        if elsewhere {
            page = page.child(alert("La cifratura è stata attivata su un altro computer. Scrivi qui il tuo codice di recupero per leggere i messaggi.", cx));
            let code = self.setup.code.clone();
            let shape = Input::default();
            page = page.child(self.entry("codice", "Codice di recupero", &code, shape, w, cx, |a, t| a.setup.code = t));
            let use_it = primary("Usa questo codice").disabled(code.trim().is_empty());
            page = page.child(row().child(use_it.on_click(does(cx, |a, _, _| {
                let code = std::mem::take(&mut a.setup.code);
                a.setup.message = a.with(|l| l.book(|b| b.enter_code(&code))).flatten().map(|r| match r {
                    Ok(()) => ("Fatto: adesso i messaggi cifrati si leggono anche qui.".into(), true),
                    Err(e) => (e, false),
                });
            }))));
        }
        if let Some(c) = code.filter(|_| !elsewhere) {
            let show = self.setup.show_code;
            let mut part = kit::panel(cx).child(strong("Il tuo codice di recupero")).child(weak("Serve per leggere i messaggi cifrati da un altro computer o dal browser. Scrivilo in un posto sicuro: se lo perdi non lo può recuperare nessuno.", cx));
            if show {
                part = part.child(div().text_size(u(17.0)).child(kit::copyable("codice", c.clone())));
            }
            let flip = button(if show { "Nascondi" } else { "Mostra" });
            let mut foot = row().child(flip.on_click(does(cx, move |a, _, _| a.setup.show_code = !show)));
            let copy =
                button("Copia").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(c.clone())));
            foot = foot.child(copy);
            if !self.squad.prefs.site.code_saved {
                let ok = primary("L'ho messo al sicuro");
                foot = foot.child(ok.on_click(does(cx, |a, _, _| a.prefer(|p| p.site.code_saved = true))));
            }
            page = page.child(part.child(foot));
        }
        if !self.setup.sure {
            let lost = button("Ho perso il codice").on_click(does(cx, |a, _, _| a.setup.sure = true));
            return page.child(row().child(lost));
        }
        let yes = danger("Sì, codice nuovo").on_click(does(cx, |a, _, _| {
            a.setup.sure = false;
            match a.with(|l| l.book(|b| b.new_code())).flatten() {
                Some(Ok(ask)) => {
                    a.with(|l| l.ask(ask));
                    (a.setup.show_code, a.setup.message) = (true, None);
                }
                Some(Err(e)) => a.setup.message = Some((e, false)),
                None => {}
            }
        }));
        let no = button("No").on_click(does(cx, |a, _, _| a.setup.sure = false));
        page.child(say("Con un codice nuovo i messaggi cifrati di prima non si leggono più, e gli altri dovranno ricontrollare le cifre con te. Farlo?"))
            .child(row().child(yes).child(no))
    }

    fn sounds(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        if self.setup.devices.is_none() && self.setup.looking.is_none() {
            let ((tx, rx), wake) = (mpsc::channel(), self.waker.all());
            self.setup.looking = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(crate::audio::devices());
                wake();
            });
        }
        if let Some(d) = self.setup.looking.as_ref().and_then(|l| l.try_recv().ok()) {
            (self.setup.devices, self.setup.looking) = (Some(d), None);
        }
        let (mics, speakers) = self.setup.devices.clone().unwrap_or_default();
        let t = self.squad.prefs.sound.clone();
        let mic = device("Microfono", &mics, &t.mic, cx, |a, v| a.sounding(|t| t.mic = v));
        let speaker = device("Altoparlanti o cuffie", &speakers, &t.speaker, cx, |a, v| a.sounding(|t| t.speaker = v));
        let again = button("Cerca di nuovo").disabled(self.setup.looking.is_some());
        let again = again.on_click(does(cx, |a, _, _| a.setup.devices = None));
        let noise = pills(&Noise::ALL, t.noise, Noise::label, cx, |a, v, _, _| a.sounding(|t| t.noise = v));
        let explained = "Toglie ventole, tastiera e brusio. Troppo forte può rendere la voce metallica.";
        let clean = kit::column()
            .gap_2()
            .child(check("Togli l'eco", t.echo, cx, |a, on, _, _| a.sounding(|t| t.echo = on)))
            .child(check("Volume automatico", t.gain, cx, |a, on, _, _| a.sounding(|t| t.gain = on)))
            .child(check("Togli i rimbombi", t.low_cut, cx, |a, on, _, _| a.sounding(|t| t.low_cut = on)));
        let volume = (t.volume * 100.0).round();
        let volume = self.slide("volume", "Volume delle voci", volume, (0.0, 200.0, 1.0), "%", w, cx, |a, v, _| {
            a.sounding(|t| t.volume = v / 100.0)
        });
        let best = button("Valori consigliati").on_click(does(cx, |a, _, _| {
            a.sounding(|t| *t = voice::Tuning { mic: t.mic.take(), speaker: t.speaker.take(), ..Default::default() })
        }));
        let first = "La prima collegata";
        let cam = self.squad.prefs.camera.clone();
        let now = cam.as_ref().and_then(|c| self.cameras.iter().find(|x| x.0 == *c)).map_or(first, |c| &c.1);
        let one = |name: &str, id: Option<String>| {
            kit::tick(name.to_string(), id == cam, move |a, _, _| a.prefer(|p| p.camera = id.clone()))
        };
        let mut all = vec![one(first, None)];
        all.extend(self.cameras.iter().map(|(id, name)| one(name, Some(id.clone()))));
        let camera = kit::choose("Webcam per le chiamate", now.to_string(), all, cx);
        let mut page = kit::column()
            .gap_4()
            .child(mic)
            .child(speaker)
            .child(row().child(again))
            .child(part("Riduzione del rumore", noise).child(weak(explained, cx)))
            .child(clean)
            .child(volume)
            .child(self.rehearsal(cx))
            .child(row().child(best))
            .child(named("Webcam per le chiamate", camera, cx))
            .child(kit::line(cx));
        if self.squad.lobby.is_none() {
            self.record.tidy(None);
        }
        let (model, _) = self.model(cx);
        let t = "Per i messaggi vocali e le registrazioni. La fa questo computer: l'audio non va da nessuna parte.";
        page = page.child(part("Trascrizione", weak(t, cx)).child(model));
        let t = "Dalla trascrizione ricava decisioni e cose da fare, sempre su questo computer.";
        page.child(part("Riassunto delle riunioni", weak(t, cx)).children(self.old_summary(cx)))
            .children(self.captions(w, cx))
    }

    fn rehearsal(&mut self, cx: &mut Cx) -> Div {
        while let Some(r) = self.setup.trying.as_ref().and_then(|t| t.try_recv().ok()) {
            self.setup.tried = Some(r);
        }
        let busy = matches!(self.setup.tried, Some(voice::Rehearsal::Speak(_) | voice::Rehearsal::Listen));
        let go = primary("Prova la mia voce").disabled(busy).on_click(does(cx, |a, _, _| {
            let ((tx, rx), wake) = (mpsc::channel(), a.waker.all());
            let now = a.squad.prefs.sound.clone();
            (a.setup.trying, a.setup.tried) = (Some(rx), Some(voice::Rehearsal::Speak(0.0)));
            std::thread::spawn(move || {
                voice::rehearse(&now, |r| {
                    let _ = tx.send(r);
                    wake();
                })
            });
        }));
        let line = row().child(go);
        match &self.setup.tried {
            Some(voice::Rehearsal::Speak(level)) => {
                let bar = div().w(u(120.0)).child(kit::progress("voce", (level * 6.0).min(1.0).sqrt()));
                line.child(say("Parla adesso…")).child(bar)
            }
            Some(voice::Rehearsal::Listen) => line.child(say("Così ti sentono gli altri.")),
            Some(voice::Rehearsal::Failed(e)) => line.child(say(format!("Non riesco: {e}"))),
            Some(voice::Rehearsal::Done) | None => {
                line.child(weak("Parli per 4 secondi e ti riascolti, con le scelte qui sopra.", cx))
            }
        }
    }
}

fn part(name: &'static str, what: impl IntoElement) -> Div {
    kit::column().gap_2().child(strong(name)).child(what)
}

/// La regola la decide chi gestisce il server; qui si spiega e, se si può, si sceglie.
fn ruled(
    rule: Rule,
    on: bool,
    name: &'static str,
    what: &str,
    cx: &Cx,
    set: impl Fn(&mut App, bool) + 'static,
) -> AnyElement {
    match rule {
        Rule::Choice => check(name, on, cx, move |a, on, _, _| set(a, on)).into_any_element(),
        Rule::Off => weak(format!("{what}: spenta da chi gestisce il server."), cx).into_any_element(),
        Rule::On => weak(format!("{what}: sempre attiva, lo ha deciso chi gestisce il server."), cx).into_any_element(),
    }
}

fn device(
    name: &'static str,
    all: &[Named],
    now: &Option<String>,
    cx: &Cx,
    set: impl Fn(&mut App, Option<String>) + 'static,
) -> Div {
    let set = std::rc::Rc::new(set);
    let system = "Quello del sistema";
    let text = match now {
        None => system,
        Some(n) => all.iter().find(|d| d.0 == *n).map_or("Non collegato: uso quello del sistema", |d| &d.1),
    };
    let one = |name: &str, id: Option<String>| {
        let (set, on) = (set.clone(), *now == id);
        kit::tick(name.to_string(), on, move |a, _, _| set(a, id.clone()))
    };
    let mut list = vec![one(system, None)];
    list.extend(all.iter().map(|(id, name)| one(name, Some(id.clone()))));
    named(name, kit::choose(name, text.to_string(), list, cx), cx)
}
