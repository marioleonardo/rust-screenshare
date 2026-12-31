//! Registra quello che si vede e si sente in una chiamata, e se si vuole lo trascrive.
//! Le voci arrivano separate: la trascrizione sa sempre chi ha parlato.

use crate::audio::Resampler;
use crate::mp4::Mp4;
use crate::speech::{Line, Scribe};
use crate::{sound, Notify};
use std::collections::{HashMap, VecDeque};
use std::fs::{create_dir_all, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use video::proto::MAX_SOUND;
use video::team::{RATE, SAMPLES};
use video::{encoder, Codec, Encoder, Frame, Params};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Me,
    Person(u32),
    /// L'audio condiviso da chi trasmette.
    Computer,
}

/// 20 ms di Opus, come viaggiano in rete.
pub struct Packet {
    pub from: Source,
    pub seq: u32,
    pub opus: Vec<u8>,
    /// Quando è arrivato: chi registra può essere in ritardo.
    pub at: Instant,
}

/// Dove chi ha dei suoni li consegna, finché qualcuno registra.
#[derive(Clone, Default)]
pub struct Tap(Arc<Mutex<Listener>>);

/// Trasmissione che interessa, e a chi darne i suoni.
type Listener = Option<(u32, Sender<Packet>)>;

impl Tap {
    /// `share`: conta solo questa trasmissione. La registrazione finisce quando tutti hanno lasciato `to`.
    pub fn open(&self, share: u32, to: Sender<Packet>) {
        *self.0.lock().unwrap() = Some((share, to));
    }

    pub fn close(&self, share: u32) {
        let mut t = self.0.lock().unwrap();
        *t = t.take().filter(|t| t.0 != share);
    }

    pub fn push(&self, share: u32, from: Source, seq: u32, opus: &[u8]) {
        let mut t = self.0.lock().unwrap();
        let Some((_, to)) = t.as_ref().filter(|t| t.0 == share) else { return };
        if to.send(Packet { from, seq, opus: opus.to_vec(), at: Instant::now() }).is_err() {
            *t = None;
        }
    }
}

/// Ultima immagine e il suo numero; None quando non c'è più. Vuota vuol dire nero.
pub type Screen = Box<dyn Fn() -> Option<(Arc<Frame>, u64)> + Send>;
pub type Names = Box<dyn Fn(u32) -> String + Send>;

pub struct Plan {
    pub video: bool,
    pub audio: bool,
    /// Modello da usare e lingua ("" = la riconosce da solo).
    pub text: Option<(PathBuf, String)>,
    /// None = la cartella dei video.
    pub dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub seconds: u64,
    /// Finita la registrazione; può mancare ancora un po' di trascrizione.
    pub stopped: bool,
    pub done: bool,
    pub files: Vec<PathBuf>,
    pub lines: Vec<Line>,
    pub error: Option<String>,
}

