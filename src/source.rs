//! Da dove arrivano le immagini: monitor, finestre o una schermata di prova.

use crate::camera::{self, Camera};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use video::synth::{self, Scene};
use video::Frame;
use xcap::{FrameReceiver, Monitor, VideoRecorder, Window};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Monitor(u32),
    Window(u32),
    /// Posizione nell'elenco delle webcam.
    Camera(u32),
    Test(Scene),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub target: Target,
    pub label: String,
}

/// Monitor (il principale per primo), finestre aperte, schermata di prova.
pub fn list() -> Vec<Choice> {
    let mut out = Vec::new();
    let mut monitors = Monitor::all().unwrap_or_default();
    monitors.sort_by_key(|m| !m.is_primary().unwrap_or(false));
    for (i, m) in monitors.iter().enumerate() {
        let (Ok(id), Ok(w), Ok(h)) = (m.id(), m.width(), m.height()) else { continue };
        let name = m.friendly_name().ok().filter(|n| !n.is_empty()).unwrap_or(format!("Monitor {}", i + 1));
        out.push(Choice { target: Target::Monitor(id), label: format!("{name} ({w}×{h})") });
    }
    for w in Window::all().unwrap_or_default() {
        let (Ok(id), Ok(title)) = (w.id(), w.title()) else { continue };
        let tiny = w.width().unwrap_or(0) < 64 || w.height().unwrap_or(0) < 64;
        let ours = w.pid().is_ok_and(|p| p == std::process::id());
        if title.trim().is_empty() || tiny || ours || w.is_minimized().unwrap_or(false) {
            continue;
        }
        let app = w.app_name().unwrap_or_default();
        let label = if app.is_empty() || title.contains(&app) { title } else { format!("{app}: {title}") };
        out.push(Choice { target: Target::Window(id), label });
    }
    for (i, (_, name)) in camera::list().into_iter().enumerate() {
        out.push(Choice { target: Target::Camera(i as u32), label: name });
    }
    out.push(Choice { target: Target::Test(Scene::Scroll), label: "Schermata di prova".into() });
    out
}

enum Kind {
    Stream { recorder: VideoRecorder, frames: FrameReceiver, monitor: Monitor },
    Shot(Monitor),
    Window(Window),
    Camera(Camera, u64),
    Test(Scene, u32),
}

fn refused(e: xcap::XCapError) -> String {
    let hint = if cfg!(target_os = "macos") {
        " (controlla il permesso in Impostazioni > Privacy e sicurezza > Registrazione schermo, poi riavvia l'app)"
    } else {
        ""
    };
    format!("cattura non riuscita: {e}{hint}")
}

pub struct Source {
    kind: Kind,
    clean: Frame,
    pointer: Option<(i32, i32)>,
    failures: u32,
    /// Posizione e misure del monitor, rilette ogni tanto: chiederle a ogni giro costa.
    place: Option<((i32, i32, u32, u32), Instant)>,
}

/// Anche se il sistema dice che non è cambiato nulla, ogni tanto si ricontrolla.
#[cfg(target_os = "linux")]
const RECHECK: Duration = Duration::from_secs(2);

impl Source {
    pub fn open(target: Target, _fps: u32) -> Result<Source, String> {
        let kind = match target {
            Target::Monitor(id) => {
                let all = Monitor::all().map_err(|e| format!("cattura non disponibile: {e}"))?;
                let m = all.into_iter().find(|m| m.id().is_ok_and(|i| i == id)).ok_or("monitor non trovato")?;
                if polled() {
                    Kind::Shot(m)
                } else {
                    #[cfg(any(windows, target_os = "macos"))]
                    let open = m.video_recorder_with_options(
                        xcap::VideoRecorderOptions::default().fps(_fps).excludes_own_windows(false),
                    );
                    #[cfg(not(any(windows, target_os = "macos")))]
                    let open = m.video_recorder();
                    let (recorder, frames) = open.map_err(refused)?;
                    recorder.start().map_err(refused)?;
                    Kind::Stream { recorder, frames, monitor: m }
                }
            }
            Target::Window(id) => {
                let all = Window::all().map_err(|e| format!("cattura non disponibile: {e}"))?;
                Kind::Window(all.into_iter().find(|w| w.id().is_ok_and(|i| i == id)).ok_or("finestra chiusa")?)
            }
            Target::Camera(i) => {
                let all = camera::list();
                let (id, _) = all.get(i as usize).ok_or("webcam scollegata")?;
                Kind::Camera(Camera::open(id), 0)
            }
            Target::Test(scene) => Kind::Test(scene, 0),
        };
        Ok(Source { kind, clean: Frame::default(), pointer: None, failures: 0, place: None })
    }

