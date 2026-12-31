//! Le impostazioni nel browser, con le stesse voci dell'app.

use crate::chat;
use crate::dom::*;
use crate::look::{change, look};
use crate::push;
use crate::team::ask;
use seal::Standing;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use video::chat::{Rule, Status};
use video::look::*;
use video::team::Ask;
use wasm_bindgen::{prelude::Closure, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    Element, HtmlElement, HtmlInputElement, HtmlSelectElement, MediaDeviceInfo, MediaDeviceKind, MediaStream,
    MediaStreamConstraints, MediaStreamTrack, Notification, NotificationOptions,
};

/// L'ultima è solo per gli amministratori.
const TOPICS: [&str; 9] = [
    "Profilo",
    "Aspetto",
    "Messaggi e avvisi",
    "Audio e webcam",
    "Privacy",
    "I miei dispositivi",
    "Scorciatoie",
    "Organizzazione",
    "Altre aziende",
];
const KEYS_TOPIC: usize = 6;

pub fn show_keys() {
    TOPIC.set((KEYS_TOPIC, false));
}

fn keys() -> Vec<Element> {
    let mac = window().navigator().platform().is_ok_and(|p| p.starts_with("Mac"));
    let row = |(keys, what): (&str, &str)| {
        let r = el("div", "row", "");
        let _ = r.append_child(&el("kbd", "", &if mac { keys.replace("Ctrl", "Cmd") } else { keys.into() }));
        let _ = r.append_child(&el("span", "", what));
        r
    };
    video::look::KEYS.into_iter().map(row).collect()
}

/// Lavoro che il browser fa sul microfono.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    pub noise: bool,
    pub echo: bool,
    pub gain: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Sound { noise: true, echo: true, gain: true }
    }
}

pub fn sound() -> Sound {
    kept("audio").unwrap_or_default()
}

/// Quale microfono e quale webcam, se non quelli del sistema.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Gear {
    pub mic: String,
    pub cam: String,
    pub blur: bool,
}

pub fn gear() -> Gear {
    kept("scelti").unwrap_or_default()
}

/// Chiede quello scelto; se non è attaccato ne va bene un altro.
pub fn choose(want: &js_sys::Object, id: &str) {
    if !id.is_empty() {
        let ideal = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&ideal, &"ideal".into(), &id.into());
        let _ = js_sys::Reflect::set(want, &"deviceId".into(), &ideal);
    }
}

/// Aprire subito gli schermi di chi trasmette.
pub fn auto() -> bool {
    kept::<u8>("auto") != Some(0)
}

thread_local! {
    static TOPIC: RefCell<(usize, bool)> = const { RefCell::new((1, false)) };
}

fn label(t: &str) -> Element {
    el("strong", "", t)
}

fn hint(t: &str) -> Element {
    el("span", "hint", t)
}

pub fn check(name: &str, on: bool, f: impl Fn(bool) + 'static) -> Element {
    let l = el("label", "check", "");
    let i = el("input", "", "");
    let _ = i.set_attribute("type", "checkbox");
    i.unchecked_ref::<HtmlInputElement>().set_checked(on);
    let c = i.clone();
    click(&i, move || f(c.unchecked_ref::<HtmlInputElement>().checked()));
    let _ = l.append_child(&i);
    let _ = l.append_with_str_1(name);
    l
}

fn pick<T: PartialEq + Copy + 'static>(
    now: T,
    all: &[T],
    name: impl Fn(T) -> &'static str,
    set: impl Fn(T) + Clone + 'static,
) -> Element {
    let row = el("div", "chips", "");
    for v in all.iter().copied() {
        let set = set.clone();
        let b = button("", name(v), move || {
            set(v);
            draw();
        });
        let _ = b.set_attribute("aria-pressed", if v == now { "true" } else { "false" });
        let _ = row.append_child(&b);
    }
    row
}