pub struct Recording {
    status: Arc<Mutex<Status>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Dove finiscono registrazioni e lavagne.
pub fn folder() -> std::result::Result<PathBuf, String> {
    let test = std::env::var_os("PROJ_HOME").map(|h| PathBuf::from(h).join("video"));
    let dir = test.or_else(dirs::video_dir).or_else(dirs::home_dir).ok_or("nessuna cartella dove salvare")?;
    create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

impl Recording {
    pub fn start(plan: Plan, screen: Screen, names: Names, notify: Notify) -> Result<(Recording, Sender<Packet>)> {
        let dir = match &plan.dir {
            Some(d) => d.clone(),
            None => folder()?,
        };
        create_dir_all(&dir).map_err(|e| e.to_string())?;
        let now = jiff::ZonedDateTime::now().strftime("%Y-%m-%d-%H%M%S").to_string();
        let base = dir.join(format!("chiamata-{now}"));
        let (tx, rx) = channel();
        let (status, stop) = (Arc::new(Mutex::new(Status::default())), Arc::new(AtomicBool::new(false)));
        let (s, q) = (status.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            if let Err(e) = run(&plan, &base, &screen, &names, &rx, &s, &q, &notify) {
                s.lock().unwrap().error = Some(e);
            }
            let mut s = s.lock().unwrap();
            (s.stopped, s.done) = (true, true);
            drop(s);
            notify();
        });
        Ok((Recording { status, stop, thread: Some(thread) }, tx))
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

/// I sottotitoli mentre si parla: niente file, solo le frasi appena dette.
pub struct Live {
    error: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
}

impl Live {
    /// `say` riceve ogni frase, con chi l'ha detta.
    pub fn start(
        model: PathBuf,
        language: String,
        say: impl Fn(Source, String) + Send + 'static,
        notify: Notify,
    ) -> (Live, Sender<Packet>) {
        let (tx, rx) = channel();
        let live = Live { error: Arc::default(), stop: Arc::default() };
        let (error, stop) = (live.error.clone(), live.stop.clone());
        std::thread::spawn(move || {
            if let Err(e) = live_loop(&rx, Scribe::start(model, language), &say, &stop) {
                *error.lock().unwrap() = Some(e);
                notify();
            }
        });
        (live, tx)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().unwrap().clone()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn live_loop(rx: &Receiver<Packet>, mut scribe: Scribe, say: &dyn Fn(Source, String), stop: &AtomicBool) -> Result<()> {
    let start = Instant::now();
    let mut ears: HashMap<Source, Ear> = HashMap::new();
    // Chi ha detto ogni frase mandata a trascrivere, per numero.
    let mut said: Vec<Source> = Vec::new();
    while !stop.load(Relaxed) {
        // Se nessuno parla non c'è fretta.
        let calm = !scribe.busy() && ears.values().all(|e| e.sentence.is_empty());
        let mut next = rx.recv_timeout(Duration::from_millis(if calm { 1000 } else { 50 }));
        loop {
            match next {
                Ok(p) => {
                    let now = samples_at(start, p.at);
                    let ear = match ears.entry(p.from) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => e.insert(Ear::new(p.from)?),
                    };
                    ear.hear(&p, now, None);
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(_) => break,
            }
            next = rx.recv_timeout(Duration::ZERO);
        }
        for (from, ear) in &mut ears {
            let Some((at, pcm)) = ear.sentence(samples(start), false, LIVE) else { continue };
            // Un computer lento salta qualche frase, invece di restare indietro.
            if scribe.behind() < 4 {
                scribe.write(said.len().to_string(), at, pcm);
                said.push(*from);
            }
        }
        let (mut lines, mut error) = (Vec::new(), None);
        scribe.collect(&mut lines, &mut error);
        if let Some(e) = error {
            return Err(e);
        }
        for l in lines {
            if let Some(who) = l.who.parse().ok().and_then(|n: usize| said.get(n)) {
                say(*who, l.text);
            }
        }
    }
    Ok(())
}

impl Drop for Recording {
    /// Aspetta che i file siano completi, trascrizione compresa.
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const PEEK: Duration = Duration::from_millis(40);
/// Quanto si aspetta un pacchetto in ritardo prima di scrivere il suono.
const SLACK: u64 = RATE as u64 / 2;

#[allow(clippy::too_many_arguments)]
fn run(
    plan: &Plan,
    base: &Path,
    screen: &Screen,
    names: &Names,
    rx: &Receiver<Packet>,
    status: &Arc<Mutex<Status>>,
    stop: &AtomicBool,
    notify: &Notify,
) -> Result<()> {
    let start = Instant::now();
    let mut scribe = plan.text.as_ref().map(|(m, l)| Scribe::start(m.clone(), l.clone()));
    let mut film: Option<Film> = None;
    let mut enc = sound::encoder(sound::BITRATE).map_err(|e| e.to_string())?;
    let mut tape = Tape::default();
    let mut ears: HashMap<Source, Ear> = HashMap::new();
    if plan.audio && !plan.video {
        film = Some(Film::create(&base.with_extension("m4a"), None, true)?);
    }
    let (mut peeked, mut seconds) = (start - PEEK, u64::MAX);
    loop {
        // Il suono si scrive fino a qui: quello che è arrivato prima si legge tutto adesso, anche allo stop.
        let mut end = stop.load(Relaxed);
        let mut next = rx.recv_timeout(Duration::from_millis(if end { 0 } else { 20 }));
        let heard = samples(start);
        loop {
            match next {
                Ok(p) => {
                    let now = samples_at(start, p.at);
                    let ear = match ears.entry(p.from) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => e.insert(Ear::new(p.from)?),
                    };
                    ear.hear(&p, now, Some(&mut tape));
                }
                Err(e) => {
                    end |= e == RecvTimeoutError::Disconnected;
                    break;
                }
            }
            next = rx.recv_timeout(Duration::ZERO);
        }
        if plan.video && (peeked.elapsed() >= PEEK || end) {
            peeked = Instant::now();
            if let Some((f, n)) = screen() {
                if film.is_none() && !f.rgba.is_empty() {
                    let size = (f.width.max(160) & !1, f.height.max(120) & !1);
                    film = Some(Film::create(&base.with_extension("mp4"), Some(size), plan.audio)?);
                }
                if let Some(film) = &mut film {
                    film.show(&f, n, start.elapsed().as_millis() as u64)?;
                }
            }
        }
        let ready = if end { heard } else { heard.saturating_sub(SLACK) };
        while let Some(pcm) = tape.pull(ready) {
            let Some(film) = film.as_mut().filter(|_| plan.audio) else { continue };
            let opus = enc.encode_vec_float(&pcm, MAX_SOUND).map_err(|e| e.to_string())?;
            film.mp4.add_sound(opus).map_err(|e| e.to_string())?;
        }
        if let Some(s) = &mut scribe {
            for (from, ear) in &mut ears {
                let Some((at, pcm)) = ear.sentence(heard, end, LONGEST) else { continue };
                let who = match from {
                    Source::Me => "Io".into(),
                    Source::Person(p) => names(*p),
                    Source::Computer => "Audio condiviso".into(),
                };
                s.write(who, at, pcm);
            }
        }
        let now = start.elapsed().as_secs();
        let mut new = std::mem::replace(&mut seconds, now) != now;
        {
            let st = &mut *status.lock().unwrap();
            st.seconds = now;
            st.files = film.iter().map(|f| f.path.clone()).collect();
            if let Some(s) = &mut scribe {
                new |= s.collect(&mut st.lines, &mut st.error);
            }
        }
        if new {
            notify();
        }
        if end {
            break;
        }
    }
    let mut empty = plan.video;
    if let Some(f) = film {
        f.mp4.finish(start.elapsed().as_millis() as u64).map_err(|e| e.to_string())?;
        empty = false;
    }
    status.lock().unwrap().stopped = true;
    notify();
    if let Some(mut s) = scribe {
        while s.busy() {
            std::thread::sleep(Duration::from_millis(50));
            let new = {
                let st = &mut *status.lock().unwrap();
                s.collect(&mut st.lines, &mut st.error)
            };
            if new {
                notify();
            }
        }
        let mut st = status.lock().unwrap();
        if !st.lines.is_empty() {
            let (srt, txt) = (base.with_extension("srt"), base.with_extension("txt"));
            std::fs::write(&srt, crate::speech::srt(&st.lines)).map_err(|e| e.to_string())?;
            std::fs::write(&txt, crate::speech::txt(&st.lines)).map_err(|e| e.to_string())?;
            st.files.extend([srt, txt]);
        }
    }
    if empty {
        return Err("nessuna immagine ricevuta".into());
    }
    Ok(())
}

fn samples(start: Instant) -> u64 {
    samples_at(start, Instant::now())
}

fn samples_at(start: Instant, at: Instant) -> u64 {
    (at.saturating_duration_since(start).as_micros() as u64 * RATE as u64) / 1_000_000
}

struct Film {
    path: PathBuf,
    size: (u32, u32),
    enc: Option<Box<dyn Encoder>>,
    mp4: Mp4<BufWriter<File>>,
    seen: Option<u64>,
    last: u64,
}

impl Film {
    fn create(path: &Path, size: Option<(u32, u32)>, sound: bool) -> Result<Film> {
        let file = File::create_new(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let p = Params { codec: Codec::H264, bitrate_kbps: 8000, keyframe_secs: 2, max_height: 0, ..Params::default() };
        Ok(Film {
            path: path.into(),
            size: size.unwrap_or_default(),
            enc: size.map(|_| encoder(&p)).transpose()?,
            mp4: Mp4::new(BufWriter::new(file), size, sound),
            seen: None,
            last: 0,
        })
    }

    fn show(&mut self, f: &Frame, n: u64, at: u64) -> Result<()> {
        // A schermo fermo ne basta una al secondo, che comprime a quasi nulla.
        let Some(enc) = self.enc.as_mut().filter(|_| self.seen != Some(n) || at >= self.last + 1000) else {
            return Ok(());
        };
        (self.seen, self.last) = (Some(n), at);
        let f = place(f, self.size);
        for e in enc.encode(&f, false)? {
            self.mp4.add(&e.data, e.key, at).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// Se lo schermo cambia misura il file resta uno: l'immagine si adatta, col nero intorno.
fn place(f: &Frame, (w, h): (u32, u32)) -> std::borrow::Cow<'_, Frame> {
    if (f.width, f.height) == (w, h) {
        return std::borrow::Cow::Borrowed(f);
    }
    let mut out = Frame::new(w, h);
    if f.rgba.is_empty() {
        return std::borrow::Cow::Owned(out);
    }
    let scale = (w as f64 / f.width as f64).min(h as f64 / f.height as f64);
    let (fw, fh) = (((f.width as f64 * scale) as u32).clamp(1, w), ((f.height as f64 * scale) as u32).clamp(1, h));
    let (dx, dy) = ((w - fw) / 2, (h - fh) / 2);
    let from = f.rgba.as_chunks::<4>().0;
    let to = out.rgba.as_chunks_mut::<4>().0;
    for y in 0..fh {
        let row = (y as u64 * f.height as u64 / fh as u64) as usize * f.width as usize;
        for x in 0..fw {
            let at = row + (x as u64 * f.width as u64 / fw as u64) as usize;
            to[((y + dy) * w + x + dx) as usize] = from[at];
        }
    }
    std::borrow::Cow::Owned(out)
}

/// Il nastro: ogni voce si somma al suo posto, e si scrive quando non può arrivare altro.
#[derive(Default)]
struct Tape {
    mix: VecDeque<f32>,
    at: u64,
}

impl Tape {
    fn add(&mut self, at: u64, pcm: &[f32], channels: usize) {
        let from = (at.saturating_sub(self.at) as usize) * 2;
        let need = from + pcm.len() / channels * 2;
        if self.mix.len() < need {
            self.mix.resize(need, 0.0);
        }
        for (i, f) in pcm.chunks(channels).enumerate() {
            self.mix[from + i * 2] += f[0];
            self.mix[from + i * 2 + 1] += f[channels - 1];
        }
    }

    /// I prossimi 20 ms, se finiscono prima di `until`.
    fn pull(&mut self, until: u64) -> Option<Vec<f32>> {
        if self.at + SAMPLES as u64 > until {
            return None;
        }
        self.at += SAMPLES as u64;
        let n = self.mix.len().min(SAMPLES * 2);
        let mut v: Vec<f32> = self.mix.drain(..n).map(|v| v.clamp(-1.0, 1.0)).collect();
        v.resize(SAMPLES * 2, 0.0);
        Some(v)
    }
}

/// Una frase finisce dopo questa pausa, o quando è troppo lunga.
const PAUSE: u64 = RATE as u64 * 7 / 10;
const LONGEST: usize = crate::speech::RATE as usize * 25;
/// Dal vivo non si può aspettare tanto.
const LIVE: usize = crate::speech::RATE as usize * 6;

/// Una voce: la decodifica, sa a che punto è, e la divide in frasi.
struct Ear {
    dec: opus::Decoder,
    channels: usize,
    next: Option<u32>,
    at: u64,
    down: Resampler,
    sentence: Vec<f32>,
    began: u64,
}

impl Ear {
    fn new(from: Source) -> Result<Ear> {
        let (channels, c) =
            if from == Source::Computer { (2, opus::Channels::Stereo) } else { (1, opus::Channels::Mono) };
        Ok(Ear {
            dec: opus::Decoder::new(RATE, c).map_err(|e| e.to_string())?,
            channels,
            next: None,
            at: 0,
            down: Resampler::new(RATE, crate::speech::RATE, 1),
            sentence: Vec::new(),
            began: 0,
        })
    }

    fn hear(&mut self, p: &Packet, now: u64, mut tape: Option<&mut Tape>) {
        // Le voci contano fino a 65535, l'audio condiviso molto di più.
        let mask = if self.channels == 1 { 0xffff } else { u32::MAX };
        let gap = self.next.map_or(0, |n| p.seq.wrapping_sub(n) & mask);
        if gap > mask / 2 {
            return;
        }
        self.next = Some(p.seq.wrapping_add(1) & mask);
        // Dopo una pausa si riparte dal presente, non da dove si era rimasti.
        if now > self.at + RATE as u64 / 5 || self.at > now + RATE as u64 {
            self.at = now;
        } else {
            for _ in 0..gap.min(3) {
                self.packet(&[], tape.as_deref_mut());
            }
        }
        self.packet(&p.opus, tape);
    }

    fn packet(&mut self, opus: &[u8], tape: Option<&mut Tape>) {
        let mut pcm = vec![0.0; SAMPLES * self.channels];
        if self.dec.decode_float(opus, &mut pcm, false).is_err() {
            return;
        }
        if let Some(t) = tape {
            t.add(self.at, &pcm, self.channels);
        }
        if self.sentence.is_empty() {
            self.began = self.at;
        }
        // Media di tre campioni: toglie gli acuti che a 16 kHz diventerebbero disturbi.
        let mono: Vec<f32> = pcm.chunks(self.channels).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
        let soft: Vec<f32> = (0..mono.len())
            .map(|i| (mono[i.saturating_sub(1)] + mono[i] + mono[(i + 1).min(mono.len() - 1)]) / 3.0)
            .collect();
        self.down.run(&soft, &mut self.sentence);
        self.at += SAMPLES as u64;
    }

    /// La frase appena finita, con il momento in cui è iniziata.
    fn sentence(&mut self, now: u64, end: bool, longest: usize) -> Option<(Duration, Vec<f32>)> {
        let over = end || now > self.at + PAUSE || self.sentence.len() > longest;
        if self.sentence.is_empty() || !over {
            return None;
        }
        let at = Duration::from_micros(self.began * 1_000_000 / RATE as u64);
        Some((at, std::mem::take(&mut self.sentence)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_voci_si_sommano_al_loro_posto() {
        let mut t = Tape::default();
        t.add(0, &[0.25; SAMPLES], 1);
        t.add(480, &[0.5, -0.5].repeat(SAMPLES), 2);
        assert!(t.pull(100).is_none());
        let v = t.pull(SAMPLES as u64).unwrap();
        assert_eq!((v[0], v[1], v[960], v[961]), (0.25, 0.25, 0.75, -0.25));
        let v = t.pull(SAMPLES as u64 * 2).unwrap();
        assert_eq!((v[0], v[959], v[960]), (0.5, -0.5, 0.0));
    }

    #[test]
    fn uno_schermo_che_cambia_misura_resta_intero() {
        let mut f = Frame::new(400, 100);
        f.rgba.fill(200);
        let p = place(&f, (200, 200));
        assert_eq!((p.width, p.height), (200, 200));
        let at = |x: usize, y: usize| p.rgba[(y * 200 + x) * 4];
        assert_eq!((at(100, 100), at(0, 80), at(100, 10), at(199, 190)), (200, 200, 0, 0));
    }
}
