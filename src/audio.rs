//! Altoparlanti, microfono e quello che il computer sta suonando.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use video::team::RATE;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Audio condiviso che sta uscendo dagli altoparlanti: il microfono lo deve togliere come eco.
/// C'è solo mentre il microfono è aperto.
pub static HEARD: Mutex<Option<VecDeque<f32>>> = Mutex::new(None);
static VOICE: AtomicU64 = AtomicU64::new(0);

pub fn heard(mono: impl Iterator<Item = f32>) {
    if let Some(h) = HEARD.lock().unwrap().as_mut() {
        h.extend(mono);
        let extra = h.len().saturating_sub(RATE as usize / 2);
        h.drain(..extra);
    }
}

/// Qualcuno sta parlando dai nostri altoparlanti.
pub fn talking() {
    VOICE.store(crate::now_ms(), Relaxed);
}

pub fn anyone_talking() -> bool {
    crate::now_ms().saturating_sub(VOICE.load(Relaxed)) < 250
}

/// Cambio di frequenza con una curva per quattro punti.
pub struct Resampler {
    step: f64,
    at: f64,
    past: Vec<[f32; 3]>,
}

impl Resampler {
    pub fn new(from: u32, to: u32, channels: usize) -> Self {
        Self { step: from as f64 / to as f64, at: 0.0, past: vec![[0.0; 3]; channels] }
    }

    /// Campioni dei canali alternati.
    pub fn run(&mut self, input: &[f32], out: &mut impl Extend<f32>) {
        if self.step == 1.0 {
            return out.extend(input.iter().copied());
        }
        let ch = self.past.len();
        let n = input.len() / ch;
        while (self.at as usize) < n {
            let (i, t) = (self.at as usize, self.at.fract() as f32);
            for (c, past) in self.past.iter().enumerate() {
                let v = |k: usize| if k < 3 { past[k] } else { input[(k - 3) * ch + c] };
                let (a, b, d, e) = (v(i), v(i + 1), v(i + 2), v(i + 3));
                let (p, q, r) = ((d - a) * 0.5, a - 2.5 * b + 2.0 * d - 0.5 * e, 0.5 * (e - a) + 1.5 * (b - d));
                out.extend([((r * t + q) * t + p) * t + b]);
            }
            self.at += self.step;
        }
        self.at -= n as f64;
        for (c, past) in self.past.iter_mut().enumerate() {
            let old = *past;
            let v = |k: usize| if k < 3 { old[k] } else { input[(k - 3) * ch + c] };
            *past = [v(n), v(n + 1), v(n + 2)];
        }
    }
}

type Ring = Arc<Mutex<VecDeque<f32>>>;

pub struct Device {
    /// Lasciarlo andare spegne il dispositivo.
    _stream: Box<dyn std::any::Any>,
    pub ring: Ring,
    pub rate: u32,
    pub resampler: Resampler,
    pub broken: Arc<AtomicBool>,
    /// L'uscita del computer è cambiata: da chiedere ogni tanto.
    pub moved: Box<dyn Fn() -> bool>,
}

/// 48 kHz se il dispositivo li sa fare, altrimenti la sua frequenza.
fn pick(all: impl Iterator<Item = cpal::SupportedStreamConfigRange>) -> Option<cpal::SupportedStreamConfig> {
    use SampleFormat::*;
    let mut best: Vec<_> = all.filter(|c| matches!(c.sample_format(), F32 | I16 | I32 | U16)).collect();
    best.sort_by_key(|c| {
        let has = c.min_sample_rate() <= RATE && RATE <= c.max_sample_rate();
        (!has, c.channels() < 2, c.sample_format() != F32, c.sample_format() != I16, c.channels())
    });
    let c = best.into_iter().next()?;
    let rate = RATE.clamp(c.min_sample_rate(), c.max_sample_rate());
    Some(c.with_sample_rate(rate))
}

/// Un dispositivo: come ritrovarlo e come si chiama.
pub type Named = (String, String);

/// Microfoni e altoparlanti.
pub fn devices() -> (Vec<Named>, Vec<Named>) {
    #[cfg(target_os = "linux")]
    if let Ok(d) = pulse::Server::find().and_then(|s| s.devices()) {
        return d;
    }
    let h = cpal::default_host();
    let name = |d: cpal::Device| Some((d.id().ok()?.to_string(), d.description().ok()?.name().to_string()));
    let mics = h.input_devices().map(|d| d.filter_map(name).collect()).unwrap_or_default();
    let out = h.output_devices().map(|d| d.filter_map(name).collect()).unwrap_or_default();
    (mics, out)
}

