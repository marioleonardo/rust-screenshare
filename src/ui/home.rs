//! Le sezioni, e i moduli per trasmettere e per guardare.

use super::kit::{button, does, hint, named, pill, pills, primary, run, tick, u, weak, Item, Shape};
use super::*;
use crate::receiver;
use gpui_kit::component::{Disableable, Sizable};
use relay::client::percent_decode;
use video::{Codec, Preset};

/// Accetta un indirizzo semplice o l'intero link copiato da chi trasmette.
pub fn parse_link(text: &str, room: &str, pin: &str) -> (String, String, String) {
    let (address, hash) = text.trim().split_once('#').unwrap_or((text.trim(), ""));
    let get = |k: &str| hash.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(percent_decode);
    let room = get("stanza").unwrap_or(room.into());
    (address.trim_end_matches('/').into(), room, get("pin").unwrap_or(pin.into()))
}

fn wide(name: &'static str, ready: bool) -> Button {
    primary(name).disabled(!ready).w_full().h(u(44.0))
}

impl App {
    pub(super) fn show_home(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let page = div().size_full().flex().flex_col();
        if self.tab == Tab::Chat {
            // La chat scorre per conto suo, e arriva fino ai bordi.
            return page.child(self.show_chat(w, cx));
        }
        let inside = match self.tab {
            Tab::Team | Tab::Chat => self.team_form(w, cx).into_any_element(),
            Tab::Calendar => self.calendar(w, cx).into_any_element(),
            Tab::Cast => self.cast_form(w, cx).into_any_element(),
            Tab::Watch => self.watch_form(w, cx).into_any_element(),
            Tab::Settings => return page.child(self.settings_form(w, cx)),
        };
        let most = if self.tab == Tab::Calendar { 960.0 } else { 660.0 };
        let sheet = kit::column().w_full().max_w(u(most)).p_5().gap_4().child(kit::title(self.tab.label()));
        let sheet = sheet.children(self.notice.clone().map(|n| kit::alert(n, cx))).child(inside);
        let scroll = div().id(("pagina", self.tab as usize)).flex_1().min_h_0().overflow_y_scroll();
        let page = page.child(scroll.child(div().w_full().flex().justify_center().child(sheet)));
        let foot = match self.tab {
            Tab::Cast => self.cast_button(cx),
            Tab::Watch => {
                let ready = !self.settings.watch_address.trim().is_empty();
                div().child(wide("Entra", ready).on_click(does(cx, |a, _, _| a.start_watch())))
            }
            _ => return page,
        };
        let foot = foot.w_full().max_w(u(660.0)).px_5().py_3();
        page.child(
            div().flex_none().flex().justify_center().border_t_1().border_color(kit::colors(cx).line).child(foot),
        )
    }

    fn cast_form(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let now = self.choices.get(self.choice).map_or("Cerco gli schermi…".into(), |c| c.label.clone());
        let all = self.choices.iter().enumerate();
        let all = all.map(|(i, c)| tick(c.label.clone(), i == self.choice, move |a, _, _| a.choice = i)).collect();
        let source = kit::choose("Cosa mostrare", now, all, cx);
        let again = button("Aggiorna").disabled(self.scan.is_some()).on_click(does(cx, |a, _, _| a.rescan()));
        let mut form = kit::column().gap_4().child(named("Cosa mostrare", kit::row().child(source).child(again), cx));

        let sound = kit::check("Audio del computer", self.settings.sound, cx, |a, on, _, _| a.settings.sound = on);
        let mut extra = kit::row().gap_4().child(sound);
        if !self.cameras.is_empty() {
            let now = self.settings.camera.clone();
            extra = extra.child(camera_menu(&self.cameras, &now, cx, |a, id| a.settings.camera = id));
        }
        form = form.child(extra);

        let mut presets = kit::row();
        for p in Preset::ALL {
            let on = self.settings.params == p.params();
            presets = presets.child(pill(p.label(), on, cx, move |a, _, _| a.settings.params = p.params()));
        }
        form = form.child(named("Ottimizza per", presets, cx));
        let p = &self.settings.params;
        let title = format!("Compressione: {}, {} fps", p.codec.label(), p.fps);
        let open = self.setup.codec;
        let arrow = kit::icon(if open { "chevron-down" } else { "chevron-right" }, 16.0, kit::colors(cx).soft);
        let more = Button::new("compressione").ghost().icon(arrow).label(title);
        form = form.child(kit::row().child(more.on_click(does(cx, move |a, _, _| a.setup.codec = !open))));
        if open {
            form = form.child(self.params_form(w, cx));
        }

        let (online, s) = (self.squad.online(), &self.settings);
        let now = match (s.team && online, s.remote) {
            (true, _) => 0,
            (_, false) => 1,
            _ => 2,
        };
        let all: &[u8] = if online { &[0, 1, 2] } else { &[1, 2] };
        let name = |v| ["Team", "Rete locale", "Server"][v as usize];
        let wh = pills(all, now, name, cx, |a, v, _, _| match v {
            0 => a.settings.team = true,
            _ => (a.settings.team, a.settings.remote) = (false, v == 2),
        });
        form = form.child(named("Dove", wh, cx));
        if self.to_team() {
            return form.children(self.audience(cx));
        }
        if self.settings.remote {
            let s = self.settings.clone();
            let shape = hint("https://esempio.it");
            form = form
                .child(
                    self.entry("server", "Indirizzo del server", &s.server, shape, w, cx, |a, t| a.settings.server = t),
                )
                .child(self.entry("stanza", "Stanza", &s.room, short(), w, cx, |a, t| a.settings.room = t));
            let key = self.key.clone();
            let shape = Shape { secret: true, ..hint("Solo se richiesta") };
            if !s.key_for.is_empty() && s.key_for == s.server.trim() {
                let forget = button("Dimentica").small().on_click(does(cx, |a, _, _| a.forget_key()));
                let line = kit::row().child(say("Salvata nel portachiavi di questo computer")).child(forget);
                form = form.child(named("Chiave del server", line, cx));
            } else {
                form = form.child(self.entry("chiave", "Chiave del server", &key, shape, w, cx, |a, t| a.key = t));
                if !key.trim().is_empty() {
                    let keep =
                        kit::check("Ricordala nel portachiavi", self.keep_key, cx, |a, on, _, _| a.keep_key = on);
                    form = form.child(keep);
                }
            }
        }
        let pin = self.pin.clone();
        form.child(self.entry("pin", "PIN per chi guarda", &pin, short(), w, cx, |a, t| a.pin = t))
    }

