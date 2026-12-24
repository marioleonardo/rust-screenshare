//! Confronto dei moduli su schermate ripetibili: `cargo run --release -p video --bin bench -- 1920 1080 90`

use std::time::Instant;
use video::synth::{frame, Scene};
use video::{decoder, encoder, ffmpeg_encoders, psnr, Codec, Frame, Params};

fn main() {
    let n: Vec<u32> = std::env::args().skip(1).filter_map(|a| a.parse().ok()).collect();
    let (w, h, count) = (*n.first().unwrap_or(&1920), *n.get(1).unwrap_or(&1080), (*n.get(2).unwrap_or(&90)).max(2));
    let base = Params { bitrate_kbps: 6000, keyframe_secs: 60, max_height: 0, ..Params::default() };
    let mut runs = vec![
        ("Riquadri deflate", base.clone()),
        ("Riquadri lz4", Params { compact: false, ..base.clone() }),
        ("H.264", Params { codec: Codec::H264, ..base.clone() }),
        ("MJPEG", Params { codec: Codec::Mjpeg, ..base.clone() }),
        ("H.264 classico", Params { codec: Codec::H264Classic, ..base.clone() }),
    ];
    for e in ffmpeg_encoders() {
        runs.push((e, Params { codec: Codec::Ffmpeg, ffmpeg_encoder: e.to_string(), ..base.clone() }));
    }
    println!("{w}x{h}, {count} frame, banda calcolata a {} fps\n", base.fps);
    println!("| Scena | Modulo | Codifica p50 ms | p95 ms | Decodifica p50 ms | Mbps | Primo frame KB | PSNR dB | Consegnati |");
    println!("|---|---|---|---|---|---|---|---|---|");
    for scene in Scene::ALL {
        let frames: Vec<Frame> = (0..count).map(|i| frame(scene, w, h, i)).collect();
        for (name, p) in &runs {
            match run(p, &frames) {
                Ok(r) => println!("| {scene:?} | {name} | {r} |"),
                Err(e) => println!("| {scene:?} | {name} | errore: {e} |"),
            }
        }
    }
}

fn run(p: &Params, frames: &[Frame]) -> video::Result<String> {
    let (mut enc, mut dec) = (encoder(p)?, decoder(p.codec)?);
    let (mut te, mut td, mut bytes, mut first) = (vec![], vec![], 0, 0);
    let (mut out, mut quality, mut shown) = (Frame::default(), vec![], 0);
    for f in frames {
        let t = Instant::now();
        let packets = enc.encode(f, false)?;
        te.push(t.elapsed().as_secs_f64() * 1000.0);
        for e in packets {
            if first == 0 {
                first = e.data.len();
            } else {
                bytes += e.data.len();
            }
            let t = Instant::now();
            shown += dec.decode(&e.data, e.width, e.height, &mut out)? as usize;
            td.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        // Con una coda (FFmpeg) il frame decodificato è più vecchio: si confronta con il suo.
        if shown > 0 && p.codec == Codec::Ffmpeg {
            quality.push(psnr(&frames[shown - 1], &out).min(99.0));
        } else if shown > 0 {
            quality.push(psnr(f, &out).min(99.0));
        }
    }
    let pct = |v: &mut Vec<f64>, q: f64| {
        v.sort_by(f64::total_cmp);
        v.get(((v.len().max(1) - 1) as f64 * q) as usize).copied().unwrap_or(f64::NAN)
    };
    let mbps = bytes as f64 * 8.0 * 30.0 / (frames.len() - 1) as f64 / 1e6;
    Ok(format!(
        "{:.1} | {:.1} | {:.1} | {:.2} | {} | {:.1} | {}%",
        pct(&mut te, 0.5),
        pct(&mut te, 0.95),
        pct(&mut td, 0.5),
        mbps,
        first / 1024,
        quality.iter().sum::<f64>() / quality.len() as f64,
        shown * 100 / frames.len()
    ))
}
