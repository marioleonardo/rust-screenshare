//! Prova di carico: `loadtest <indirizzo> <spettatori> <secondi> <fps> <kbps> [indirizzo lento]`
//! Col secondo indirizzo, metà degli spettatori passa di lì e si misura a parte.

use futures_util::{SinkExt, StreamExt};
use relay::client::connect;
use relay::tokio_tungstenite::tungstenite::Message;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use video::proto::{pack, unpack, Msg, Role};
use video::{Codec, Encoded};

#[derive(Default)]
struct Stats {
    connected: AtomicUsize,
    failed: AtomicUsize,
    frames: AtomicU64,
    bytes: AtomicU64,
    delays: Mutex<Vec<u32>>,
}

/// Microsecondi: più fini dei millisecondi del protocollo, bastano per la prova.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as u64
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize, d: u64| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let addr = a.first().cloned().unwrap_or("127.0.0.1:7878".into());
    let (viewers, secs, fps, kbps) = (num(1, 500), num(2, 10), num(3, 30).max(1), num(4, 2000));
    let slow = a.get(5).cloned();
    let key = std::env::var("PUBLISH_KEY").unwrap_or_default();
    let mut p = connect(&addr, Role::Publisher, "loadtest", "", &key).await.expect("caster");
    let groups = [Arc::new(Stats::default()), Arc::new(Stats::default())];
    let size = (kbps * 1000 / 8 / fps) as usize;
    let send = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_micros(1_000_000 / fps));
        let mut want = true;
        for seq in 0.. {
            loop {
                tokio::select! {
                    _ = tick.tick() => break,
                    m = p.next() => match m {
                        Some(Ok(Message::Text(t))) => want |= t.as_str() == Msg::NeedKey.json(),
                        Some(Ok(_)) => {}
                        _ => return,
                    }
                }
            }
            let e = Encoded { key: want, width: 1920, height: 1080, data: vec![seq as u8; size] };
            want = false;
            if p.send(Message::binary(pack(Codec::Tiles, seq, now(), &e))).await.is_err() {
                return;
            }
        }
    });
    for chunk in 0..viewers.div_ceil(100) {
        for i in 0..100.min(viewers - chunk * 100) {
            let (addr, s) = match &slow {
                Some(slow) if i % 2 == 1 => (slow.clone(), groups[1].clone()),
                _ => (addr.clone(), groups[0].clone()),
            };
            tokio::spawn(async move {
                let Ok(mut ws) = connect(&addr, Role::Viewer, "loadtest", "", "").await else {
                    s.failed.fetch_add(1, Relaxed);
                    return;
                };
                s.connected.fetch_add(1, Relaxed);
                while let Some(Ok(m)) = ws.next().await {
                    if let Message::Binary(b) = m {
                        let n = s.frames.fetch_add(1, Relaxed);
                        s.bytes.fetch_add(b.len() as u64, Relaxed);
                        if n.is_multiple_of(17) {
                            if let Ok((h, _)) = unpack(&b) {
                                s.delays.lock().unwrap().push(now().saturating_sub(h.time_ms) as u32);
                            }
                        }
                    }
                }
            });
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    groups.iter().for_each(|s| s.delays.lock().unwrap().clear());
    let before = groups.each_ref().map(|s| (s.frames.load(Relaxed), s.bytes.load(Relaxed)));
    tokio::time::sleep(Duration::from_secs(secs)).await;
    for (i, s) in groups.iter().enumerate().take(if slow.is_some() { 2 } else { 1 }) {
        let (f, b) = (s.frames.load(Relaxed) - before[i].0, s.bytes.load(Relaxed) - before[i].1);
        let mut d = std::mem::take(&mut *s.delays.lock().unwrap());
        d.sort_unstable();
        let pct = |q: f64| d.get((d.len() as f64 * q) as usize).map_or(f64::NAN, |v| *v as f64 / 1000.0);
        let ok = s.connected.load(Relaxed);
        println!(
            "{}: {ok} spettatori ({} falliti), fps medi {:.1}/{fps}, {:.2} Gbps, ritardo p50 {:.1} ms, p99 {:.1} ms",
            ["diretti", "lenti"][i],
            s.failed.load(Relaxed),
            f as f64 / secs as f64 / ok.max(1) as f64,
            b as f64 * 8.0 / secs as f64 / 1e9,
            pct(0.5),
            pct(0.99)
        );
    }
    send.abort();
}