    /// Perché non si può ancora trasmettere; vuoto se basta aspettare.
    pub(super) fn cast_problem(&self) -> Option<&'static str> {
        let room = self.settings.room.trim();
        let room_ok = !room.is_empty() && room.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if self.choices.is_empty() || self.squad.asking() {
            Some("")
        } else if self.to_team() {
            None
        } else if self.pin.trim().is_empty() {
            Some("Scegli un PIN: senza, chiunque in rete potrebbe guardare.")
        } else if self.settings.remote && self.settings.server.trim().is_empty() {
            Some("Scrivi l'indirizzo del server.")
        } else if self.settings.remote && !room_ok {
            Some("Il nome della stanza può avere solo lettere, numeri, - e _.")
        } else {
            None
        }
    }

    fn cast_button(&mut self, cx: &mut Cx) -> Div {
        let problem = self.cast_problem();
        let b = wide("Inizia a trasmettere", problem.is_none()).on_click(does(cx, |a, _, _| a.start_cast()));
        kit::column().gap_2().children(problem.filter(|p| !p.is_empty()).map(|p| weak(p, cx))).child(b)
    }

    fn params_form(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let p = self.settings.params.clone();
        let found: Vec<&'static str> = self.ffmpeg.get().cloned().unwrap_or_default();
        let codecs = Codec::ALL.into_iter().map(|c| {
            let free = c != Codec::Ffmpeg || !found.is_empty();
            let name = if free { c.label().to_string() } else { format!("{} (non trovato)", c.label()) };
            Item::Tick(name.into(), p.codec == c, free, run(move |a, _, _| a.settings.params.codec = c))
        });
        let module = kit::choose("Modulo", p.codec.label(), codecs.collect(), cx);
        let mut form = kit::panel(cx).child(named("Modulo", module, cx)).child(weak(p.codec.hint(), cx));
        let fps = (1.0, 60.0, 1.0);
        form = form.child(self.slide("fps", "Fotogrammi al secondo", p.fps as f32, fps, "", w, cx, |a, v, _| {
            a.settings.params.fps = v as u32
        }));
        if p.codec.uses_bitrate() {
            let band = (200.0, 30_000.0, 100.0);
            form = form.child(self.slide("banda", "Banda", p.bitrate_kbps as f32, band, " kbps", w, cx, |a, v, _| {
                a.settings.params.bitrate_kbps = v as u32
            }));
            let name = "Immagine completa ogni quanti secondi";
            let n =
                self.number("intera", name, p.keyframe_secs, 1..=60, w, cx, |a, v| a.settings.params.keyframe_secs = v);
            form = form.child(named(name, n, cx));
        }
        if p.codec.uses_quality() {
            let name = if p.codec == Codec::Tiles { "Qualità delle foto" } else { "Qualità" };
            let range = (10.0, 100.0, 1.0);
            form = form.child(self.slide("qualita", name, p.quality as f32, range, "", w, cx, |a, v, _| {
                a.settings.params.quality = v as _
            }));
        }
        if p.codec == Codec::Tiles {
            let name = "Risparmia banda, con un po' più di CPU";
            form = form.child(kit::check(name, p.compact, cx, |a, on, _, _| a.settings.params.compact = on));
        }
        if p.codec == Codec::H264 {
            let name = "Thread (0 = automatico)";
            let n =
                self.number("thread", name, p.threads as u32, 0..=16, w, cx, |a, v| a.settings.params.threads = v as _);
            form = form.child(named(name, n, cx));
        }
        if p.codec == Codec::Ffmpeg {
            let auto = "Automatico";
            let now = if p.ffmpeg_encoder.is_empty() { auto.to_string() } else { p.ffmpeg_encoder.clone() };
            let one = |name: &'static str, value: &'static str| {
                tick(name, p.ffmpeg_encoder == value, move |a, _, _| a.settings.params.ffmpeg_encoder = value.into())
            };
            let all = std::iter::once(one(auto, "")).chain(found.iter().map(|e| one(e, e))).collect();
            form = form.child(named("Encoder", kit::choose("Encoder", now, all, cx), cx));
        }
        let name = |h: u32| if h == 0 { "Originale".to_string() } else { format!("al massimo {h}p") };
        let all = [0, 2160, 1440, 1080, 720, 480]
            .map(|h| tick(name(h), p.max_height == h, move |a, _, _| a.settings.params.max_height = h));
        form.child(named("Risoluzione", kit::choose("Risoluzione", name(p.max_height), all.to_vec(), cx), cx))
    }

    fn watch_form(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let s = self.settings.clone();
        let enter = |shape: Shape| Shape {
            enter: Some(run(|a, _, _| {
                if !a.settings.watch_address.trim().is_empty() {
                    a.start_watch();
                }
            })),
            ..shape
        };
        let set = |a: &mut App, t: String| a.settings.watch_address = t;
        let shape = enter(hint("192.168.1.20"));
        let mut form = kit::column().gap_4();
        form = form.child(self.entry("indirizzo", "Indirizzo o link", &s.watch_address, shape, w, cx, set));
        let (_, _, pin) = parse_link(&s.watch_address, "", "");
        // Il link contiene già tutto il resto.
        if pin.is_empty() {
            let pin = self.watch_pin.clone();
            form =
                form.child(self.entry("pin-di-chi", "PIN", &pin, enter(short()), w, cx, |a, t| a.watch_pin = t)).child(
                    self.entry("dove", "Stanza", &s.watch_room, enter(short()), w, cx, |a, t| {
                        a.settings.watch_room = t
                    }),
                );
        }
        form
    }
}