pub fn draw() {
    let (o, me, _) = chat::office();
    let shown = |i: usize| match i {
        7 => o.admin,
        8 => o.links.is_some(),
        _ => true,
    };
    let now = TOPIC.with_borrow(|t| if shown(t.0) { t.0 } else { 0 });
    let topics = TOPICS.iter().enumerate().filter(|t| shown(t.0)).map(|(i, t)| {
        let b = button("", t, move || {
            TOPIC.set((i, false));
            text("sstate", "");
            draw();
        });
        let _ = b.set_attribute("aria-pressed", if i == now { "true" } else { "false" });
        b
    });
    fill(&get("topics"), topics);
    // Chi sta scrivendo un codice o una frase non deve perderli.
    let busy = document().active_element().is_some_and(|a| a.tag_name() == "INPUT" && a.id().starts_with("s-"));
    if busy && get::<HtmlElement>("topic").get_attribute("data-n") == Some(now.to_string()) {
        return;
    }
    let _ = get::<HtmlElement>("topic").set_attribute("data-n", &now.to_string());
    let all = match now {
        0 => profile(),
        1 => looks(),
        2 => messages(),
        3 => audio(),
        5 => devices(),
        KEYS_TOPIC => keys(),
        7 => crate::people::draw(),
        8 => o.links.as_ref().map_or(vec![], |k| crate::abroad::draw(k, &me.tag, chat::everybody())),
        _ => privacy(),
    };
    fill(&get("topic"), all);
}

fn looks() -> Vec<Element> {
    let l = look();
    let step = |name: &str, n: i32| {
        button("", name, move || {
            change(|l| l.zoom = l.zoom.saturating_add_signed(n).clamp(*Look::ZOOM.start(), *Look::ZOOM.end()));
            draw();
        })
    };
    let size = el("div", "chips", "");
    let _ = size.append_child(&step("Più piccolo", -10));
    let _ = size.append_child(&step("Più grande", 10));
    let _ = size.append_child(&hint(&format!("{}%", l.zoom)));
    let mut out = vec![
        label("Tema"),
        pick(l.theme, Theme::ALL, Theme::label, |v| change(|l| l.theme = v)),
        label("Colore"),
        pick(l.accent, Accent::ALL, Accent::label, |v| change(|l| l.accent = v)),
        label("Spazio"),
        pick(l.density, Density::ALL, Density::label, |v| change(|l| l.density = v)),
        label("Grandezza"),
        size,
        label("Messaggi"),
        pick(l.shape, Shape::ALL, Shape::label, |v| change(|l| l.shape = v)),
        label("Ora"),
        pick(l.clock, Clock::ALL, Clock::label, |v| change(|l| l.clock = v)),
        label("Cosa mostrare"),
    ];
    out.extend(Part::ALL.iter().copied().map(|p| check(p.label(), l.shows(p), move |on| change(|l| l.set(p, on)))));
    out.push(button("", "Torna com'era all'inizio", || {
        change(|l| *l = Look { enter: l.enter, show: l.show, ..Look::default() });
        draw();
    }));
    out
}

fn profile() -> Vec<Element> {
    let (o, me, _) = chat::office();
    if me.tag.is_empty() {
        return vec![hint("Per il profilo entra prima nel team, dalla sezione Team.")];
    }
    let card = o.cards.iter().find(|c| c.tag == me.tag).cloned().unwrap_or_default();
    let note = el("input", "", "");
    note.set_id("s-note");
    for (k, v) in
        [("maxlength", "80"), ("placeholder", "In riunione fino alle 15"), ("aria-label", "Una frase per gli altri")]
    {
        let _ = note.set_attribute(k, v);
    }
    note.unchecked_ref::<HtmlInputElement>().set_value(&card.note);
    let status = card.status;
    let save = button("", "Salva la frase", move || {
        ask(Ask::Status { status, note: value("s-note") });
        text("sstate", "Salvata.");
    });
    let mut all = vec![
        label(&me.name),
        label("Stato"),
        pick(status, &Status::ALL, Status::label, |status| ask(Ask::Status { status, note: value("s-note") })),
        hint("Con \"Non disturbare\" non arrivano notifiche."),
        hint("Una frase per gli altri"),
        note,
        save,
        check("Apri subito gli schermi di chi trasmette", auto(), |on| {
            keep("auto", &(on as u8));
            crate::team::update();
        }),
    ];
    if push::can_install() {
        all.push(button("", "Installa Rustrovo su questo dispositivo", push::install));
    }
    let v = crate::team::app();
    if !v.is_empty() {
        let a = el("a", "", &format!("Scarica Rustrovo {v} per computer"));
        let _ = a.set_attribute("href", "/app");
        all.push(a);
    }
    all
}

