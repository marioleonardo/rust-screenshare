//! Scene e misure uguali per le due interfacce.
use std::time::{Duration, Instant};

pub const MESSAGES: usize = 10_000;
pub const TILE: usize = 256;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scene { Idle, Scroll, Video, Four, Screen, Tiles }

pub fn scene() -> Scene {
    match std::env::args().nth(1).as_deref() {
        Some("scroll") => Scene::Scroll,
        Some("video") => Scene::Video,
        Some("four") => Scene::Four,
        Some("screen") => Scene::Screen,
        Some("tiles") => Scene::Tiles,
        _ => Scene::Idle,
    }
}

impl Scene {
    pub fn videos(self) -> usize { match self { Scene::Idle | Scene::Scroll => 0, Scene::Four => 4, _ => 1 } }
    pub fn size(self) -> (usize, usize) { if self == Scene::Four { (1280, 720) } else { (1920, 1080) } }
}

pub fn message(i: usize) -> (String, String) {
    const WHO: [&str; 4] = ["Anna Rossi", "Bruno Neri", "Carla Viola", "Dario Blu"];
    const SAY: [&str; 5] = [
        "Perché no? È già pronto 👍",
        "Ho guardato lo schermo condiviso: la parte in alto va bene, quella in basso invece si legge male quando la finestra è piccola. Provo a sistemarla oggi pomeriggio.",
        "ok",
        "Riunione alle 15, chi c'è? 🎉🚀",
        "Ecco i passi:\n1. apri il file\n2. cambia la riga\n3. salva",
    ];
    (WHO[i / 3 % 4].into(), format!("{} · {i}", SAY[i % 5]))
}

/// Un fotogramma in quattro varianti, così ogni volta è diverso davvero.
pub fn frames(w: usize, h: usize) -> Vec<Vec<u8>> {
    (0..4u32).map(|k| {
        let mut x = 7 + k;
        (0..w * h).flat_map(|i| {
            x ^= x << 13; x ^= x >> 17; x ^= x << 5;
            [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, (x >> 24) as u8 / 2 + 40 * k as u8, 255]
        }).collect()
    }).collect()
}

pub struct Meter { start: Instant, from: Option<(Instant, Duration)>, first: Option<Duration>, n: u32, cost: Duration, late: Vec<u32> }

impl Meter {
    pub fn new(start: Instant) -> Self { Meter { start, from: None, first: None, n: 0, cost: Duration::ZERO, late: vec![] } }
    /// Da chiamare a ogni disegno, con quanto è costato. Dopo dieci secondi stampa ed esce.
    pub fn frame(&mut self, cost: Duration, late: Option<Duration>) {
        self.first.get_or_insert_with(|| self.start.elapsed());
        if self.from.is_some() {
            self.n += 1; self.cost += cost;
            if let Some(l) = late { self.late.push(l.as_micros() as u32); }
        }
    }
    pub fn tick(&mut self, name: &str) {
        let now = self.start.elapsed();
        if self.first.is_none() || now < Duration::from_secs(4) { return }
        let cpu = cpu_time::ProcessTime::now().as_duration();
        let Some((t, c)) = self.from else { self.from = Some((Instant::now(), cpu)); return };
        let s = t.elapsed().as_secs_f64();
        if s < 10. { return }
        let mut sys = sysinfo::System::new();
        let pid = sysinfo::get_current_pid().unwrap();
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let mem = sys.process(pid).map_or(0, |p| p.memory()) >> 20;
        self.late.sort();
        let late = self.late.get(self.late.len() * 95 / 100).map_or("-".into(), |l| format!("{:.1}", *l as f64 / 1000.));
        println!("{name:6} {:7} fps {:5.1}  cpu {:6.1}%  mem {mem:4} MB  avvio {:4} ms  disegno {:5.2} ms  ritardo95 {late} ms",
            format!("{:?}", scene()), self.n as f64 / s, (cpu - c).as_secs_f64() / s * 100.,
            self.first.unwrap().as_millis(), self.cost.as_secs_f64() * 1000. / self.n.max(1) as f64);
        std::process::exit(0);
    }
}