/// Quello scelto; se non c'è più, quello del sistema.
fn chosen(id: Option<&str>, input: bool) -> Option<cpal::Device> {
    let h = cpal::default_host();
    let found = id.and_then(|i| h.device_by_id(&i.parse().ok()?));
    found.or_else(|| if input { h.default_input_device() } else { h.default_output_device() })
}

/// Suona quello che trova in `ring`, a `channels` canali alternati.
pub fn speakers(channels: usize, id: Option<&str>) -> Result<Device, Error> {
    #[cfg(target_os = "linux")]
    if let Ok(d) = pulse::Server::find().and_then(|s| s.speak(channels, id)) {
        return Ok(d);
    }
    let d = chosen(id, false).ok_or("nessun altoparlante")?;
    let c = pick(d.supported_output_configs()?).ok_or("altoparlante non utilizzabile")?;
    fn build<T: SizedSample + FromSample<f32>>(
        d: &cpal::Device,
        c: cpal::StreamConfig,
        channels: usize,
        ring: Ring,
        broken: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, Error> {
        let n = c.channels as usize;
        let mut now = vec![0.0; channels];
        let play = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            let mut r = ring.lock().unwrap();
            for f in out.chunks_mut(n) {
                now.iter_mut().for_each(|v| *v = r.pop_front().unwrap_or(0.0));
                if n < channels {
                    f.fill(T::from_sample(now.iter().sum::<f32>() / channels as f32));
                } else {
                    f.iter_mut().enumerate().for_each(|(i, v)| *v = T::from_sample(now[i % channels]));
                }
            }
        };
        Ok(d.build_output_stream(c, play, move |_| broken.store(true, Relaxed), None)?)
    }
    let (ring, broken) = (Ring::default(), Arc::default());
    let (r, b, f, rate) = (Arc::clone(&ring), Arc::clone(&broken), c.sample_format(), c.sample_rate());
    let c = c.config();
    let stream = match f {
        SampleFormat::F32 => build::<f32>(&d, c, channels, r, b),
        SampleFormat::I16 => build::<i16>(&d, c, channels, r, b),
        SampleFormat::I32 => build::<i32>(&d, c, channels, r, b),
        _ => build::<u16>(&d, c, channels, r, b),
    }?;
    stream.play()?;
    let resampler = Resampler::new(RATE, rate, channels);
    Ok(Device { _stream: Box::new(stream), ring, rate, resampler, broken, moved: Box::new(|| false) })
}

pub fn microphone(id: Option<&str>) -> Result<Device, Error> {
    #[cfg(target_os = "linux")]
    if let Ok(d) = pulse::Server::find().and_then(|s| s.listen(false, 1, id)) {
        return Ok(d);
    }
    let d = chosen(id, true).ok_or("nessun microfono")?;
    let c = pick(d.supported_input_configs()?).ok_or("microfono non utilizzabile")?;
    listen(&d, c, 1)
}

/// Tutto quello che esce dagli altoparlanti, in stereo.
#[cfg(not(target_os = "linux"))]
pub fn computer() -> Result<Device, Error> {
    // Su Windows e macOS (dalla 14.6) si ascolta direttamente l'uscita.
    let d = cpal::default_host().default_output_device().ok_or("nessun altoparlante")?;
    let c = d.default_output_config()?;
    let id = d.id().ok();
    let mut dev = listen(&d, c, 2)?;
    dev.moved = Box::new(move || cpal::default_host().default_output_device().and_then(|d| d.id().ok()) != id);
    Ok(dev)
}

#[cfg(target_os = "linux")]
pub fn computer() -> Result<Device, Error> {
    pulse::Server::find()?.listen(true, 2, None)
}

/// Su Linux si parla direttamente con PipeWire o PulseAudio: cpal ci arriva con blocchi di due
/// secondi oppure, volendo, con un solo pacchetto di scorta, e ne perde. ALSA resta di riserva.
#[cfg(target_os = "linux")]
mod pulse {
    use super::*;
    use pulseaudio::protocol::stream::{BufferAttr, StreamFlags};
    use pulseaudio::protocol::{self, ChannelMap, SampleFormat, SampleSpec};
    use pulseaudio::{AsPlaybackSource, Client};
    use std::time::Duration;

    pub struct Server {
        client: Client,
        rt: tokio::runtime::Runtime,
    }

    fn spec(channels: usize) -> (SampleSpec, ChannelMap, u32) {
        let map = if channels == 1 { ChannelMap::mono() } else { ChannelMap::stereo() };
        let spec = SampleSpec { format: SampleFormat::Float32Le, channels: channels as u8, sample_rate: RATE };
        (spec, map, RATE * channels as u32 * 4)
    }

