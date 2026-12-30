//! Chi guarda una trasmissione da solo, con un link.

use super::kit::{danger, does, row, weak};
use super::*;
use crate::receiver::Phase;
use video::proto::State;

/// Perché l'immagine manca o è ferma, da scrivere sopra.
pub fn message(s: &crate::receiver::Status, empty: bool) -> Option<&'static str> {
    Some(match (&s.phase, s.state) {
        (Phase::Connecting, _) => "Collegamento…",
        (Phase::Retrying, _) => "Connessione persa, riprovo…",
        (_, State::Paused) => "In pausa",
        (_, State::Blank) => "Schermo oscurato da chi trasmette",
        _ if empty => "In attesa dell'immagine…",
        _ => return None,
    })
}

pub struct View {
    pub receiver: Receiver,
    pub picture: Picture,
    pub full: bool,
    real_size: bool,
}

impl View {
    pub fn new(receiver: Receiver) -> Self {
        Self { receiver, picture: Picture::default(), full: false, real_size: false }
    }

    /// Se è finita, e perché.
    pub fn over(&self) -> Option<Option<String>> {
        home::watch_error(&self.receiver.status().phase).map(Some)
    }

    pub fn key(&mut self, k: &Keystroke, w: &mut Window) -> bool {
        let flips = k.key == "f11" || k.key == "escape" && self.full;
        if flips {
            self.flip(w);
        }
        flips
    }

    fn flip(&mut self, w: &mut Window) {
        self.full = !self.full;
        if w.is_fullscreen() != self.full {
            w.toggle_fullscreen();
        }
    }
}

impl App {
    fn watch(&mut self) -> Option<&mut View> {
        match &mut self.page {
            Page::Watch(v) => Some(v),
            _ => None,
        }
    }

    pub(super) fn show_watch(&mut self, w: &mut Window, cx: &mut Cx) -> Div {
        let Some(v) = self.watch() else { return div() };
        let s = v.receiver.status();
        v.picture.update(&s.frame, s.version, w, cx);
        let (full, real, empty) = (v.full, v.real_size, v.picture.is_empty());
        let drawn = s.shapes.clone();
        let over = move |r, w: &mut Window, cx: &mut Gpui| picture::shapes(w, cx, r, &drawn);
        let image = v.picture.whole(over);
        let image = if real && !full {
            let (iw, ih) = v.picture.size();
            let zoom = w.scale_factor();
            let image = div().flex_none().w(px(iw / zoom)).h(px(ih / zoom)).child(image);
            div().id("dimensione-reale").size_full().overflow_scroll().child(image).into_any_element()
        } else {
            image.into_any_element()
        };
        let area = div().id("schermo").role(Role::Image).aria_label("Schermo di chi trasmette").relative();
        let area = area.flex_1().min_h_0().w_full().bg(black()).child(image);
        let area =
            area.children(message(&s, empty).map(picture::note)).on_click(cx.listener(|a, e: &ClickEvent, w, cx| {
                if let Some(v) = a.watch().filter(|_| e.click_count() == 2) {
                    v.flip(w);
                    cx.notify();
                }
            }));
        let page = div().size_full().flex().flex_col().child(area);
        if full {
            return page;
        }
        let listening = self.watch().is_some_and(|v| v.receiver.listening());
        let mut bar = row().px_3().py_2();
        if s.version > 0 {
            bar = bar.child(self.record_bar(record::From::Watch, w, cx));
        }
        if s.sound {
            bar = bar.child(kit::pill("Audio", listening, cx, move |a, _, _| {
                if let Some(v) = a.watch() {
                    v.receiver.listen(!listening);
                }
            }));
        }
        bar = bar.child(kit::pill("Dimensione reale", real, cx, move |a, _, _| {
            if let Some(v) = a.watch() {
                v.real_size = !real;
            }
        }));
        let bigger = does(cx, |a, w, _| {
            if let Some(v) = a.watch() {
                v.flip(w);
            }
        });
        bar = bar.child(kit::button("Schermo intero").tooltip("F11").on_click(bigger));
        bar = bar.child(danger("Esci").on_click(does(cx, |a, w, cx| a.home(None, w, cx))));
        if let Some(c) = s.codec {
            let (f, r) = (&s.frame, s.rates);
            let t = format!("{} · {}×{} · {:.0} fps · {:.2} Mbps", c.label(), f.width, f.height, r.fps, r.mbps);
            bar = bar.child(weak(t, cx));
            if let Some((k, rtt)) = s.direct {
                bar = bar.child(weak(format!("diretto: {k}, {:.0} ms", rtt.as_secs_f32() * 1000.0), cx));
            }
        }
        page.child(bar).children(self.captions(w, cx))
    }
}
