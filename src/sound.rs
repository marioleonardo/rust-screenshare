//! L'audio del computer di chi trasmette: Opus stereo, niente quando c'è silenzio.

use crate::audio::{self, Error};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use video::proto::MAX_SOUND;
use video::team::{RATE, SAMPLES};

/// Misurato con scripts/audio.py: sopra si guadagna poco, sotto si sente.
pub const BITRATE: i32 = 96_000;
const FRAME: usize = SAMPLES * 2;
/// Quanto si tiene da parte prima di suonare, e quanto ritardo si accetta.
const CUSHION: usize = 3;
const LATE: usize = 14;

pub fn encoder(bitrate: i32) -> Result<opus::Encoder, opus::Error> {
    let mut e = opus::Encoder::new(RATE, opus::Channels::Stereo, opus::Application::LowDelay)?;
    e.set_bitrate(opus::Bitrate::Bits(bitrate))?;
    e.set_complexity(5)?;
    Ok(e)
}

/// Finché esiste manda quello che il computer suona.
pub struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// `send` riceve un pacchetto ogni 20 ms; `failed` il motivo, se non si può.
    pub fn start(send: impl FnMut(Vec<u8>) + Send + 'static, failed: impl FnOnce(String) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::spawn(move || {
            if let Err(e) = capture(&s, send) {
                failed(format!("L'audio del computer non parte: {e}."));
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn capture(stop: &AtomicBool, mut send: impl FnMut(Vec<u8>)) -> Result<(), Error> {
    let mut enc = encoder(BITRATE)?;
    let mut dev = audio::computer()?;
    let mut ready: Vec<f32> = Vec::new();
    let mut quiet = 0;
    let mut checked = Instant::now();
    while !stop.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(10));
        let look = checked.elapsed() > Duration::from_secs(2);
        if dev.broken.load(Relaxed) || look && (dev.moved)() {
            // Cuffie staccate, uscita cambiata: si riparte da quella nuova.
            std::thread::sleep(Duration::from_millis(300));
            dev = audio::computer()?;
        }
        if look {
            checked = Instant::now();
        }
        let raw: Vec<f32> = dev.ring.lock().unwrap().drain(..).collect();
        dev.resampler.run(&raw, &mut ready);
        while ready.len() >= FRAME {
            let f: Vec<f32> = ready.drain(..FRAME).collect();
            audio::heard(f.chunks(2).map(|c| (c[0] + c[1]) * 0.5));
            let silent = f.iter().all(|v| v.abs() < 1e-4);
            quiet = if silent { quiet + 1 } else { 0 };
            // La voce dei colleghi esce da qui: rimandarla farebbe eco a loro.
            if quiet > 10 || audio::anyone_talking() {
                continue;
            }
            if let Ok(p) = enc.encode_vec_float(&f, MAX_SOUND) {
                send(p);
            }
        }
    }
    Ok(())
}