fn short() -> Shape {
    Shape { most: 64, ..Shape::default() }
}

/// La scelta della webcam.
pub(super) fn camera_menu(
    all: &[(String, String)],
    now: &Option<String>,
    cx: &Cx,
    set: impl Fn(&mut App, Option<String>) + 'static,
) -> impl IntoElement {
    let set = std::rc::Rc::new(set);
    let name = now.as_ref().and_then(|n| all.iter().find(|c| c.0 == *n)).map_or("Webcam spenta", |c| &c.1);
    let one = |name: &str, id: Option<String>| {
        let (set, on) = (set.clone(), *now == id);
        tick(name.to_string(), on, move |a, _, _| set(a, id.clone()))
    };
    let mut list = vec![one("Webcam spenta", None)];
    list.extend(all.iter().map(|(id, name)| one(name, Some(id.clone()))));
    kit::choose("Webcam", name.to_string(), list, cx)
}

pub(super) fn watch_error(p: &receiver::Phase) -> Option<String> {
    match p {
        receiver::Phase::Failed(e) => Some(format!("Impossibile guardare: {e}.")),
        receiver::Phase::Ended => Some("La trasmissione è finita.".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_link;

    #[test]
    fn link_e_indirizzi() {
        let t = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(parse_link(" 10.0.0.2 ", "schermo", "1"), t("10.0.0.2", "schermo", "1"));
        let link = relay::client::page_url("10.0.0.2", "sala-1", "42");
        assert_eq!(link, "http://10.0.0.2:7878/#stanza=sala-1&pin=42");
        assert_eq!(parse_link(&link, "x", "y"), t("http://10.0.0.2:7878", "sala-1", "42"));
        let odd = relay::client::page_url("10.0.0.2", "a", "è & #1%");
        assert_eq!(parse_link(&odd, "", "").2, "è & #1%");
        assert_eq!(parse_link("h#pin=100%", "", "").2, "100%");
        assert_eq!(relay::client::page_url("https://esempio.it/", "a", "b"), "https://esempio.it/#stanza=a&pin=b");
    }
}