/// Il codice da inquadrare per entrare anche dal telefono. Dice solo dove andare: l'accesso si fa là.
fn phone() -> Element {
    let card = el("div", "device", "");
    let _ = card.append_child(&label("Aggiungi il telefono"));
    let _ = card.append_child(&hint("Inquadra il codice e accedi: vale come secondo dispositivo, anche in chiamata."));
    if let Ok(code) = qrcode::QrCode::new(format!("{}?entra", crate::team::origin())) {
        let n = code.width();
        let dark = code.to_colors().into_iter().enumerate().filter(|(_, c)| *c == qrcode::Color::Dark);
        let d: String = dark.map(|(i, _)| format!("M{} {}h1v1h-1z", i % n + 4, i / n + 4)).collect();
        let make = |tag| document().create_element_ns(Some("http://www.w3.org/2000/svg"), tag).unwrap();
        let (svg, path) = (make("svg"), make("path"));
        let _ = path.set_attribute("d", &d);
        for (k, v) in [
            ("viewBox", format!("0 0 {0} {0}", n + 8).as_str()),
            ("class", "qr"),
            ("role", "img"),
            ("aria-label", "Codice da inquadrare"),
        ] {
            let _ = svg.set_attribute(k, v);
        }
        let _ = svg.append_child(&path);
        let _ = card.append_child(&svg);
    }
    card
}

/// I computer e i browser da cui si entra.
fn devices() -> Vec<Element> {
    let (o, me, _) = chat::office();
    if me.tag.is_empty() {
        return vec![hint("I tuoi dispositivi si vedono quando sei collegato al team.")];
    }
    let mut out = vec![hint("I computer e i browser da cui entri. Se ne perdi uno, scollegalo da qui.")];
    out.push(phone());
    for d in o.devices {
        let when = match (d.here, d.online) {
            (true, _) => "è questo".into(),
            (_, true) => "collegato adesso".into(),
            _ => {
                let day = js_sys::Date::new(&JsValue::from_f64(d.seen as f64 * 1000.0));
                format!("visto {}/{}/{}", day.get_date(), day.get_month() + 1, day.get_full_year())
            }
        };
        let kind = if d.web { "Browser" } else { "Computer" };
        let card = el("div", "device", "");
        let _ = card.append_child(&label(&d.name));
        let _ = card.append_child(&hint(&format!("{kind}, {when} · codice {}", d.code())));
        let row = el("div", "chips", "");
        let (device, name) = (d.id.clone(), d.name.clone());
        let _ = row.append_child(&button("", "Cambia nome", move || {
            let new = web_sys::window().unwrap().prompt_with_message_and_default("Nome del dispositivo", &name);
            if let Some(name) = new.ok().flatten().filter(|n| !n.trim().is_empty()) {
                ask(Ask::Rename { device: device.clone(), name });
            }
        }));
        if !d.here {
            let (device, name) = (d.id, d.name);
            let _ = row.append_child(&button("danger", "Scollega", move || {
                let q = format!("Scollegare {name}? Per rientrare da lì servirà di nuovo la password. Le chat già salvate su quel computer restano sul suo disco.");
                if web_sys::window().unwrap().confirm_with_message(&q).unwrap_or(false) {
                    ask(Ask::Unplug { device: device.clone() });
                }
            }));
        }
        let _ = card.append_child(&row);
        out.push(card);
    }
    out
}

fn messages() -> Vec<Element> {
    let l = look();
    let mut out = vec![
        check("Invio manda il messaggio", l.enter, |on| change(|l| l.enter = on)),
        hint("Altrimenti lo manda Ctrl+Invio."),
    ];
    if push::offered() {
        out.push(check("Notifiche del browser", push::wanted(), |on| {
            keep("avvisi", &(on as u8));
            spawn_local(async move {
                if let Ok(p) = Notification::request_permission().map(JsFuture::from).ok().filter(|_| on).ok_or(()) {
                    let _ = p.await;
                }
                push::renew();
                draw();
            });
        }));
        out.push(hint(&push::story()));
        out.push(label("Cosa si vede"));
        out.push(pick(l.show, Show::ALL, Show::label, |show| {
            change(|l| l.show = show);
            push::renew();
        }));
    }
    let (o, me, _) = chat::office();
    if me.tag.is_empty() {
        return out;
    }
    out.push(label("Avvisi per posta"));
    if !o.rules.mail {
        out.push(hint("Il server non ha la posta configurata."));
    } else if !o.email {
        out.push(hint("Il tuo accesso non dice un indirizzo di posta verificato."));
    } else {
        let now = o.mine.mail;
        out.push(check("Scrivimi se non leggo un messaggio e non sono collegato", now.is_some(), |on| {
            chat::prefer(|w| w.mail = on.then_some(30));
            draw();
        }));
        if let Some(m) = now {
            let name = |m| match m {
                5 => "5 minuti",
                30 => "Mezz'ora",
                120 => "2 ore",
                _ => "8 ore",
            };
            out.push(pick(m, &[5, 30, 120, 480], name, |m| chat::prefer(|w| w.mail = Some(m))));
            out.push(hint("L'avviso dice solo chi ha scritto, non cosa."));
        }
    }
    out
}