    /// Come `Client::from_env`, che però non guarda in `XDG_CONFIG_HOME` e lì resta senza permesso.
    fn connect() -> Option<Client> {
        let socket = std::os::unix::net::UnixStream::connect(pulseaudio::socket_path_from_env()?).ok()?;
        let own = std::env::var_os("PULSE_COOKIE").map(std::path::PathBuf::from);
        let config = dirs::config_dir().map(|d| d.join("pulse/cookie"));
        let cookie = own.into_iter().chain(config).find_map(|p| std::fs::read(p).ok());
        let cookie = cookie.or_else(|| std::fs::read(pulseaudio::cookie_path_from_env()?).ok());
        Client::new_unix(c"proj", socket, cookie).ok()
    }

    impl Server {
        pub fn find() -> Result<Server, Error> {
            // Un server bloccato non deve bloccare noi.
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || tx.send(connect()));
            let client = rx.recv_timeout(Duration::from_secs(3)).ok().flatten();
            let rt = tokio::runtime::Builder::new_current_thread().enable_time().build()?;
            Ok(Server { client: client.ok_or("serve PipeWire o PulseAudio")?, rt })
        }

        fn sink(&self) -> Result<protocol::SinkInfo, Error> {
            let ask = self.client.sink_info_by_name(protocol::DEFAULT_SINK.to_owned());
            Ok(self.rt.block_on(async { tokio::time::timeout(Duration::from_secs(3), ask).await })??)
        }

        pub fn devices(&self) -> Result<(Vec<Named>, Vec<Named>), Error> {
            let all = async {
                let get = async {
                    Ok::<_, pulseaudio::ClientError>((
                        self.client.list_sources().await?,
                        self.client.list_sinks().await?,
                    ))
                };
                tokio::time::timeout(Duration::from_secs(3), get).await
            };
            let (sources, sinks) = self.rt.block_on(all)??;
            let name = |n: &std::ffi::CString, d: &Option<std::ffi::CString>| {
                let n = n.to_string_lossy().into_owned();
                (n.clone(), d.as_ref().map_or(n, |d| d.to_string_lossy().into_owned()))
            };
            // I "monitor" riprendono gli altoparlanti: non sono microfoni.
            let mics = sources.iter().filter(|s| s.monitor_of_sink_index.is_none());
            Ok((
                mics.map(|s| name(&s.name, &s.description)).collect(),
                sinks.iter().map(|s| name(&s.name, &s.description)).collect(),
            ))
        }

        /// Il nome scelto, se il dispositivo c'è ancora.
        fn named(&self, id: Option<&str>, input: bool) -> Option<std::ffi::CString> {
            let (mics, out) = self.devices().ok()?;
            let all = if input { mics } else { out };
            all.iter().find(|d| Some(d.0.as_str()) == id).and_then(|d| std::ffi::CString::new(d.0.as_str()).ok())
        }

        /// Il microfono, o con `computer` quello che esce dagli altoparlanti.
        pub fn listen(self, computer: bool, channels: usize, id: Option<&str>) -> Result<Device, Error> {
            let sink = if computer { Some(self.sink()?) } else { None };
            let (sample_spec, channel_map, second) = spec(channels);
            let mut params = protocol::RecordStreamParams {
                sample_spec,
                channel_map,
                buffer_attr: BufferAttr { max_length: second, fragment_size: second / 50, ..Default::default() },
                flags: StreamFlags { adjust_latency: true, ..Default::default() },
                ..Default::default()
            };
            match &sink {
                Some(s) => {
                    let monitor = s.monitor_source_index.ok_or("questa uscita non si può ascoltare")?;
                    params.source_index = Some(monitor);
                }
                None => {
                    let own = id.and_then(|_| self.named(id, true));
                    params.source_name = Some(own.unwrap_or_else(|| protocol::DEFAULT_SOURCE.to_owned()));
                }
            }
            let ring = Ring::default();
            let r = ring.clone();
            let take = move |b: &[u8]| {
                let mut r = r.lock().unwrap();
                r.extend(b.as_chunks().0.iter().map(|v| f32::from_le_bytes(*v)));
                let extra = r.len().saturating_sub(second as usize / 4);
                r.drain(..extra);
            };
            let stream = self.rt.block_on(self.client.create_record_stream(params, take))?;
            let index = sink.map(|s| s.index);
            let moved = move || index.is_some() && self.sink().map_or(true, |s| Some(s.index) != index);
            Ok(device(stream, ring, channels, moved))
        }

