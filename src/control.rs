//! Mouse e tastiera comandati da chi guarda, solo dopo il permesso di chi trasmette.

use enigo::{Axis, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, sync_channel, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use video::team::{Button, Input};

/// Zona dello schermo trasmessa, nelle coordinate del sistema: x, y, larghezza, altezza.
pub type Area = [i32; 4];

/// Corta, così togliendo il controllo non resta nulla da eseguire.
const QUEUE: usize = 64;
/// Un pulsante premuto senza altri segni di vita per questo tempo si rilascia.
const HELD: Duration = Duration::from_secs(15);

pub struct Control {
    tx: Option<SyncSender<(Area, Input)>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub fn point(area: Area, at: [f32; 2]) -> (i32, i32) {
    let on = |start: i32, size: i32, v: f32| start + ((v.clamp(0.0, 1.0) * size as f32) as i32).min(size - 1);
    (on(area[0], area[2], at[0]), on(area[1], area[3], at[1]))
}

fn button(b: Button) -> enigo::Button {
    match b {
        Button::Left => enigo::Button::Left,
        Button::Middle => enigo::Button::Middle,
        Button::Right => enigo::Button::Right,
    }
}

pub fn key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(Key::Unicode(c));
    }
    Some(match name {
        "Enter" => Key::Return,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Tab" => Key::Tab,
        "Delete" => Key::Delete,
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        "ArrowUp" => Key::UpArrow,
        "ArrowDown" => Key::DownArrow,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        _ => return None,
    })
}

impl Control {
    /// Fallisce se il sistema non lo permette (macOS chiede il permesso "Accessibilità").
    /// `open` dice se il permesso vale ancora: si chiede prima di ogni gesto.
    pub fn start(open: impl Fn() -> bool + Send + 'static) -> Result<Control, String> {
        let (tx, rx) = sync_channel::<(Area, Input)>(QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let open = move || !s.load(Relaxed) && open();
        let (ready, opened) = channel();
        let thread = std::thread::spawn(move || {
            let mut e = match Enigo::new(&Settings::default()) {
                Ok(e) => {
                    let _ = ready.send(Ok(()));
                    e
                }
                Err(e) => {
                    let _ = ready.send(Err(format!("questo computer non permette il controllo: {e}")));
                    return;
                }
            };
            let mut held: Vec<Button> = Vec::new();
            let mut last = Instant::now();
            loop {
                let next = if held.is_empty() {
                    rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                } else {
                    rx.recv_timeout(Duration::from_millis(100))
                };
                let end = matches!(next, Err(RecvTimeoutError::Disconnected));
                // Finito il controllo non resta premuto nulla.
                if end || !open() || last.elapsed() > HELD {
                    for b in held.drain(..) {
                        let _ = e.button(button(b), Direction::Release);
                    }
                }
                if end {
                    return;
                }
                if let Ok((area, input)) = next {
                    last = Instant::now();
                    if open() {
                        let _ = act(&mut e, area, input, &mut held, &open);
                    }
                }
            }
        });
        opened.recv().map_err(|_| "controllo non disponibile")??;
        Ok(Control { tx: Some(tx), stop, thread: Some(thread) })
    }

    pub fn act(&self, area: Area, input: Input) {
        if let Some(tx) = &self.tx {
            // Se la coda è piena si perdono i movimenti, non il rilascio di un pulsante.
            match input {
                Input::Button { down: false, .. } => drop(tx.send((area, input))),
                _ => drop(tx.try_send((area, input))),
            }
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn act(
    e: &mut Enigo,
    area: Area,
    input: Input,
    held: &mut Vec<Button>,
    open: &impl Fn() -> bool,
) -> enigo::InputResult<()> {
    let to = |e: &mut Enigo, at| {
        let (x, y) = point(area, at);
        e.move_mouse(x, y, Coordinate::Abs)
    };
    match input {
        Input::Move { at } => to(e, at),
        Input::Button { at, button: b, down } => {
            to(e, at)?;
            held.retain(|h| *h != b);
            if down {
                held.push(b);
            }
            e.button(button(b), if down { Direction::Press } else { Direction::Release })
        }
        Input::Scroll { x, y } => {
            if x != 0 {
                e.scroll(x.clamp(-20, 20), Axis::Horizontal)?;
            }
            if y != 0 {
                e.scroll(y.clamp(-20, 20), Axis::Vertical)?;
            }
            Ok(())
        }
        Input::Text { text } => {
            let text: Vec<char> = text.chars().filter(|c| !c.is_control()).take(500).collect();
            for part in text.chunks(4) {
                if !open() {
                    break;
                }
                e.text(&part.iter().collect::<String>())?;
            }
            Ok(())
        }
        Input::Key { key: name, ctrl, alt, shift, meta } => {
            let Some(k) = key(&name) else { return Ok(()) };
            let main = if cfg!(target_os = "macos") { Key::Meta } else { Key::Control };
            let mods = [(ctrl, main), (alt, Key::Alt), (shift, Key::Shift), (meta, Key::Meta)];
            let mods: Vec<Key> = mods.into_iter().filter(|m| m.0).map(|m| m.1).collect();
            let mut result = mods.iter().try_for_each(|m| e.key(*m, Direction::Press));
            if result.is_ok() {
                result = e.key(k, Direction::Click);
            }
            for m in mods.iter().rev() {
                let _ = e.key(*m, Direction::Release);
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punti_dentro_la_zona_trasmessa() {
        let a = [100, 50, 800, 600];
        assert_eq!(point(a, [0.0, 0.0]), (100, 50));
        assert_eq!(point(a, [0.5, 0.5]), (500, 350));
        assert_eq!(point(a, [1.0, 1.0]), (899, 649));
        assert_eq!(point(a, [7.0, -3.0]), (899, 50));
    }

    #[test]
    fn nomi_dei_tasti() {
        assert_eq!(key("c"), Some(Key::Unicode('c')));
        assert_eq!(key("ArrowLeft"), Some(Key::LeftArrow));
        assert_eq!(key("Power"), None);
    }
}
