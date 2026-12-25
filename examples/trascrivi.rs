//! Prova un modello su registrazioni mono a 16 kHz: `trascrivi modello lingua file.f32...`
//! Per ognuna scrive i secondi impiegati, quanto dura e il testo.

use screenshare::speech::{Engine, RATE};
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut e = Engine::load(a[1].as_ref(), if a[2] == "auto" { "" } else { &a[2] }).unwrap();
    for f in &a[3..] {
        let raw = std::fs::read(f).unwrap();
        let pcm: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let secs = pcm.len() as f32 / RATE as f32;
        let t = Instant::now();
        let lines = e.lines(String::new(), Duration::ZERO, pcm).unwrap();
        let text: Vec<_> = lines.into_iter().map(|l| l.text).collect();
        println!("{:.2}\t{secs:.2}\t{}", t.elapsed().as_secs_f32(), text.join(" "));
    }
}