        pub fn speak(self, channels: usize, id: Option<&str>) -> Result<Device, Error> {
            let own = id.and_then(|_| self.named(id, false));
            let (sample_spec, channel_map, second) = spec(channels);
            let params = protocol::PlaybackStreamParams {
                sample_spec,
                channel_map,
                sink_name: Some(own.unwrap_or_else(|| protocol::DEFAULT_SINK.to_owned())),
                buffer_attr: BufferAttr {
                    max_length: second,
                    target_length: second / 25,
                    pre_buffering: 0,
                    minimum_request_length: second / 100,
                    ..Default::default()
                },
                flags: StreamFlags { adjust_latency: true, ..Default::default() },
                ..Default::default()
            };
            let ring = Ring::default();
            let r = ring.clone();
            let play = move |b: &mut [u8]| {
                let mut r = r.lock().unwrap();
                b.as_chunks_mut().0.iter_mut().for_each(|v| *v = r.pop_front().unwrap_or(0.0).to_le_bytes());
                b.len()
            };
            let stream = self.client.create_playback_stream(params, play.as_playback_source());
            let stream = self.rt.block_on(stream)?;
            // Se il server se ne va, ci si accorge da qui.
            Ok(device(stream, ring, channels, move || self.sink().is_err()))
        }
    }

    fn device(stream: impl std::any::Any, ring: Ring, channels: usize, moved: impl Fn() -> bool + 'static) -> Device {
        Device {
            _stream: Box::new(stream),
            ring,
            rate: RATE,
            resampler: Resampler::new(RATE, RATE, channels),
            broken: Arc::default(),
            moved: Box::new(moved),
        }
    }
}

fn listen(d: &cpal::Device, c: cpal::SupportedStreamConfig, channels: usize) -> Result<Device, Error> {
    fn build<T: SizedSample>(
        d: &cpal::Device,
        c: cpal::StreamConfig,
        channels: usize,
        ring: Ring,
        broken: Arc<AtomicBool>,
    ) -> Result<cpal::Stream, Error>
    where
        f32: FromSample<T>,
    {
        let n = c.channels as usize;
        let max = c.sample_rate as usize * channels;
        let take = move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut r = ring.lock().unwrap();
            for f in data.chunks_exact(n) {
                if channels == 1 {
                    r.push_back(f.iter().map(|v| f32::from_sample(*v)).sum::<f32>() / n as f32);
                } else {
                    (0..channels).for_each(|i| r.push_back(f32::from_sample(f[i.min(n - 1)])));
                }
            }
            let extra = r.len().saturating_sub(max);
            r.drain(..extra);
        };
        Ok(d.build_input_stream(c, take, move |_| broken.store(true, Relaxed), None)?)
    }
    let (ring, broken) = (Ring::default(), Arc::default());
    let (r, b, f, rate) = (Arc::clone(&ring), Arc::clone(&broken), c.sample_format(), c.sample_rate());
    let c = c.config();
    let stream = match f {
        SampleFormat::F32 => build::<f32>(d, c, channels, r, b),
        SampleFormat::I16 => build::<i16>(d, c, channels, r, b),
        SampleFormat::I32 => build::<i32>(d, c, channels, r, b),
        _ => build::<u16>(d, c, channels, r, b),
    }?;
    stream.play()?;
    let resampler = Resampler::new(rate, RATE, channels);
    Ok(Device { _stream: Box::new(stream), ring, rate, resampler, broken, moved: Box::new(|| false) })
}

#[test]
fn cambiare_frequenza_non_rovina_il_suono() {
    let tone = |rate: u32, i: usize| (i as f32 * 1000.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5;
    let mut r = Resampler::new(44_100, RATE, 2);
    let input: Vec<f32> = (0..44_100).flat_map(|i| [tone(44_100, i), -tone(44_100, i)]).collect();
    let mut out: Vec<f32> = Vec::new();
    input.chunks(2 * 441).for_each(|c| r.run(c, &mut out));
    assert!((out.len() as i64 / 2 - RATE as i64).abs() < 4);
    // Due campioni di ritardo a 44100: si confronta con il tono spostato.
    let late = 2.0 * RATE as f32 / 44_100.0;
    let want = |i: usize| ((i as f32 - late) * 1000.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5;
    let worst = (100..40_000).map(|i| (out[i * 2] - want(i)).abs().max((out[i * 2 + 1] + want(i)).abs()));
    assert!(worst.fold(0.0, f32::max) < 0.005);
}