    /// L'immagine attuale, o None se non è cambiato nulla. Non aspetta mai oltre `wait`.
    pub fn grab(&mut self, wait: Duration) -> Result<Option<Frame>, String> {
        let fresh = match &mut self.kind {
            Kind::Stream { frames, .. } => match frames.recv_timeout(wait) {
                Ok(mut f) => {
                    while let Ok(newer) = frames.try_recv() {
                        f = newer;
                    }
                    Some(Frame { width: f.width, height: f.height, rgba: f.raw })
                }
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Err("la cattura si è interrotta".into()),
            },
            Kind::Camera(c, seen) => {
                if let Some(e) = c.error() {
                    return Err(e);
                }
                let (f, n) = c.last();
                let new = std::mem::replace(seen, n) != n;
                f.filter(|_| new).map(|f| (*f).clone())
            }
            Kind::Test(scene, n) => {
                *n += 1;
                Some(synth::frame(*scene, 1280, 720, *n))
            }
            Kind::Shot(_) | Kind::Window(_) => {
                #[cfg(target_os = "linux")]
                if let Kind::Shot(m) = &self.kind {
                    let old = self.place.filter(|p| p.1.elapsed() < RECHECK);
                    if !x11::changed() && old.is_some() {
                        return self.finish(None);
                    }
                    if old.is_none() {
                        let place = (|| Some((m.x().ok()?, m.y().ok()?, m.width().ok()?, m.height().ok()?)))();
                        self.place = place.map(|p| (p, Instant::now()));
                    }
                    if let Some(f) = self.place.and_then(|((x, y, w, h), _)| x11::shot(x, y, w, h)) {
                        return self.finish(Some(f));
                    }
                }
                let shot = match &self.kind {
                    Kind::Shot(m) => m.capture_image(),
                    Kind::Window(w) => w.capture_image(),
                    _ => unreachable!(),
                };
                match shot {
                    Ok(i) => {
                        self.failures = 0;
                        Some(Frame { width: i.width(), height: i.height(), rgba: i.into_raw() })
                    }
                    // Una finestra ridotta a icona fallisce per un po': non è un errore subito.
                    Err(e) => {
                        self.failures += 1;
                        if self.failures > 100 {
                            return Err(format!("cattura non riuscita: {e}"));
                        }
                        None
                    }
                }
            }
        };
        self.finish(fresh)
    }

    fn finish(&mut self, fresh: Option<Frame>) -> Result<Option<Frame>, String> {
        let pointer = self.pointer_position();
        if fresh.is_none() && pointer == self.pointer {
            return Ok(None);
        }
        self.pointer = pointer;
        if let Some(mut f) = fresh {
            f.check()?;
            // Alcuni sistemi lasciano l'alfa a zero.
            f.rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
            self.clean = f;
        }
        if self.clean.rgba.is_empty() {
            return Ok(None);
        }
        let mut f = self.clean.clone();
        if let Some((x, y)) = pointer {
            draw_pointer(&mut f, x, y);
        }
        Ok(Some(f))
    }

    /// Posizione del puntatore nell'immagine, dove la cattura non lo disegna da sé.
    fn pointer_position(&self) -> Option<(i32, i32)> {
        let (x, y) = match &self.kind {
            Kind::Stream { monitor, .. } if cfg!(windows) => (monitor.x().ok()?, monitor.y().ok()?),
            Kind::Shot(m) => match self.place {
                Some(((x, y, ..), _)) => (x, y),
                None => (m.x().ok()?, m.y().ok()?),
            },
            Kind::Window(w) if cfg!(windows) || polled() => (w.x().ok()?, w.y().ok()?),
            _ => return None,
        };
        let (px, py) = pointer()?;
        Some((px - x, py - y))
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Kind::Stream { recorder, .. } = &self.kind {
            let _ = recorder.stop();
        }
    }
}

/// Su X11 il flusso continuo occuperebbe un core intero: meglio uno scatto per frame.
fn polled() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none()
}

#[cfg(windows)]
fn pointer() -> Option<(i32, i32)> {
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    // SAFETY: `p` è valido e scrivibile per tutta la chiamata.
    let ok = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
    (ok != 0).then_some((p.x, p.y))
}

#[cfg(target_os = "linux")]
mod x11 {
    use x11rb::protocol::damage::{ConnectionExt as _, ReportLevel};
    use x11rb::{connection::Connection, protocol::xproto::*, protocol::Event, rust_connection::RustConnection};

    thread_local! {
        static X: Option<(RustConnection, Window)> = x11rb::connect(None).ok().map(|(c, s)| {
            let root = c.setup().roots[s].root;
            (c, root)
        });
    }

    thread_local! {
        /// L'estensione che avvisa quando qualcosa viene ridisegnato.
        static DAMAGE: Option<u32> = X.with(|x| {
            let (c, root) = x.as_ref()?;
            c.damage_query_version(1, 1).ok()?.reply().ok()?;
            let id = c.generate_id().ok()?;
            c.damage_create(id, *root, ReportLevel::NON_EMPTY).ok()?.check().ok()?;
            Some(id)
        });
    }

