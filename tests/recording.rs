//! Registrazione di una chiamata finta: uno schermo e due voci, poi si riapre il file con ffprobe.
//! Con MODELLO=<file del modello> ed espeak-ng prova anche la trascrizione.

use screenshare::recording::{Live, Packet, Plan, Recording, Source, Status};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::synth::{frame, Scene};
use video::team::{RATE, SAMPLES};

fn folder(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("proj-reg-{name}-{}", std::process::id()))
}

fn start(plan: Plan) -> (Recording, Sender<Packet>) {
    start_slow(plan, Duration::ZERO)
}

/// `cost`: quanto ci mette ogni immagine, come su un computer carico.
fn start_slow(plan: Plan, cost: Duration) -> (Recording, Sender<Packet>) {
    let began = Instant::now();
    let screen = move || {
        std::thread::sleep(cost);
        let n = (began.elapsed().as_millis() / 100) as u32;
        // A metà lo schermo cambia misura.
        let (w, h) = if n < 8 { (640, 360) } else { (500, 400) };
        Some((Arc::new(frame(Scene::Scroll, w, h, n)), n as u64 + 1))
    };
    let names = |p| if p == 7 { "Anna".to_string() } else { "Bruno".into() };
    Recording::start(plan, Box::new(screen), Box::new(names), Arc::new(|| {})).unwrap()
}

/// Manda una voce al ritmo giusto, come farebbe la rete.
fn say(to: &Sender<Packet>, from: Source, pcm: &[f32]) {
    let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
    let began = Instant::now();
    for (i, f) in pcm.as_chunks::<SAMPLES>().0.iter().enumerate() {
        std::thread::sleep(Duration::from_millis(i as u64 * 20).saturating_sub(began.elapsed()));
        to.send(Packet {
            from,
            seq: (65_530 + i as u32) & 0xffff,
            opus: enc.encode_vec_float(f, 1000).unwrap(),
            at: Instant::now(),
        })
        .unwrap();
    }
}

fn finish(r: Recording) -> Status {
    r.stop();
    let end = Instant::now() + Duration::from_secs(120);
    while !r.status().done {
        assert!(Instant::now() < end, "non finisce");
        std::thread::sleep(Duration::from_millis(20));
    }
    r.status()
}

