//! In chiamata: le faccine, i sottotitoli e i tasti veloci.

use super::kit::{big, button, colors, does, primary, row, strong, u, weak};
use super::*;
use crate::recording::Live;
use crate::team::State;
use gpui_kit::component::{Disableable, Sizable};
use video::chat::{Call, Caller};
use video::team::{Ask, CAPTION_MS, CHEERS};

#[derive(Default)]
pub struct Together {
    /// Voglio vedere i sottotitoli.
    captions: bool,
    /// Li sta scrivendo questo computer, per questa chiamata.
    live: Option<(u32, Live)>,
    error: Option<String>,
}

/// Chi altro scrive già i sottotitoli: basta un computer per tutti.
fn writer<'a>(s: &State, c: &'a Call) -> Option<&'a Caller> {
    let me = s.me.as_ref().map_or(0, |m| m.id);
    // Partiti in due nello stesso momento, resta quello col posto più basso.
    let first = c.people.iter().filter(|p| p.captions).min_by_key(|p| p.seat());
    first.filter(|p| !p.is_me(me) && !s.private())
}

impl App {
    /// Accende e spegne quello che serve per i sottotitoli. Da chiamare a ogni giro.
    pub(super) fn tend_captions(&mut self) {
        let Some(l) = self.squad.live() else {
            self.together.live = None;
            return;
        };
        let s = l.state();
        if let Some(e) = self.together.live.as_ref().and_then(|(_, w)| w.error()) {
            (self.together.captions, self.together.error) = (false, Some(e));
        }
        let call = s.in_call().filter(|c| self.together.captions && writer(&s, c).is_none()).map(|c| c.id);
        if self.together.live.as_ref().map(|w| w.0) != call {
            self.together.live = call.and_then(|c| {
                let (model, language) = self.record.chosen()?;
                Some((c, l.subtitle(c, model, language)))
            });
        }
        l.captions(self.together.live.as_ref().map(|w| w.0).filter(|_| !s.private()));
    }

    pub(super) fn cheer_button(&mut self, share: u32, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let b = big("face-slightly-smiling-plus", "Reagisci", false, false, cx, |a, w, _| a.toggle("reagisci", w));
        let pop = self.pop("reagisci", b, 270.0, w, cx, move |_, _, cx| {
            row().gap_1().children(CHEERS.map(|e| {
                let b = div().id(e).role(Role::Button).aria_label(e).test_support().p_1().rounded_md().cursor_pointer();
                let c = colors(cx);
                let b = b.focusable().tab_stop(true).focus_visible(move |s| s.border_2().border_color(c.accent));
                let b = b.hover(move |s| s.bg(c.accent.opacity(0.14))).text_size(u(23.0)).child(e);
                b.on_click(does(cx, move |a, _, _| {
                    a.live(|l| l.ask(Ask::Cheer { share, emoji: e.into() }));
                    a.open = None;
                }))
            }))
        });
        pop.into_any_element()
    }

    pub(super) fn captions_button(&mut self, s: &State, c: &Call, w: &mut Window, cx: &mut Cx) -> AnyElement {
        let on = self.together.captions;
        let ready = writer(s, c).is_some();
        let b = big("captions", "Sottotitoli", on, false, cx, move |a, w, _| {
            a.together.error = None;
            if on || ready {
                a.together.captions = !on;
            } else {
                a.toggle("sottotitoli", w);
            }
        });
        let pop = self.pop("sottotitoli", b, 320.0, w, cx, |a, _, cx| {
            let (model, ready) = a.model(cx);
            let t = "Li scrive questo computer, e li può accendere chiunque sia in chiamata.";
            let start = primary("Accendi").disabled(!ready).on_click(does(cx, |a, _, _| {
                (a.together.captions, a.open) = (true, None);
            }));
            kit::column().gap_2().child(strong("Sottotitoli")).child(weak(t, cx)).child(model).child(start)
        });
        pop.into_any_element()
    }

    /// Le ultime frasi, sotto alla chiamata.
    pub(super) fn subtitles(&mut self, s: &State, c: &Call, cx: &mut Cx) -> Option<Div> {
        let strip = div().flex_none().w_full().px_4().py_2().bg(black().opacity(0.86)).text_color(white());
        if let Some(e) = self.together.error.clone() {
            let ok = button("Ok").small().on_click(does(cx, |a, _, _| a.together.error = None));
            return Some(strip.child(row().child(say(format!("Niente sottotitoli: {e}."))).child(ok)));
        }
        if !self.together.captions {
            return None;
        }
        self.later(1000);
        let fresh = s.captions.iter().filter(|l| l.2.elapsed() < Duration::from_millis(CAPTION_MS));
        let all: Vec<_> = fresh.map(|(who, text, _)| say(format!("{}: {text}", s.name(*who)))).collect();
        if all.is_empty() {
            let from = match writer(s, c) {
                Some(p) => format!("I sottotitoli li scrive il computer di {}.", p.name),
                None => "I sottotitoli compaiono qui appena qualcuno parla.".into(),
            };
            return Some(strip.child(say(from).opacity(0.75)));
        }
        let all = kit::column().gap_1().max_w(u(820.0)).mx_auto().text_size(u(17.0)).children(all);
        Some(strip.child(all))
    }

    /// I tasti veloci di una chiamata, gli stessi di Google Meet. Vero se è stato usato.
    pub(super) fn call_key(&mut self, k: &Keystroke) -> bool {
        let m = &k.modifiers;
        if !shortcuts::command(m) || m.shift {
            return false;
        }
        let Some((l, s)) = self.squad.live().map(|l| (l.clone(), l.state())) else { return false };
        let Some(c) = s.in_call() else { return false };
        match (k.key.as_str(), m.alt) {
            ("d", false) => self.squad.mic(&l, (s.mic != Some(c.id)).then_some(c.id)),
            ("e", false) => self.flip_camera(),
            ("h", true) => {
                let me = s.me.as_ref().map_or(0, |m| m.id);
                let up = c.people.iter().any(|p| p.is_me(me) && p.hand);
                l.ask(Ask::Hand { share: c.id, on: !up });
            }
            _ => return false,
        }
        true
    }
}