/// Suona l'audio che arriva. Gli altoparlanti si accendono al primo pacchetto.
pub struct Player {
    tx: Option<Sender<(u32, Vec<u8>)>>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn start() -> Self {
        let (tx, rx) = channel::<(u32, Vec<u8>)>();
        let thread = std::thread::spawn(move || {
            let (mut out, mut queue): (Option<audio::Device>, _) = (None, Queue::new());
            let mut last = Instant::now();
            loop {
                let m = if out.is_some() {
                    rx.recv_timeout(Duration::from_millis(5))
                } else {
                    rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match m {
                    Ok((seq, p)) => {
                        last = Instant::now();
                        queue.push(seq, p);
                        if out.is_none() {
                            out = audio::speakers(2, None).ok();
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if last.elapsed() > Duration::from_secs(5) || out.as_ref().is_some_and(|o| o.broken.load(Relaxed)) {
                    out = None;
                }
                let Some(o) = &mut out else { continue };
                if o.ring.lock().unwrap().is_empty() {
                    queue.dry();
                }
                while o.ring.lock().unwrap().len() < o.rate as usize * 2 / 25 {
                    let Some(v) = queue.pull() else { break };
                    audio::heard(v.chunks(2).map(|c| (c[0] + c[1]) * 0.5));
                    let mut ready = Vec::with_capacity(v.len() + 8);
                    o.resampler.run(&v, &mut ready);
                    o.ring.lock().unwrap().extend(ready);
                }
            }
        });
        Self { tx: Some(tx), thread: Some(thread) }
    }

    pub fn push(&self, seq: u32, opus: &[u8]) {
        if let Some(t) = &self.tx {
            let _ = t.send((seq, opus.to_vec()));
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// I pacchetti arrivano in ordine: qui si assorbono solo gli sbalzi e i salti.
pub struct Queue {
    dec: Option<opus::Decoder>,
    all: VecDeque<(u32, Vec<u8>)>,
    next: Option<u32>,
    since: Instant,
    cushion: usize,
}

impl Default for Queue {
    fn default() -> Self {
        Self::new()
    }
}

impl Queue {
    pub fn new() -> Self {
        let dec = opus::Decoder::new(RATE, opus::Channels::Stereo).ok();
        Self { dec, all: VecDeque::new(), next: None, since: Instant::now(), cushion: CUSHION }
    }

    pub fn push(&mut self, seq: u32, p: Vec<u8>) {
        if self.all.is_empty() {
            self.since = Instant::now();
        }
        self.all.push_back((seq, p));
        // Troppo indietro: si torna al presente.
        if self.all.len() > LATE {
            self.all.drain(..LATE - self.cushion);
        }
    }

    /// Gli altoparlanti sono rimasti senza: si riparte con un po' più di scorta.
    fn dry(&mut self) {
        if self.next.take().is_some() && self.since.elapsed() < Duration::from_millis(200) {
            self.cushion = (self.cushion + 1).min(LATE / 2);
        }
    }

    /// Altri 20 ms, o None se non c'è nulla da suonare.
    pub fn pull(&mut self) -> Option<Vec<f32>> {
        let wait = Duration::from_millis(20 * self.cushion as u64);
        if self.next.is_none() && self.all.len() < self.cushion && self.since.elapsed() < wait {
            return None;
        }
        let (seq, p) = self.all.front()?;
        let mut out = vec![0.0; FRAME];
        let dec = self.dec.as_mut()?;
        // Un buco breve si maschera, uno lungo si salta.
        let gap = self.next.map_or(0, |n| seq.wrapping_sub(n));
        if (1..=2).contains(&gap) {
            self.next = self.next.map(|n| n.wrapping_add(1));
            return dec.decode_float(&[], &mut out, false).ok().map(|_| out);
        }
        self.next = Some(seq.wrapping_add(1));
        let r = dec.decode_float(p, &mut out, false);
        self.all.pop_front();
        r.ok().map(|_| out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(i: usize) -> [f32; 2] {
        let t = i as f32 / RATE as f32;
        let f = |hz: f32| (t * hz * std::f32::consts::TAU).sin();
        [f(440.0) * 0.2 + f(3000.0) * 0.1, f(660.0) * 0.2]
    }

    #[test]
    fn stereo_da_un_capo_all_altro() {
        let (mut enc, mut q) = (encoder(BITRATE).unwrap(), Queue::new());
        let (mut out, mut bytes) = (Vec::new(), 0);
        for n in 0..200usize {
            let f: Vec<f32> = (0..SAMPLES).flat_map(|i| song(n * SAMPLES + i)).collect();
            let p = enc.encode_vec_float(&f, MAX_SOUND).unwrap();
            bytes += p.len();
            // Due pacchetti persi non devono fermare il resto.
            if n != 50 && n != 51 {
                q.push(n as u32, p);
            }
            out.extend(q.pull().unwrap_or_default());
        }
        let kbps = bytes * 8 / 4000;
        assert!((40..130).contains(&kbps), "{kbps} kbps");
        // Ogni canale tiene il suo suono: a destra non deve arrivare il 440.
        let tone = |c: usize, hz: f32| {
            let v: Vec<f32> = out[FRAME * 100..FRAME * 150].iter().skip(c).step_by(2).copied().collect();
            let w = hz * std::f32::consts::TAU / RATE as f32;
            let (s, k) = v
                .iter()
                .enumerate()
                .fold((0.0, 0.0), |(s, k), (i, x)| (s + x * (i as f32 * w).sin(), k + x * (i as f32 * w).cos()));
            (s * s + k * k).sqrt() * 2.0 / v.len() as f32
        };
        assert!(tone(0, 440.0) > 0.15 && tone(1, 660.0) > 0.15);
        assert!(tone(1, 440.0) < 0.02 && tone(0, 660.0) < 0.02);
    }

    #[test]
    fn in_ritardo_si_torna_al_presente() {
        let mut enc = encoder(BITRATE).unwrap();
        let p = enc.encode_vec_float(&vec![0.1; FRAME], MAX_SOUND).unwrap();
        let mut q = Queue::new();
        (0..100).for_each(|n| q.push(n, p.clone()));
        let mut n = 0;
        while q.pull().is_some() {
            n += 1;
        }
        assert!(n <= LATE, "{n}");
    }
}
