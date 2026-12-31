use super::kit::{self, does};
use super::*;
use crate::caster::Remote;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::Mutex;
use video::proto::State;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// Una combinazione di tasti. `command`: Cmd su Mac, Ctrl altrove. `ctrl`: solo il Ctrl dei Mac.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub command: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

/// Comando sul Mac, Ctrl altrove.
pub fn command(m: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    }
}

impl Keys {
    fn of(k: &Keystroke) -> Keys {
        let m = &k.modifiers;
        let ctrl = cfg!(target_os = "macos") && m.control;
        Keys { command: command(m), ctrl, alt: m.alt, shift: m.shift, key: k.key.to_uppercase() }
    }

    fn function(&self) -> bool {
        self.key.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok())
    }

    pub fn text(&self) -> String {
        let command = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
        let all = [(self.ctrl, "Ctrl"), (self.command, command), (self.alt, "Alt"), (self.shift, "Maiusc")];
        let mut t: Vec<&str> = all.iter().filter(|a| a.0).map(|a| a.1).collect();
        t.push(&self.key);
        t.join("+")
    }

    fn hotkey(&self) -> Option<HotKey> {
        let command = if cfg!(target_os = "macos") { "super+" } else { "ctrl+" };
        let all = [(self.command, command), (self.ctrl, "ctrl+"), (self.alt, "alt+"), (self.shift, "shift+")];
        let mut text: String = all.iter().filter(|a| a.0).map(|a| a.1).collect();
        text += &self.key;
        text.parse().ok()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shortcuts(pub [Keys; 4]);

impl Default for Shortcuts {
    fn default() -> Self {
        let with = |k: &str| Keys { command: true, shift: true, key: k.into(), ..Keys::default() };
        Self([with("S"), with("P"), with("B"), with("X")])
    }
}

impl Shortcuts {
    pub fn pressed(&self, k: &Keystroke) -> Option<Action> {
        let keys = Keys::of(k);
        Action::ALL.iter().map(|a| a.0).find(|a| self.0[*a as usize] == keys)
    }

    pub fn text(&self, a: Action) -> String {
        self.0[a as usize].text()
    }

    /// Un tasto premuto mentre si sceglie una scorciatoia nuova. Vero se la scelta è finita.
    pub fn choose(&mut self, a: Action, k: &Keystroke) -> bool {
        if k.key == "escape" {
            return true;
        }
        let new = Keys::of(k);
        // Senza ctrl o command scatterebbe mentre si scrive.
        let plain = !(new.command || new.ctrl || new.alt);
        let taken = (0..4).any(|i| i != a as usize && self.0[i] == new);
        let ok = !k.is_modifier_key() && (!plain || new.function()) && !taken;
        if ok {
            self.0[a as usize] = new;
        }
        ok
    }
}

impl App {
    pub(super) fn shortcuts_form(&mut self, cx: &mut Cx) -> Div {
        let mut all = kit::column();
        for (keys, what) in video::look::KEYS {
            let keys = if cfg!(target_os = "macos") { keys.replace("Ctrl", "Cmd") } else { keys.into() };
            let keys = kit::say(keys).w(kit::u(140.0)).font_weight(FontWeight::SEMIBOLD);
            all = all.child(kit::row().child(keys).child(kit::say(what)));
        }
        all = all.child(kit::strong("Quando trasmetti").pt_3());
        all = all.child(kit::weak("Mentre trasmetti funzionano anche se stai usando un'altra app.", cx));
        for (a, name) in Action::ALL {
            let now = self.editing == Some(a);
            let keys = if now { "premi i tasti…".into() } else { self.settings.shortcuts.text(a) };
            let change = kit::button(if now { "Annulla" } else { "Cambia" });
            all = all.child(
                kit::row()
                    .id(name)
                    .child(kit::say(name).w(kit::u(180.0)))
                    .child(kit::say(keys).w(kit::u(180.0)).font_weight(FontWeight::SEMIBOLD))
                    .child(change.on_click(does(cx, move |s, w, cx| {
                        s.editing = (!now).then_some(a);
                        s.focus.focus(w, cx);
                    }))),
            );
        }
        if self.editing.is_some() {
            let t = "Usa una combinazione con Ctrl o Alt, oppure un tasto funzione, che non sia già in uso.";
            all = all.child(kit::weak(t, cx));
        }
        all.child(kit::row().child(kit::button("Ripristina").on_click(does(cx, |s, _, _| {
            (s.settings.shortcuts, s.editing) = (Shortcuts::default(), None);
        }))))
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
            let Some(k) = shortcuts.0[a as usize].hotkey() else { continue };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_scorciatoie_predefinite_sono_registrabili() {
        let one = |key: &str, alt| Keys { key: key.into(), alt, ..Keys::default() };
        for k in Shortcuts::default().0.iter().chain(&[one("F6", false), one("3", true)]) {
            assert!(k.hotkey().is_some(), "{k:?}");
        }
    }

    #[test]
    fn una_lettera_sola_non_basta() {
        let main = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };
        let (mut s, key) = (Shortcuts::default(), |k: &str| Keystroke::parse(k.replace("main-", main).leak()).unwrap());
        assert!(!s.choose(Action::Pause, &key("k")) && !s.choose(Action::Pause, &key("shift-k")));
        assert!(!s.choose(Action::Pause, &key("main-shift-s")), "già presa");
        assert!(s.choose(Action::Pause, &key("f6")));
        assert_eq!(s.pressed(&key("f6")), Some(Action::Pause));
        assert_eq!(s.pressed(&key("main-shift-x")), Some(Action::Stop));
    }
}