fn audio() -> Vec<Element> {
    let s = sound();
    let set = |f: fn(&mut Sound, bool)| {
        move |on| {
            let mut s = sound();
            f(&mut s, on);
            keep("audio", &s);
            text("sstate", "Vale dalla prossima volta che apri il microfono.");
        }
    };
    let (mics, cams) = (el("div", "stack", ""), el("div", "stack", ""));
    let show = (mics.clone(), cams.clone());
    spawn_local(async move {
        let _ = list(&show.0, &show.1).await;
    });
    vec![
        label("Microfono"),
        mics,
        check("Riduzione del rumore", s.noise, set(|s, on| s.noise = on)),
        check("Togli l'eco", s.echo, set(|s, on| s.echo = on)),
        check("Volume automatico", s.gain, set(|s, on| s.gain = on)),
        hint("Qui ci pensa il browser. Nell'app si sceglie anche quanto."),
        label("Webcam"),
        cams,
        check("Sfoca lo sfondo", gear().blur, |on| {
            keep("scelti", &Gear { blur: on, ..gear() });
            text("sstate", "Vale dalla prossima volta che accendi la webcam.");
        }),
        hint("Lo fa il tuo computer: l'immagine della stanza non esce da qui."),
    ]
}

/// Gli apparecchi attaccati. I nomi il browser li dice solo dopo aver dato il permesso.
async fn list(mics: &Element, cams: &Element) -> Result<(), JsValue> {
    let media = web_sys::window().unwrap().navigator().media_devices()?;
    let all = js_sys::Array::from(&JsFuture::from(media.enumerate_devices()?).await?);
    let all: Vec<MediaDeviceInfo> = all.iter().map(|d| d.unchecked_into()).collect();
    let now = gear();
    for (to, kind, id, cam) in
        [(mics, MediaDeviceKind::Audioinput, now.mic, false), (cams, MediaDeviceKind::Videoinput, now.cam, true)]
    {
        let found: Vec<_> = all.iter().filter(|d| d.kind() == kind).collect();
        if found.iter().any(|d| d.label().is_empty()) {
            let b = button("", "Mostra quelli collegati", move || {
                spawn_local(async move {
                    let ask = MediaStreamConstraints::new();
                    if cam {
                        ask.set_video(&JsValue::TRUE)
                    } else {
                        ask.set_audio(&JsValue::TRUE)
                    }
                    let asked = web_sys::window().unwrap().navigator().media_devices();
                    let Ok(got) = asked.and_then(|m| m.get_user_media_with_constraints(&ask)) else { return };
                    if let Ok(s) = JsFuture::from(got).await {
                        // Serviva solo il permesso.
                        for t in s.unchecked_into::<MediaStream>().get_tracks() {
                            t.unchecked_into::<MediaStreamTrack>().stop();
                        }
                    }
                    draw();
                })
            });
            fill(to.unchecked_ref(), [b]);
            continue;
        }
        let s: HtmlSelectElement = el("select", "", "").unchecked_into();
        let _ = s.set_attribute("aria-label", if cam { "Webcam" } else { "Microfono" });
        let ids: Vec<String> = std::iter::once(String::new()).chain(found.iter().map(|d| d.device_id())).collect();
        let _ = s.append_child(&el("option", "", "Quello del sistema"));
        for d in &found {
            let _ = s.append_child(&el("option", "", &d.label()));
        }
        s.set_selected_index(ids.iter().position(|i| *i == id).unwrap_or(0) as i32);
        let k = s.clone();
        let c = Closure::<dyn FnMut()>::new(move || {
            let id = ids.get(k.selected_index().max(0) as usize).cloned().unwrap_or_default();
            keep("scelti", &if cam { Gear { cam: id, ..gear() } } else { Gear { mic: id, ..gear() } });
            text("sstate", "Vale dalla prossima volta che lo accendi.");
        });
        s.set_onchange(Some(c.into_js_value().unchecked_ref()));
        fill(to.unchecked_ref(), [s.into()]);
    }
    Ok(())
}