fn tone(hz: f32, secs: f32) -> Vec<f32> {
    (0..(RATE as f32 * secs) as usize)
        .map(|i| (i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * 0.3)
        .collect()
}

/// Codec, durata e fotogrammi, se c'è ffprobe.
fn probe(path: &Path) -> Option<String> {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-show_entries", "stream=codec_name,width,height,nb_read_frames"])
        .args(["-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
    Some(String::from_utf8(o.stdout).unwrap())
}

fn plan(name: &str, video: bool, audio: bool) -> Plan {
    Plan { video, audio, text: None, dir: Some(folder(name)) }
}

#[test]
fn schermo_e_voci_di_tutti_in_un_file() {
    schermo_e_voci("tutto", Duration::ZERO);
}

#[test]
fn a_computer_carico_le_voci_restano_intere() {
    schermo_e_voci("carico", Duration::from_millis(300));
}

fn schermo_e_voci(name: &str, cost: Duration) {
    let (r, to) = start_slow(plan(name, true, true), cost);
    let b = to.clone();
    let other = std::thread::spawn(move || say(&b, Source::Person(8), &tone(900.0, 1.5)));
    say(&to, Source::Me, &tone(400.0, 1.5));
    other.join().unwrap();
    let s = finish(r);
    assert_eq!((s.error, s.files.len()), (None, 1));
    if let Some(p) = probe(&s.files[0]) {
        let l: Vec<&str> = p.lines().collect();
        assert!(l[0].starts_with("h264,640,360,") && l[1].starts_with("opus,"), "{p}");
        let packets: u32 = l[1].rsplit(',').next().unwrap().parse().unwrap();
        assert!((70..100).contains(&packets), "{p}");
        // Le due voci ci sono insieme, ognuna con la sua frequenza.
        let raw = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&s.files[0])
            .args(["-f", "f32le", "-ac", "1", "-ar", "48000", "-"])
            .output()
            .unwrap();
        let v: Vec<f32> = raw.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let v = &v[24_000..48_000];
        // A pezzi di 50 ms: un pacchetto in ritardo sposta la fase dell'onda, ma la voce c'è lo stesso.
        let level = |hz: f32| {
            let w = hz * std::f32::consts::TAU / RATE as f32;
            let all = v.as_chunks::<2400>().0.iter().map(|v| {
                let sum = |f: fn(f32) -> f32| v.iter().enumerate().map(|(i, x)| x * f(i as f32 * w)).sum::<f32>();
                sum(f32::sin).hypot(sum(f32::cos)) * 2.0 / v.len() as f32
            });
            all.sum::<f32>() / 10.0
        };
        let levels = [400.0, 900.0, 650.0].map(level);
        println!("livelli {levels:?}");
        assert!(levels[0] > 0.2 && levels[1] > 0.2 && levels[2] < 0.03, "{levels:?}");
    }
    std::fs::remove_dir_all(folder(name)).unwrap();
}

#[test]
fn solo_schermo_o_solo_audio() {
    let (r, to) = start(plan("schermo", true, false));
    std::thread::sleep(Duration::from_millis(1200));
    // Chi trasmette se ne va: il file si chiude da solo.
    drop(to);
    let s = finish(r);
    let p = probe(&s.files[0]);
    assert!(p.is_none_or(|p| p.starts_with("h264,") && !p.contains("opus")));

    let (r, to) = start(plan("audio", false, true));
    say(&to, Source::Person(7), &tone(400.0, 1.2));
    let s = finish(r);
    assert_eq!(s.files[0].extension().unwrap(), "m4a");
    let p = probe(&s.files[0]);
    assert!(p.is_none_or(|p| p.starts_with("opus,") && !p.contains("h264")));
    ["schermo", "audio"].iter().for_each(|n| std::fs::remove_dir_all(folder(n)).unwrap());
}

fn speak(voice: &str, text: &str) -> Vec<f32> {
    let o = Command::new("sh")
        .args([
            "-c",
            "espeak-ng -v \"$0\" -s 140 --stdout \"$1\" | ffmpeg -v error -i - -f f32le -ac 1 -ar 48000 -",
            voice,
            text,
        ])
        .output()
        .unwrap();
    o.stdout.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect::<Vec<_>>()
}

#[test]
fn trascrive_in_piu_lingue_e_sa_chi_parla() {
    let Some(model) = std::env::var_os("MODELLO").map(PathBuf::from) else { return };
    let (r, to) = start(Plan { text: Some((model, String::new())), ..plan("testo", false, false) });
    say(&to, Source::Person(7), &speak("it", "Buongiorno a tutti, oggi parliamo del nuovo progetto e delle scadenze."));
    std::thread::sleep(Duration::from_millis(900));
    say(
        &to,
        Source::Me,
        &speak("en", "Good morning everyone, the meeting starts now and we have a lot of work to do."),
    );
    let s = finish(r);
    println!("{:#?}", s.lines);
    assert_eq!(s.error, None);
    let of = |who: &str| s.lines.iter().filter(|l| l.who == who).map(|l| l.text.to_lowercase()).collect::<String>();
    assert!(of("Anna").contains("progetto") && of("Io").contains("meeting"));
    assert_eq!(s.files.len(), 2);
    assert!(std::fs::read_to_string(&s.files[1]).unwrap().contains("] Anna: "));
    std::fs::remove_dir_all(folder("testo")).unwrap();
}

#[test]
fn sottotitoli_mentre_si_parla() {
    let Some(model) = std::env::var_os("MODELLO").map(PathBuf::from) else { return };
    let (tx, rx) = std::sync::mpsc::channel();
    let heard = move |from, text| drop(tx.send((from, text)));
    let (live, to) = Live::start(model, "it".into(), heard, Arc::new(|| {}));
    say(&to, Source::Person(7), &speak("it", "Buongiorno a tutti, oggi parliamo del nuovo progetto."));
    let start = Instant::now();
    let (from, text) = rx.recv_timeout(Duration::from_secs(30)).expect("niente sottotitoli");
    println!("dopo {:?}: {text}", start.elapsed());
    assert!(from == Source::Person(7) && text.to_lowercase().contains("progetto"), "{text}");
    drop(live);
    // Chi ascoltava se ne va da solo.
    let gone = || to.send(Packet { from: Source::Me, seq: 0, opus: vec![], at: Instant::now() }).is_err();
    let end = Instant::now();
    while !gone() {
        assert!(end.elapsed() < Duration::from_secs(3), "è rimasto acceso");
        std::thread::sleep(Duration::from_millis(20));
    }
}
