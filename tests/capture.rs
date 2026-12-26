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

/// Una finestra che cambia di continuo deve arrivare fluida, e ogni metodo deve funzionare anche da solo.
#[cfg(windows)]
#[test]
#[ignore = "serve uno schermo"]
fn finestra_fluida_su_windows() {
    use screenshare::source::Method;
    let script = "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $f = New-Object Windows.Forms.Form; \
        $f.Text = 'prova-cattura'; $f.Width = 1280; $f.Height = 720; $f.TopMost = $true; $script:n = 0; \
        $t = New-Object Windows.Forms.Timer; $t.Interval = 10; \
        $t.Add_Tick({ $script:n = ($script:n + 5) % 256; $f.BackColor = [Drawing.Color]::FromArgb($script:n, 80, 160) }); \
        $t.Start(); [Windows.Forms.Application]::Run($f)";
    let mut window = std::process::Command::new("powershell").args(["-NoProfile", "-Command", script]).spawn().unwrap();
    let start = Instant::now();
    let target = loop {
        if let Some(c) = list().into_iter().find(|c| c.label.contains("prova-cattura")) {
            break c.target;
        }
        assert!(start.elapsed() < Duration::from_secs(40), "la finestra di prova non si è aperta");
        std::thread::sleep(Duration::from_millis(200));
    };
    std::thread::sleep(Duration::from_secs(1));
    let measure = |target, method: Option<Method>| {
        let opened = match method {
            Some(m) => Source::open_with(target, 30, &[m]),
            None => Source::open(target, 30),
        };
        let mut s = opened.unwrap_or_else(|e| panic!("{method:?}: {e}"));
        let (start, mut n, mut spent, mut last) = (Instant::now(), 0, Duration::ZERO, vec![]);
        while start.elapsed() < Duration::from_secs(3) {
            let t = Instant::now();
            if let Some(f) = s.grab(Duration::from_millis(1)).unwrap() {
                f.check().unwrap();
                spent += t.elapsed();
                n += (f.rgba != last) as u32;
                last = f.rgba;
            }
            std::thread::sleep(Duration::from_millis(33).saturating_sub(t.elapsed()));
        }
        let fps = n as f32 / 3.0;
        println!(
            "{target:?} {}: {fps:.0} al secondo, {:.1} ms l'una",
            s.describe(),
            spent.as_secs_f32() * 1e3 / n.max(1) as f32
        );
        (fps, s)
    };
    let monitor = list().into_iter().find(|c| matches!(c.target, Target::Monitor(_))).unwrap().target;
    for m in Method::ALL {
        assert!(measure(monitor, Some(m)).0 > 1.0, "{m:?} non dà immagini");
    }
    measure(target, Some(Method::Gdi));
    // Le macchine di prova sono condivise e a momenti rallentano: vale la migliore di tre.
    let (mut fps, mut s) = measure(target, None);
    for _ in 0..2 {
        if fps < 20.0 {
            drop(s);
            (fps, s) = measure(target, None);
        }
    }
    assert_eq!(s.describe(), "Windows Graphics Capture");
    assert!(fps >= 20.0, "solo {fps} al secondo");
    window.kill().unwrap();
    window.wait().unwrap();
    let start = Instant::now();
    while s.grab(Duration::from_millis(33)).is_ok() {
        assert!(start.elapsed() < Duration::from_secs(5), "finestra chiusa, ma la cattura non se ne accorge");
    }
}
