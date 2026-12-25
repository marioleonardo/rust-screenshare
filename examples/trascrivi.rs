//! Prova un modello su una registrazione: `trascrivi modello lingua file.f32` (mono, 16 kHz).
//! Scrive il testo e quanto ci ha messo, in rapporto alla durata.

use screenshare::speech::{Engine, RATE};
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let raw = std::fs::read(&a[3]).unwrap();
    let pcm: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let secs = pcm.len() as f32 / RATE as f32;
    let mut e = Engine::load(a[1].as_ref(), if a[2] == "auto" { "" } else { &a[2] }).unwrap();
    if std::env::var_os("WARM").is_some() {
        e.lines(String::new(), Duration::ZERO, vec![0.0; 16000]).unwrap();
    }
    let t = Instant::now();
    let lines = e.lines(String::new(), Duration::ZERO, pcm).unwrap();
    let text: Vec<_> = lines.into_iter().map(|l| l.text).collect();
    println!("{:.2}\t{}", t.elapsed().as_secs_f32() / secs, text.join(" "));
}