    /// Falso solo se lo schermo è di sicuro quello dell'ultima volta.
    pub fn changed() -> bool {
        let check = |id: u32| {
            X.with(|x| {
                let (c, _) = x.as_ref()?;
                let mut any = false;
                while let Some(e) = c.poll_for_event().ok()? {
                    any |= matches!(e, Event::DamageNotify(_));
                }
                if any {
                    // Prima di catturare: ciò che cambia da qui in poi avvisa di nuovo.
                    c.damage_subtract(id, 0u32, 0u32).ok()?;
                    c.flush().ok()?;
                }
                Some(any)
            })
        };
        DAMAGE.with(|d| d.and_then(check)).unwrap_or(true)
    }

    pub fn pointer() -> Option<(i32, i32)> {
        X.with(|x| {
            let (c, root) = x.as_ref()?;
            let p = c.query_pointer(*root).ok()?.reply().ok()?;
            Some((p.root_x as i32, p.root_y as i32))
        })
    }

    /// Molto più rapido di xcap, ma solo per il formato usato da quasi tutti gli schermi.
    pub fn shot(x: i32, y: i32, w: u32, h: u32) -> Option<video::Frame> {
        X.with(|c| {
            let (c, root) = c.as_ref()?;
            let (w16, h16) = (w.try_into().ok()?, h.try_into().ok()?);
            let image = c
                .get_image(ImageFormat::Z_PIXMAP, *root, x.try_into().ok()?, y.try_into().ok()?, w16, h16, !0)
                .ok()?
                .reply()
                .ok()?;
            let setup = c.setup();
            let v = setup.roots.iter().flat_map(|r| &r.allowed_depths).flat_map(|d| &d.visuals);
            let v = v.into_iter().find(|v| v.visual_id == image.visual)?;
            let bgr = (v.red_mask, v.green_mask, v.blue_mask) == (0xff0000, 0xff00, 0xff);
            let mut rgba = image.data;
            if !bgr || setup.image_byte_order != ImageOrder::LSB_FIRST || rgba.len() != w as usize * h as usize * 4 {
                return None;
            }
            rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            Some(video::Frame { width: w, height: h, rgba })
        })
    }
}

#[cfg(target_os = "linux")]
use x11::pointer;

#[cfg(not(any(windows, target_os = "linux")))]
fn pointer() -> Option<(i32, i32)> {
    None
}

const POINTER: [&str; 17] = [
    "#",
    "##",
    "#.#",
    "#..#",
    "#...#",
    "#....#",
    "#.....#",
    "#......#",
    "#.......#",
    "#........#",
    "#.....#####",
    "#..#..#",
    "#.# #..#",
    "##  #..#",
    "#    #..#",
    "     #..#",
    "      ##",
];

fn draw_pointer(f: &mut Frame, x: i32, y: i32) {
    let zoom = (f.height as i32 / 1080).max(1);
    for (j, row) in POINTER.iter().enumerate() {
        for (i, c) in row.bytes().enumerate().filter(|(_, c)| *c != b' ') {
            let v = if c == b'#' { 0 } else { 255 };
            for k in 0..zoom * zoom {
                let (px, py) = (x + i as i32 * zoom + k % zoom, y + j as i32 * zoom + k / zoom);
                if px >= 0 && py >= 0 && px < f.width as i32 && py < f.height as i32 {
                    let at = (py as usize * f.width as usize + px as usize) * 4;
                    f.rgba[at..at + 3].fill(v);
                }
            }
        }
    }
}

/// Zona dello schermo che si sta trasmettendo, nelle coordinate del mouse. None se non si può comandare.
pub fn area(target: Target, crop: [f32; 4]) -> Option<crate::control::Area> {
    let [x, y, w, h] = match target {
        Target::Monitor(id) => {
            let m = Monitor::all().ok()?.into_iter().find(|m| m.id().is_ok_and(|i| i == id))?;
            [m.x().ok()?, m.y().ok()?, m.width().ok()? as i32, m.height().ok()? as i32]
        }
        Target::Window(id) => {
            let w = Window::all().ok()?.into_iter().find(|w| w.id().is_ok_and(|i| i == id))?;
            [w.x().ok()?, w.y().ok()?, w.width().ok()? as i32, w.height().ok()? as i32]
        }
        Target::Camera(_) | Target::Test(_) => return None,
    };
    let part = |start: i32, size: i32, from: f32| start + (size as f32 * from).round() as i32;
    let size = |size: i32, v: f32| ((size as f32 * v).round() as i32).max(1);
    Some([part(x, w, crop[0]), part(y, h, crop[1]), size(w, crop[2]), size(h, crop[3])])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puntatore_sempre_dentro_i_bordi() {
        let mut f = Frame::new(20, 20);
        for (x, y) in [(-5, -5), (18, 18), (500, 3), (3, -500), (5, 5)] {
            draw_pointer(&mut f, x, y);
        }
        assert!(f.rgba.chunks(4).any(|p| p[0] == 255));
        f.check().unwrap();
    }
}
