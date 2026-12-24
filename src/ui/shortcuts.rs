use crate::caster::Remote;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use video::proto::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Start,
    Pause,
    Blank,
    Stop,
}

impl Action {
    const ALL: [(Action, &'static str); 4] = [
        (Action::Start, "Inizia o riprendi"),
        (Action::Pause, "Pausa"),
        (Action::Blank, "Oscura"),
        (Action::Stop, "Ferma o esci"),
    ];
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Shortcuts([KeyboardShortcut; 4]);

impl Default for Shortcuts {
    fn default() -> Self {
        let with = |k| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, k);
        Self([with(Key::S), with(Key::P), with(Key::B), with(Key::X)])
    }
}

impl Shortcuts {
    pub fn pressed(&self, ctx: &egui::Context) -> Option<Action> {
        let hit = |(a, _): &(Action, &str)| ctx.input_mut(|i| i.consume_shortcut(&self.0[*a as usize]));
        Action::ALL.iter().find(|a| hit(a)).map(|a| a.0)
    }

    pub fn text(&self, ctx: &egui::Context, a: Action) -> String {
        ctx.format_shortcut(&self.0[a as usize])
    }

    pub fn edit(&mut self, ui: &mut egui::Ui, editing: &mut Option<Action>) {
        ui.weak("Mentre trasmetti funzionano anche se stai usando un'altra app.");
        if let Some(a) = *editing {
            let new = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            match new {
                Some((Key::Escape, _)) => *editing = None,
                Some((key, m)) => {
                    // Senza ctrl o command scatterebbe mentre si scrive.
                    let plain = m.is_none() || m.shift_only();
                    let function = format!("{key:?}").strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
                    let new = KeyboardShortcut::new(Modifiers { mac_cmd: false, ctrl: m.ctrl && !m.command, ..m }, key);
                    let taken = (0..4).any(|i| i != a as usize && self.0[i] == new);
                    if (!plain || function) && !taken {
                        self.0[a as usize] = new;
                        *editing = None;
                    }
                }
                None => {}
            }
        }
        egui::Grid::new("scorciatoie").num_columns(3).spacing([16.0, 10.0]).show(ui, |ui| {
            for (a, name) in Action::ALL {
                ui.label(name);
                let now = *editing == Some(a);
                let keys = self.text(ui.ctx(), a);
                ui.monospace(if now { "premi i tasti…" } else { &keys });
                let button = ui.button(if now { "Annulla" } else { "Cambia" });
                if button.clicked() {
                    *editing = (!now).then_some(a);
                }
                ui.end_row();
            }
        });
        if editing.is_some() {
            ui.weak("Usa una combinazione con Ctrl o Alt, oppure un tasto funzione, che non sia già in uso.");
        }
        if ui.button("Ripristina").clicked() {
            *self = Self::default();
            *editing = None;
        }
    }
}

/// La trasmissione comandata adesso. Il gestore si può installare una volta sola per processo.
type Target = (Remote, Vec<(u32, Action)>);

static TARGET: Mutex<Option<Target>> = Mutex::new(None);

fn global(e: GlobalHotKeyEvent) {
    let target = TARGET.lock().unwrap();
    let Some((remote, ids)) = target.as_ref().filter(|_| e.state == HotKeyState::Pressed) else { return };
    match ids.iter().find(|(id, _)| *id == e.id).map(|(_, a)| a) {
        Some(Action::Start) => remote.set_state(State::Live),
        Some(Action::Pause) => remote.set_state(State::Paused),
        Some(Action::Blank) => remote.set_state(State::Blank),
        Some(Action::Stop) => remote.stop(),
        None => {}
    }
}

/// Scorciatoie valide in tutto il sistema, finché questo valore resta in vita.
/// Agiscono subito sulla trasmissione, anche con la finestra ridotta a icona.
pub struct Global {
    manager: GlobalHotKeyManager,
    keys: Vec<HotKey>,
}

impl Global {
    /// None dove il sistema non le permette (per esempio Wayland): restano quelle della finestra.
    pub fn register(shortcuts: &Shortcuts, remote: Remote) -> Option<Global> {
        if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() {
            return None;
        }
        let manager = GlobalHotKeyManager::new().ok()?;
        let mut ids = Vec::new();
        let mut keys = Vec::new();
        for (a, _) in Action::ALL {
            let Some(k) = hotkey(&shortcuts.0[a as usize]) else { continue };
            if manager.register(k).is_ok() {
                ids.push((k.id(), a));
                keys.push(k);
            }
        }
        *TARGET.lock().unwrap() = Some((remote, ids));
        GlobalHotKeyEvent::set_event_handler(Some(global));
        Some(Global { manager, keys })
    }
}

impl Drop for Global {
    fn drop(&mut self) {
        *TARGET.lock().unwrap() = None;
        let _ = self.manager.unregister_all(&self.keys);
    }
}

fn hotkey(s: &KeyboardShortcut) -> Option<HotKey> {
    let m = s.modifiers;
    let mut text = String::new();
    for (on, name) in [
        (m.command && cfg!(target_os = "macos"), "super+"),
        (m.ctrl || m.command && !cfg!(target_os = "macos"), "ctrl+"),
        (m.alt, "alt+"),
        (m.shift, "shift+"),
    ] {
        text += if on { name } else { "" };
    }
    (text + s.logical_key.name()).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_scorciatoie_predefinite_sono_registrabili() {
        for k in Shortcuts::default().0 {
            assert!(hotkey(&k).is_some(), "{k:?}");
        }
        assert!(hotkey(&KeyboardShortcut::new(Modifiers::NONE, Key::F6)).is_some());
        assert!(hotkey(&KeyboardShortcut::new(Modifiers::ALT, Key::Num3)).is_some());
    }
}
