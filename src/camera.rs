//! La webcam, in un riquadro sopra lo schermo o da sola.

use nokhwa::utils::{
    ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution,
};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use video::{synth, Frame};

/// Una webcam finta, per le prove.
pub const FAKE: &str = "prova";

/// Nome interno e nome da mostrare.
pub fn list() -> Vec<(String, String)> {
    let all = nokhwa::query(ApiBackend::Auto).unwrap_or_default();
    let mut out: Vec<_> = all.iter().map(|c| (c.index().as_string(), c.human_name())).collect();
    if std::env::var_os("PROJ_FAKE_CAMERA").is_some() {
        out.push((FAKE.into(), "Webcam di prova".into()));
    }
    out
}

struct Shared {
    stop: AtomicBool,
    last: Mutex<(Option<Arc<Frame>>, u64)>,
    error: Mutex<Option<String>>,
}

/// Accesa finché esiste.
pub struct Camera {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Camera {
    pub fn open(id: &str) -> Camera {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), last: Mutex::default(), error: Mutex::default() });
        let (s, id) = (shared.clone(), id.to_string());
        let thread = std::thread::spawn(move || {
            let r = if id == FAKE { fake(&s) } else { real(&s, &id) };
            if let Err(e) = r {
                *s.error.lock().unwrap() = Some(format!("La webcam non parte: {e}."));
            }
        });
        Camera { shared, thread: Some(thread) }
    }

    /// Ultima immagine e il suo numero.
    pub fn last(&self) -> (Option<Arc<Frame>>, u64) {
        self.shared.last.lock().unwrap().clone()
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            // Una webcam che non risponde non deve bloccare l'app: si spegne da sola quando può.
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

/// La webcam in una chiamata: immagini piccole, pronte da mandare. Si spegne quando si butta via.
pub struct Feed {
    pub camera: Arc<Camera>,
    stop: Arc<AtomicBool>,
}

impl Feed {
    /// `size` dice altezza e immagini al secondo.
    pub fn start(
        id: &str,
        size: impl Fn() -> (u32, u32) + Send + 'static,
        mut send: impl FnMut(Vec<u8>) + Send + 'static,
    ) -> Feed {
        let (camera, stop) = (Arc::new(Camera::open(id)), Arc::new(AtomicBool::new(false)));
        let (c, end) = (camera.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut seen = 0;
            while !end.load(Relaxed) {
                let (height, fps) = size();
                std::thread::sleep(Duration::from_millis(1000 / fps.max(1) as u64));
                let (Some(f), n) = c.last() else { continue };
                if n == seen || end.load(Relaxed) {
                    continue;
                }
                seen = n;
                match video::camera(&f, height) {
                    Ok(b) => send(b),
                    Err(e) => log::warn!("webcam: {e}"),
                }
            }
        });
        Feed { camera, stop }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        self.camera.shared.stop.store(true, Relaxed);
    }
}

impl Shared {
    fn put(&self, f: Frame) {
        let mut l = self.last.lock().unwrap();
        *l = (Some(Arc::new(f)), l.1 + 1);
    }
}

fn fake(s: &Shared) -> Result<(), String> {
    let mut n = 0;
    while !s.stop.load(Relaxed) {
        n += 1;
        let mut f = synth::frame(synth::Scene::Video, 640, 480, n);
        // Le webcam vere hanno sempre un po' di grana, ed è quella che costa.
        for p in f.rgba.as_chunks_mut::<4>().0 {
            let grain = rand::random_range(-4i16..=4);
            p[..3].iter_mut().for_each(|v| *v = (*v as i16 + grain).clamp(0, 255) as u8);
        }
        s.put(f);
        std::thread::sleep(Duration::from_millis(66));
    }
    Ok(())
}

