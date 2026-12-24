//! La voce: Opus a 24 kbps, un pacchetto ogni 20 ms, niente quando si tace.
//! Gli altoparlanti si accendono quando qualcuno parla; il microfono solo quando lo decide chi lo usa.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use sonora::config::{EchoCanceller, GainController2, HighPassFilter, NoiseSuppression};
use sonora::{AudioProcessing, StreamConfig};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use video::team::{MAX_VOICE, RATE, SAMPLES};

const TEN_MS: usize = SAMPLES / 2;
/// Pacchetti tenuti da parte per assorbire gli sbalzi della rete.
const CUSHION: usize = 2;
/// Oltre questi si recupera saltando, invece di restare in ritardo.
const TOO_MANY: usize = 8;
/// Dopo questo silenzio gli altoparlanti si spengono.
const REST: Duration = Duration::from_secs(5);

type Error = Box<dyn std::error::Error + Send + Sync>;

struct Speaker {
    dec: opus::Decoder,
    queue: BTreeMap<i64, Vec<u8>>,
    last: i64,
    next: Option<i64>,
    missing: u32,
    first: Instant,
}

/// Unisce le voci di tutti.
#[derive(Default)]
pub struct Mixer {
    speakers: HashMap<(u32, u32), Speaker>,
}

impl Mixer {
    pub fn push(&mut self, share: u32, by: u32, seq: u16, data: &[u8]) {
        let s = match self.speakers.entry((share, by)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let Ok(dec) = opus::Decoder::new(RATE, opus::Channels::Mono) else { return };
                e.insert(Speaker {
                    dec,
                    queue: BTreeMap::new(),
                    last: seq as i64,
                    next: None,
                    missing: 0,
                    first: Instant::now(),
                })
            }
        };
        // Il contatore riparte da zero ogni 65536 pacchetti.
        let at = s.last + (seq.wrapping_sub(s.last as u16) as i16) as i64;
        s.last = s.last.max(at);
        if s.queue.is_empty() {
            s.first = Instant::now();
        }
        if s.next.is_none_or(|n| at >= n) {
            s.queue.insert(at, data.to_vec());
        }
        // Senza altoparlanti nessuno svuota la coda.
        if s.queue.len() > 50 {
            s.queue.pop_first();
        }
    }

    /// I prossimi 20 ms, o None se nessuno sta parlando.
    pub fn pull(&mut self) -> Option<Vec<f32>> {
        let mut out: Option<Vec<f32>> = None;
        for s in self.speakers.values_mut() {
            if let Some(v) = s.pull() {
                let o = out.get_or_insert_with(|| vec![0.0; SAMPLES]);
                o.iter_mut().zip(v).for_each(|(o, v)| *o += v);
            }
        }
        // Tante voci insieme non devono gracchiare.
        if let Some(o) = &mut out {
            o.iter_mut().for_each(|v| {
                *v = if v.abs() > 0.8 { v.signum() * (0.8 + 0.2 * ((v.abs() - 0.8) * 5.0).tanh()) } else { *v }
            });
        }
        out
    }

    pub fn forget(&mut self, share: u32) {
        self.speakers.retain(|k, _| k.0 != share);
    }
}

impl Speaker {
    fn pull(&mut self) -> Option<Vec<f32>> {
        let next = match self.next {
            Some(n) => n,
            None => {
                let first = *self.queue.first_key_value()?.0;
                if self.queue.len() < CUSHION && self.first.elapsed() < Duration::from_millis(40) {
                    return None;
                }
                first
            }
        };
        let mut out = vec![0.0; SAMPLES];
        let mut at = next;
        while self.queue.len() > TOO_MANY {
            if let Some((k, d)) = self.queue.pop_first() {
                let _ = self.dec.decode_float(&d, &mut out, false);
                at = k + 1;
            }
        }
        let ok = if let Some(d) = self.queue.remove(&at) {
            self.missing = 0;
            self.dec.decode_float(&d, &mut out, false)
        } else {
            self.missing += 1;
            if self.missing > 3 {
                // Ha smesso di parlare: si riparte dal prossimo pacchetto.
                (self.next, self.missing) = (None, 0);
                return None;
            }
            match self.queue.get(&(at + 1)) {
                Some(d) => self.dec.decode_float(d, &mut out, true),
                None => self.dec.decode_float(&[], &mut out, false),
            }
        };
        self.next = Some(at + 1);
        ok.ok().map(|_| out)
    }
}

