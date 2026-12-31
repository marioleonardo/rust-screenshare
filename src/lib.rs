//! Logica dell'app desktop, senza interfaccia: cattura, trasmissione, ricezione, registrazione.

pub mod agent;
mod audio;
pub mod camera;
pub mod caster;
pub mod chat;
pub mod control;
pub mod diary;
pub mod direct;
pub mod login;
mod mp4;
mod pair;
pub mod receiver;
pub mod recording;
mod rtc;
pub mod sound;
pub mod source;
pub mod speech;
pub mod summary;
pub mod team;
pub mod ui;
pub mod voice;
#[cfg(windows)]
mod wgc;

/// Avvisa l'interfaccia che c'è qualcosa di nuovo da mostrare.
pub type Notify = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Contatori aggiornati una volta al secondo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    pub fps: f32,
    pub mbps: f32,
}

struct Meter {
    since: std::time::Instant,
    frames: u32,
    bytes: usize,
}

impl Meter {
    fn new() -> Self {
        Self { since: std::time::Instant::now(), frames: 0, bytes: 0 }
    }

    fn add(&mut self, bytes: usize) {
        self.frames += 1;
        self.bytes += bytes;
    }

    fn tick(&mut self) -> Option<Rates> {
        let t = self.since.elapsed().as_secs_f32();
        if t < 1.0 {
            return None;
        }
        let r = Rates { fps: self.frames as f32 / t, mbps: self.bytes as f32 * 8.0 / t / 1e6 };
        *self = Self::new();
        Some(r)
    }
}

fn now_ms() -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |d| d.as_millis() as u64)
}