fn real(s: &Shared, id: &str) -> Result<(), String> {
    // Prima di chiedere permessi per una webcam che non c'è più.
    if !list().iter().any(|c| c.0 == id) {
        return Err("non è collegata".into());
    }
    #[cfg(target_os = "macos")]
    {
        // Il permesso lo chiede il sistema, la prima volta.
        let (tx, rx) = std::sync::mpsc::channel();
        nokhwa::nokhwa_initialize(move |ok| {
            let _ = tx.send(ok);
        });
        if !rx.recv_timeout(Duration::from_secs(60)).unwrap_or(false) {
            return Err("serve il permesso in Impostazioni > Privacy e sicurezza > Fotocamera".into());
        }
    }
    let index = id.parse().map_or_else(|_| CameraIndex::String(id.into()), CameraIndex::Index);
    let known = [FrameFormat::YUYV, FrameFormat::NV12, FrameFormat::MJPEG, FrameFormat::RAWRGB, FrameFormat::RAWBGR];
    let open = |kind| {
        let mut c = nokhwa::Camera::new(index.clone(), RequestedFormat::with_formats(kind, &known))?;
        c.open_stream()?;
        Ok::<_, nokhwa::NokhwaError>(c)
    };
    // In un riquadro bastano 640×480, e la CPU ringrazia.
    let near = CameraFormat::new(Resolution::new(640, 480), FrameFormat::YUYV, 30);
    let mut c = open(RequestedFormatType::Closest(near))
        .or_else(|_| open(RequestedFormatType::None))
        .map_err(|e| e.to_string())?;
    let mut failures = 0;
    while !s.stop.load(Relaxed) {
        let b = match c.frame() {
            Ok(b) => b,
            Err(e) => {
                failures += 1;
                if failures > 20 {
                    return Err(e.to_string());
                }
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        failures = 0;
        let r = b.resolution();
        if let Some(f) = rgba(b.buffer(), r.width(), r.height(), b.source_frame_format()) {
            s.put(f);
        }
    }
    Ok(())
}

/// Dai formati delle webcam a RGBA. None se il pacchetto è rovinato.
fn rgba(b: &[u8], w: u32, h: u32, f: FrameFormat) -> Option<Frame> {
    let (wu, n) = (w as usize, (w * h) as usize);
    let dot = |y: u8, u: u8, v: u8| {
        let (y, u, v) = ((y as i32 - 16).max(0) * 298, u as i32 - 128, v as i32 - 128);
        let c = |x: i32| ((x + 128) >> 8).clamp(0, 255) as u8;
        [c(y + 409 * v), c(y - 100 * u - 208 * v), c(y + 516 * u), 255]
    };
    let rgba: Vec<u8> = match f {
        FrameFormat::YUYV => {
            let pairs = b.get(..n * 2)?.as_chunks::<4>().0.iter();
            pairs.flat_map(|p| [dot(p[0], p[1], p[3]), dot(p[2], p[1], p[3])]).flatten().collect()
        }
        FrameFormat::NV12 => {
            let (y, uv) = (b.get(..n)?, b.get(n..n * 3 / 2)?);
            let at = |i: usize| {
                let k = i / wu / 2 * wu + i % wu / 2 * 2;
                dot(y[i], uv[k], uv[k + 1])
            };
            (0..n).flat_map(at).collect()
        }
        FrameFormat::RAWRGB => {
            b.get(..n * 3)?.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
        }
        FrameFormat::RAWBGR => {
            b.get(..n * 3)?.as_chunks::<3>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]).collect()
        }
        FrameFormat::MJPEG => return video::jpeg(b).ok(),
        FrameFormat::GRAY => return None,
    };
    (rgba.len() == n * 4).then_some(Frame { width: w, height: h, rgba })
}

/// Mette la webcam nell'angolo in basso a destra, alta un quinto dello schermo.
pub fn overlay(screen: &mut Frame, cam: &Frame) {
    let h = (screen.height / 5).max(90).min(screen.height / 2);
    let w = (h * cam.width / cam.height.max(1)).min(screen.width / 2);
    let gap = screen.height / 40;
    if w < 16 || h < 16 || screen.width < w + gap || cam.rgba.len() < (cam.width * cam.height * 4) as usize {
        return;
    }
    let (left, top) = (screen.width - w - gap, screen.height - h - gap);
    let round = (h / 10) as i32;
    for y in 0..h {
        for x in 0..w {
            // Angoli arrotondati: fuori dall'arco resta lo schermo.
            let edge = |v: u32, n: u32| (round - v as i32).max(v as i32 - (n as i32 - 1 - round)).max(0);
            let (dx, dy) = (edge(x, w), edge(y, h));
            if dx * dx + dy * dy > round * round {
                continue;
            }
            // Specchiata non serve: chi guarda deve leggere le scritte.
            let from = ((y * cam.height / h * cam.width + x * cam.width / w) * 4) as usize;
            let to = (((top + y) * screen.width + left + x) * 4) as usize;
            screen.rgba[to..to + 4].copy_from_slice(&cam.rgba[from..from + 4]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formati_delle_webcam() {
        // Rosso, in tutti i modi in cui può arrivare.
        let (y, u, v) = (81u8, 90u8, 240u8);
        let (w, h) = (4u32, 2u32);
        let yuyv: Vec<u8> = [y, u, y, v].repeat(4);
        let nv12: Vec<u8> = [vec![y; 8], [u, v].repeat(2)].concat();
        for (b, f) in [
            (yuyv, FrameFormat::YUYV),
            (nv12, FrameFormat::NV12),
            ([255, 0, 0].repeat(8), FrameFormat::RAWRGB),
            ([0, 0, 255].repeat(8), FrameFormat::RAWBGR),
        ] {
            let i = rgba(&b, w, h, f).unwrap();
            assert!(i.rgba.chunks(4).all(|p| p[0] > 245 && p[1] < 10 && p[2] < 10), "{f:?} {:?}", &i.rgba[..4]);
            assert!(rgba(&b[..b.len() - 3], w, h, f).is_none(), "{f:?}");
        }
        assert!(rgba(b"niente", w, h, FrameFormat::MJPEG).is_none());
    }

    #[test]
    fn sta_nell_angolo_e_non_esce_mai() {
        let cam = Frame { width: 64, height: 48, rgba: vec![200; 64 * 48 * 4] };
        for (w, h) in [(1280, 720), (160, 64), (2, 2), (100, 2000), (3000, 40)] {
            let mut s = Frame::new(w, h);
            overlay(&mut s, &cam);
            assert_eq!(s.rgba.len(), (w * h * 4) as usize);
        }
        let mut s = Frame::new(1280, 720);
        overlay(&mut s, &cam);
        let at = |x: usize, y: usize| s.rgba[(y * 1280 + x) * 4];
        assert_eq!((at(1180, 640), at(10, 10), at(1279, 719)), (200, 0, 0));
    }
}