/// Dal microfono ai pacchetti: toglie eco e rumore, livella il volume, tace se si tace.
pub struct Mouth {
    apm: AudioProcessing,
    enc: opus::Encoder,
    half: Vec<f32>,
    /// Ultimi pacchetti di silenzio, per non mangiarsi la prima sillaba.
    before: VecDeque<Vec<f32>>,
    floor: f32,
    hang: u32,
    pub level: f32,
}

impl Mouth {
    pub fn new() -> Result<Mouth, Error> {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip)?;
        enc.set_bitrate(opus::Bitrate::Bits(24_000))?;
        enc.set_inband_fec(true)?;
        enc.set_packet_loss_perc(5)?;
        enc.set_complexity(5)?;
        let one = StreamConfig::new(RATE, 1);
        let config = sonora::Config {
            high_pass_filter: Some(HighPassFilter::default()),
            echo_canceller: Some(EchoCanceller::default()),
            noise_suppression: Some(NoiseSuppression::default()),
            gain_controller2: Some(GainController2 {
                adaptive_digital: Some(Default::default()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let apm = AudioProcessing::builder().config(config).capture_config(one).render_config(one).build();
        Ok(Mouth { apm, enc, half: Vec::new(), before: VecDeque::new(), floor: 0.001, hang: 0, level: 0.0 })
    }

    /// Quello che esce dagli altoparlanti, 10 ms alla volta: è l'eco da togliere.
    pub fn heard(&mut self, ten: &[f32]) {
        let mut out = vec![0.0; TEN_MS];
        let _ = self.apm.process_render_f32(&[ten], &mut [&mut out]);
    }

    /// 10 ms di microfono; ogni due restituisce i pacchetti da mandare, se si sta parlando.
    pub fn say(&mut self, ten: &[f32]) -> Vec<Vec<u8>> {
        let mut out = vec![0.0; TEN_MS];
        if self.apm.process_capture_f32(&[ten], &mut [&mut out]).is_err() {
            return Vec::new();
        }
        self.half.extend_from_slice(&out);
        if self.half.len() < SAMPLES {
            return Vec::new();
        }
        let frame = std::mem::take(&mut self.half);
        self.level = (frame.iter().map(|v| v * v).sum::<f32>() / SAMPLES as f32).sqrt();
        // Il rumore di fondo si impara piano quando sale, subito quando scende.
        self.floor = if self.level < self.floor { self.level } else { self.floor * 1.005 + 1e-7 }.clamp(1e-5, 0.02);
        if self.level > (self.floor * 3.0).max(0.003) {
            self.hang = 15;
        } else {
            self.hang = self.hang.saturating_sub(1);
        }
        if self.hang == 0 {
            self.before.push_back(frame);
            if self.before.len() > 2 {
                self.before.pop_front();
            }
            return Vec::new();
        }
        let frames = self.before.drain(..).chain([frame]).collect::<Vec<_>>();
        frames.iter().filter_map(|f| self.enc.encode_vec_float(f, MAX_VOICE).ok()).collect()
    }
}

/// Cambio di frequenza lineare, sufficiente per la voce.
struct Resampler {
    step: f64,
    at: f64,
    last: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { step: from as f64 / to as f64, at: 0.0, last: 0.0 }
    }

    fn run(&mut self, input: &[f32], out: &mut impl Extend<f32>) {
        if self.step == 1.0 {
            return out.extend(input.iter().copied());
        }
        while (self.at as usize) < input.len() {
            let i = self.at as usize;
            let a = if i == 0 { self.last } else { input[i - 1] };
            let t = self.at.fract() as f32;
            out.extend([a + (input[i] - a) * t]);
            self.at += self.step;
        }
        self.at -= input.len() as f64;
        self.last = input.last().copied().unwrap_or(self.last);
    }
}

type Ring = Arc<Mutex<VecDeque<f32>>>;

struct Device {
    _stream: cpal::Stream,
    ring: Ring,
    rate: u32,
    resampler: Resampler,
    broken: Arc<AtomicBool>,
}

/// 48 kHz se il dispositivo li sa fare, altrimenti la sua frequenza.
fn pick(all: impl Iterator<Item = cpal::SupportedStreamConfigRange>) -> Option<cpal::SupportedStreamConfig> {
    use SampleFormat::*;
    let mut best: Vec<_> = all.filter(|c| matches!(c.sample_format(), F32 | I16 | I32 | U16)).collect();
    best.sort_by_key(|c| {
        let has = c.min_sample_rate() <= RATE && RATE <= c.max_sample_rate();
        (!has, c.sample_format() != F32, c.sample_format() != I16, c.channels())
    });
    let c = best.into_iter().next()?;
    let rate = RATE.clamp(c.min_sample_rate(), c.max_sample_rate());
    Some(c.with_sample_rate(rate))
}

fn speakers() -> Result<Device, Error> {
    let d = cpal::default_host().default_output_device().ok_or("nessun altoparlante")?;
    let c = pick(d.supported_output_configs()?).ok_or("altoparlante non utilizzabile")?;
    fn build<T: SizedSample + FromSample<f32>>(
        d: &cpal::Device,
        c: cpal::StreamConfig,
        ring: Ring,
        broken: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, Error> {
        let n = c.channels as usize;
        let play = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            let mut r = ring.lock().unwrap();
            for f in out.chunks_mut(n) {
                f.fill(T::from_sample(r.pop_front().unwrap_or(0.0)));
            }
        };
        Ok(d.build_output_stream(c, play, move |_| broken.store(true, Relaxed), None)?)
    }
    let (ring, broken) = (Ring::default(), Arc::default());
    let (r, b, f) = (Arc::clone(&ring), Arc::clone(&broken), c.sample_format());
    let rate = c.sample_rate();
    let c = c.config();
    let stream = match f {
        SampleFormat::F32 => build::<f32>(&d, c, r, b),
        SampleFormat::I16 => build::<i16>(&d, c, r, b),
        SampleFormat::I32 => build::<i32>(&d, c, r, b),
        _ => build::<u16>(&d, c, r, b),
    }?;
    stream.play()?;
    Ok(Device { _stream: stream, ring, rate, resampler: Resampler::new(RATE, rate), broken })
}

fn microphone() -> Result<Device, Error> {
    let d = cpal::default_host().default_input_device().ok_or("nessun microfono")?;
    let c = pick(d.supported_input_configs()?).ok_or("microfono non utilizzabile")?;
    fn build<T: SizedSample>(
        d: &cpal::Device,
        c: cpal::StreamConfig,
        ring: Ring,
        broken: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, Error>
    where
        f32: FromSample<T>,
    {
        let n = c.channels as usize;
        let max = c.sample_rate as usize;
        let take = move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut r = ring.lock().unwrap();
            r.extend(data.chunks(n).map(|f| f.iter().map(|v| f32::from_sample(*v)).sum::<f32>() / n as f32));
            while r.len() > max {
                r.pop_front();
            }
        };
        Ok(d.build_input_stream(c, take, move |_| broken.store(true, Relaxed), None)?)
    }
    let (ring, broken) = (Ring::default(), Arc::default());
    let (r, b, f) = (Arc::clone(&ring), Arc::clone(&broken), c.sample_format());
    let rate = c.sample_rate();
    let c = c.config();
    let stream = match f {
        SampleFormat::F32 => build::<f32>(&d, c, r, b),
        SampleFormat::I16 => build::<i16>(&d, c, r, b),
        SampleFormat::I32 => build::<i32>(&d, c, r, b),
        _ => build::<u16>(&d, c, r, b),
    }?;
    stream.play()?;
    Ok(Device { _stream: stream, ring, rate, resampler: Resampler::new(rate, RATE), broken })
}

enum Do {
    Play { share: u32, by: u32, seq: u16, data: Vec<u8> },
    Forget(u32),
    Mic(bool),
    Quit,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// Vero solo se il microfono è davvero aperto.
    pub mic: bool,
    /// Volume di chi parla, 0-1.
    pub level: f32,
    pub playing: bool,
    /// Si voleva aprire il microfono ma non è stato possibile.
    pub failed: bool,
    pub error: Option<String>,
}

pub struct Voice {
    tx: Sender<Do>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

impl Voice {
    /// `send` riceve i pacchetti da mandare.
    pub fn start(send: impl FnMut(Vec<u8>) + Send + 'static) -> Voice {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let s = status.clone();
        Voice { tx, status, thread: Some(std::thread::spawn(move || run(rx, &s, send))) }
    }

    pub fn play(&self, share: u32, by: u32, seq: u16, data: &[u8]) {
        let _ = self.tx.send(Do::Play { share, by, seq, data: data.to_vec() });
    }

    pub fn forget(&self, share: u32) {
        let _ = self.tx.send(Do::Forget(share));
    }

    pub fn mic(&self, on: bool) {
        if on {
            let mut s = self.status.lock().unwrap();
            (s.failed, s.error) = (false, None);
        }
        let _ = self.tx.send(Do::Mic(on));
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.tx.send(Do::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(rx: Receiver<Do>, status: &Mutex<Status>, mut send: impl FnMut(Vec<u8>)) {
    let mut mixer = Mixer::default();
    let mut out: Option<Device> = None;
    let mut mic: Option<(Device, Mouth, VecDeque<f32>)> = None;
    let mut last = Instant::now();
    let mut retry = Instant::now();
    loop {
        // Se nessuno parla questo thread dorme e basta.
        let first = if out.is_some() || mic.is_some() {
            match rx.recv_timeout(Duration::from_millis(5)) {
                Ok(d) => Some(d),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(d) => Some(d),
                Err(_) => return,
            }
        };
        for d in first.into_iter().chain(rx.try_iter().take(100)) {
            match d {
                Do::Play { share, by, seq, data } => {
                    last = Instant::now();
                    mixer.push(share, by, seq, &data);
                    if out.is_none() && retry <= last {
                        match speakers() {
                            Ok(d) => out = Some(d),
                            Err(e) => {
                                retry = last + REST;
                                log::warn!("altoparlanti: {e}");
                                status.lock().unwrap().error = Some("Non trovo altoparlanti o cuffie.".into());
                            }
                        }
                    }
                }
                Do::Forget(share) => mixer.forget(share),
                Do::Mic(false) => mic = None,
                Do::Mic(true) if mic.is_none() => {
                    let open = || Ok::<_, Error>((microphone()?, Mouth::new()?, VecDeque::new()));
                    match open() {
                        Ok(m) => (mic, status.lock().unwrap().error) = (Some(m), None),
                        Err(e) => {
                            log::warn!("microfono: {e}");
                            let hint =
                                "Il microfono non si apre: controlla che sia collegato e che l'app abbia il permesso.";
                            let mut s = status.lock().unwrap();
                            (s.failed, s.error) = (true, Some(hint.into()));
                        }
                    }
                }
                Do::Mic(true) => {}
                Do::Quit => return,
            }
        }
        if last.elapsed() > REST || out.as_ref().is_some_and(|o| o.broken.load(Relaxed)) {
            out = None;
        }
        if mic.as_ref().is_some_and(|m| m.0.broken.load(Relaxed)) {
            mic = None;
            let mut s = status.lock().unwrap();
            (s.failed, s.error) = (true, Some("Il microfono si è scollegato.".into()));
        }
        if let Some(o) = &mut out {
            // Circa 40 ms pronti da suonare.
            while o.ring.lock().unwrap().len() < o.rate as usize / 25 {
                let Some(v) = mixer.pull() else { break };
                if let Some((_, mouth, _)) = &mut mic {
                    v.chunks(TEN_MS).for_each(|t| mouth.heard(t));
                }
                let mut ready = Vec::with_capacity(v.len() + 8);
                o.resampler.run(&v, &mut ready);
                o.ring.lock().unwrap().extend(ready);
            }
        }
        if let Some((d, mouth, waiting)) = &mut mic {
            let raw: Vec<f32> = d.ring.lock().unwrap().drain(..).collect();
            d.resampler.run(&raw, waiting);
            while waiting.len() >= TEN_MS {
                let ten: Vec<f32> = waiting.drain(..TEN_MS).collect();
                mouth.say(&ten).into_iter().for_each(&mut send);
            }
        }
        let mut s = status.lock().unwrap();
        s.mic = mic.is_some();
        s.playing = out.is_some();
        s.level = mic.as_ref().map_or(0.0, |m| (m.1.level * 6.0).min(1.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Qualcosa di simile a una voce: armoniche con volume che va e viene.
    fn talk(i: usize) -> f32 {
        let t = i as f32 / RATE as f32;
        let env = (t * 3.0 * std::f32::consts::TAU).sin().max(0.0);
        let f = 140.0 + 30.0 * (t * 1.7).sin();
        (1..12).map(|h| (t * f * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum::<f32>() * env * 0.12
    }

    fn power(v: &[f32]) -> f32 {
        v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32
    }

    #[test]
    fn si_sente_e_pesa_poco() {
        let (mut mouth, mut mixer) = (Mouth::new().unwrap(), Mixer::default());
        let (mut bytes, mut seq, mut out) = (0, 0u16, Vec::new());
        for n in 0..500 {
            let ten: Vec<f32> = (0..TEN_MS).map(|i| talk(n * TEN_MS + i)).collect();
            for p in mouth.say(&ten) {
                bytes += p.len() + 12;
                mixer.push(1, 1, seq, &p);
                seq = seq.wrapping_add(1);
            }
            if n % 2 == 1 {
                out.extend(mixer.pull().unwrap_or(vec![0.0; SAMPLES]));
            }
        }
        let kbps = bytes as f32 * 8.0 / 5000.0;
        assert!((5.0..40.0).contains(&kbps), "{kbps} kbps");
        assert!(power(&out[SAMPLES * 50..]) > 1e-4, "non si sente");
    }

    #[test]
    fn nel_silenzio_non_parte_nulla() {
        let mut mouth = Mouth::new().unwrap();
        let mut rng = 1u32;
        let mut sent = 0;
        for n in 0..500 {
            let ten: Vec<f32> = (0..TEN_MS)
                .map(|_| {
                    rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                    (rng >> 16) as f32 / 65536.0 * 0.002 - 0.001
                })
                .collect();
            let p = mouth.say(&ten).len();
            sent += if n > 100 { p } else { 0 };
        }
        assert_eq!(sent, 0);
    }

    #[test]
    fn toglie_l_eco() {
        let mut mouth = Mouth::new().unwrap();
        let (mut echo, mut left) = (Vec::new(), 0);
        let delay = 30 * RATE as usize / 1000;
        for n in 0..1500 {
            let far: Vec<f32> = (0..TEN_MS).map(|i| talk(n * TEN_MS + i)).collect();
            mouth.heard(&far);
            let near: Vec<f32> =
                (0..TEN_MS).map(|i| (n * TEN_MS + i).checked_sub(delay).map_or(0.0, talk) * 0.5).collect();
            let sent = mouth.say(&near).len();
            // Il filtro ha bisogno di qualche secondo per imparare la stanza.
            if n > 900 {
                echo.extend(near);
                left += sent;
            }
        }
        assert!(power(&echo) > 1e-4);
        assert!(left < 30, "su 300 pacchetti di sola eco ne partono {left}");
    }

    #[test]
    fn pacchetti_persi_doppi_e_in_ritardo() {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut mixer = Mixer::default();
        let mut heard = 0;
        for n in 0..200usize {
            let f: Vec<f32> = (0..SAMPLES).map(|i| talk(n * SAMPLES + i)).collect();
            let p = enc.encode_vec_float(&f, MAX_VOICE).unwrap();
            // Attraversa il giro del contatore.
            let seq = (65500 + n) as u16;
            if n % 10 != 3 {
                mixer.push(1, 1, seq, &p);
            }
            if n % 7 == 0 {
                mixer.push(1, 1, seq, &p);
            }
            heard += mixer.pull().is_some() as u32;
        }
        assert!(heard > 190, "{heard}");
        // Finita la voce, si torna al silenzio.
        (0..20).for_each(|_| drop(mixer.pull()));
        assert!(mixer.pull().is_none());
        // Dati a caso non fanno danni.
        mixer.push(1, 2, 0, &[255; 40]);
        mixer.push(1, 2, 1, &[0; 3]);
        (0..10).for_each(|_| drop(mixer.pull()));
    }

    #[test]
    fn una_raffica_non_lascia_ritardo() {
        let mut enc = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip).unwrap();
        let mut mixer = Mixer::default();
        for n in 0..50u16 {
            mixer.push(1, 1, n, &enc.encode_vec_float(&[0.1; SAMPLES], MAX_VOICE).unwrap());
        }
        let mut n = 0;
        while mixer.pull().is_some() {
            n += 1;
        }
        assert!(n <= TOO_MANY + 4, "{n}");
    }

    #[test]
    fn cambio_di_frequenza() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000), (48_000, 48_000)] {
            let mut r = Resampler::new(from, to);
            let input: Vec<f32> =
                (0..from).map(|i| (i as f32 / from as f32 * 440.0 * std::f32::consts::TAU).sin()).collect();
            let mut out = Vec::new();
            input.chunks(441).for_each(|c| r.run(c, &mut out));
            assert!((out.len() as i64 - to as i64).abs() <= 2, "{}", out.len());
            assert!((power(&out) - 0.5).abs() < 0.02);
        }
    }
}
