//! Trasmette o guarda senza finestra, e racconta che strada fa il video. Serve alle prove di rete.
//! Con AUDIO=1 trasmette anche quello che il computer suona, con WEBCAM=prova una webcam finta,
//! con MODULO=riquadri cambia compressione.
//! Uso: coppia trasmetti|guarda <server> <secondi>

use screenshare::caster::{Caster, Config};
use screenshare::receiver::Receiver;
use screenshare::source::Target;
use std::sync::Arc;
use std::time::{Duration, Instant};
use video::{synth::Scene, Codec, Params};

fn main() {
    env_logger::init();
    let a: Vec<String> = std::env::args().collect();
    let [_, what, server, secs] = &a[..] else { panic!("coppia trasmetti|guarda <server> <secondi>") };
    let end = Instant::now() + Duration::from_secs(secs.parse().expect("secondi"));
    if what == "trasmetti" {
        let webcam = std::env::var("WEBCAM").ok();
        let tiles = std::env::var("MODULO").is_ok_and(|m| m == "riquadri");
        let codec = if tiles { Codec::Tiles } else { Codec::H264 };
        let c = Caster::start(
            Config {
                target: Target::Test(if webcam.is_some() { Scene::Typing } else { Scene::Scroll }),
                params: Params { codec, ..Params::default() },
                room: "prova".into(),
                pin: "1234".into(),
                server: Some(server.clone()),
                key: String::new(),
                port: 0,
                sound: std::env::var_os("AUDIO").is_some(),
                camera: webcam,
            },
            Arc::new(|| {}),
        );
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        let s = c.status();
        println!("trasmetti: {:?} {:?} {}", s.phase, s.direct, s.notice.unwrap_or_default());
        return;
    }
    let r = Receiver::start(server.clone(), "prova".into(), "1234".into(), Arc::new(|| {}));
    let began = Instant::now();
    let (mut found, mut delays, mut seen) = (None, Vec::new(), 0);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
        let s = r.status();
        if found.is_none() && s.direct.is_some() {
            found = Some(began.elapsed().as_millis());
            delays.clear();
        }
        if s.version != seen {
            seen = s.version;
            delays.push(s.delay_ms);
        }
    }
    delays.sort_by(f32::total_cmp);
    let at = |p: usize| delays.get(delays.len() * p / 100).copied().unwrap_or(f32::NAN);
    let s = r.status();
    match (s.direct, found) {
        (Some((kind, rtt)), Some(ms)) => {
            println!("diretto via {kind} dopo {ms} ms, giro {:.1} ms", rtt.as_secs_f32() * 1e3)
        }
        _ => println!("dal server ({:?})", s.phase),
    }
    println!("immagini {}, ritardo p50 {:.0} ms, p99 {:.0} ms, {:.2} Mbps", delays.len(), at(50), at(99), s.rates.mbps);
}
