//! Cattura vera: serve uno schermo. Su Linux: `xvfb-run cargo test --test capture -- --ignored`.

use screenshare::source::{list, Source, Target};
use std::time::{Duration, Instant};

#[test]
#[ignore = "serve uno schermo"]
fn cattura_ogni_monitor() {
    let monitors: Vec<_> = list().into_iter().filter(|c| matches!(c.target, Target::Monitor(_))).collect();
    assert!(!monitors.is_empty(), "nessun monitor trovato");
    for m in monitors {
        for _ in 0..2 {
            let mut s = Source::open(m.target, 30).unwrap();
            let start = Instant::now();
            let (mut n, mut last) = (0, None);
            while start.elapsed() < Duration::from_secs(2) {
                if let Some(f) = s.grab(Duration::from_millis(33)).unwrap() {
                    f.check().unwrap();
                    n += 1;
                    last = Some(f);
                }
            }
            let f = last.expect("nessuna immagine");
            println!("{}: {}x{}, {n} immagini in 2 s", m.label, f.width, f.height);
        }
    }
}

#[test]
#[ignore = "serve uno schermo"]
fn cattura_le_finestre() {
    for w in list().into_iter().filter(|c| matches!(c.target, Target::Window(_))) {
        let mut s = Source::open(w.target, 30).unwrap();
        let f = s.grab(Duration::from_millis(33)).unwrap().expect("nessuna immagine");
        println!("{}: {}x{}", w.label, f.width, f.height);
    }
}