fn ruled(out: &mut Vec<Element>, r: Rule, name: &str, what: &str, on: bool, f: impl Fn(bool) + 'static) {
    out.push(match r {
        Rule::Choice => check(name, on, f),
        Rule::Off => hint(&format!("{what}: spenta da chi gestisce il server.")),
        Rule::On => hint(&format!("{what}: sempre attiva, lo ha deciso chi gestisce il server.")),
    });
}

fn privacy() -> Vec<Element> {
    let (o, me, standing) = chat::office();
    if me.tag.is_empty() {
        return vec![hint("Queste scelte valgono nel team: entra prima dalla sezione Team.")];
    }
    let mut out = vec![label("Cronologia sul server")];
    ruled(&mut out, o.rules.history, "Conserva tutte le mie conversazioni", "Cronologia", o.mine.keep_all, |on| {
        chat::prefer(|w| w.keep_all = on)
    });
    if o.rules.history != Rule::Off {
        let t = format!("Serve per ritrovare i messaggi da un altro computer o dal browser. Restano {} giorni. Si può accendere anche per una sola conversazione, dal suo menu Altro.", o.rules.days);
        out.push(hint(&t));
    }
    out.push(label("Cifratura completa"));
    // Accesa qui: si deve poter spegnere anche se il server intanto l'ha vietata.
    let all = chat::seals_all();
    let rule = if all && o.rules.seal == Rule::Off { Rule::Choice } else { o.rules.seal };
    ruled(&mut out, rule, "Cifra tutte le mie conversazioni", "Cifratura", all, |on| chat::prefer(|w| w.seal_all = on));
    if o.rules.seal == Rule::Off {
        return out;
    }
    out.push(hint(
        "Vale anche per chi ti scrive: il server non può leggere nulla. La chat di tutto il team resta in chiaro.",
    ));
    let stay = || checked("s-stay");
    let remember = check("Ricorda il codice in questo browser", false, |_| {});
    if let Some(i) = remember.first_element_child() {
        i.set_id("s-stay");
    }
    match standing {
        Standing::Elsewhere => {
            let i = el("input", "", "");
            i.set_id("s-code");
            for (k, v) in
                [("aria-label", "Codice di recupero"), ("autocomplete", "off"), ("placeholder", "Codice di recupero")]
            {
                let _ = i.set_attribute(k, v);
            }
            out.push(hint("Scrivi il codice di recupero che hai creato nell'app: serve per leggere e scrivere i messaggi cifrati."));
            out.push(i);
            out.push(remember);
            out.push(button("primary", "Usa questo codice", move || {
                let r = chat::enter_code(&value("s-code"), stay());
                text(
                    "sstate",
                    &r.err().unwrap_or_else(|| "Fatto: adesso i messaggi cifrati si leggono anche qui.".into()),
                );
                let _ = document().active_element().map(|a| a.unchecked_into::<HtmlElement>().blur());
                draw();
            }));
        }
        Standing::Missing => {
            out.push(hint("Non hai ancora un codice di recupero. Se usi anche l'app, lo crea lei al primo accesso."));
            out.push(remember);
            out.push(button("primary", "Crea il mio codice", move || {
                chat::new_code(stay());
                TOPIC.with_borrow_mut(|t| t.1 = true);
                draw();
            }));
        }
        _ => {
            if let Some(c) = chat::code() {
                let open = TOPIC.with_borrow(|t| t.1);
                out.push(label("Il tuo codice di recupero"));
                out.push(hint("Scrivilo in un posto sicuro: se lo perdi non lo può recuperare nessuno."));
                if open {
                    out.push(el("code", "", &c));
                }
                out.push(button("", if open { "Nascondi" } else { "Mostra" }, move || {
                    TOPIC.with_borrow_mut(|t| t.1 = !open);
                    draw();
                }));
            }
        }
    }
    if standing == Standing::Elsewhere {
        out.push(button("", "Ho perso il codice", move || {
            let q = "Con un codice nuovo i messaggi cifrati di prima non si leggono più, e gli altri dovranno ricontrollare le cifre con te. Farlo?";
            if web_sys::window().unwrap().confirm_with_message(q).unwrap_or(false) {
                chat::new_code(stay());
                TOPIC.with_borrow_mut(|t| t.1 = true);
                draw();
            }
        }));
    }
    out
}

/// Se il browser è iscritto agli avvisi, ci pensa il server.
pub fn notify(n: Note) {
    if push::on() || !push::wanted() {
        return;
    }
    let n = look().show.dress(n);
    let o = NotificationOptions::new();
    o.set_body(&n.text);
    let _ = Notification::new_with_options(&n.title, &o);
}
