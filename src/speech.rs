//! Dalla voce al testo, sul proprio computer: whisper.cpp con un modello scaricato una volta sola.
//! Nessun audio esce da qui.

use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub const RATE: u32 = 16_000;

pub struct Model {
    pub name: &'static str,
    pub hint: &'static str,
    pub file: &'static str,
    pub megabytes: u32,
    pub sha256: &'static str,
}

pub const MODELS: [Model; 3] = [
    Model {
        name: "Leggero",
        hint: "Per computer lenti, sbaglia di più",
        file: "ggml-base-q5_1.bin",
        megabytes: 60,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    },
    Model {
        name: "Normale",
        hint: "Il miglior compromesso",
        file: "ggml-small-q5_1.bin",
        megabytes: 190,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    },
    Model {
        name: "Preciso",
        hint: "Per computer veloci",
        file: "ggml-large-v3-turbo-q5_0.bin",
        megabytes: 574,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    },
];

/// Codice per il modello e nome da mostrare; il primo lascia decidere a lui.
pub const LANGUAGES: [(&str, &str); 9] = [
    ("", "Riconosci da sola"),
    ("it", "Italiano"),
    ("en", "Inglese"),
    ("fr", "Francese"),
    ("de", "Tedesco"),
    ("es", "Spagnolo"),
    ("pt", "Portoghese"),
    ("zh", "Cinese"),
    ("ar", "Arabo"),
];

impl Model {
    pub fn path(&self) -> PathBuf {
        crate::login::folder().join("modelli").join(self.file)
    }

    pub fn ready(&self) -> bool {
        self.path().is_file()
    }

    /// Lo scarica e lo controlla. `progress` va da 0 a 1, e restituisce falso per smettere.
    pub fn download(&self, progress: impl Fn(f32) -> bool) -> Result<(), String> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        rt.block_on(async {
            let url = format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}", self.file);
            let fail = |e: reqwest::Error| format!("il modello non si scarica: {}", e.without_url());
            relay::client::tls();
            let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).build().map_err(fail)?;
            let mut r = http.get(url).send().await.and_then(|r| r.error_for_status()).map_err(fail)?;
            let total = r.content_length().unwrap_or(self.megabytes as u64 * 1_000_000).max(1);
            let path = self.path();
            let part = path.with_extension("parte");
            let io = |e: std::io::Error| e.to_string();
            std::fs::create_dir_all(path.parent().unwrap()).map_err(io)?;
            let mut f = std::fs::File::create(&part).map_err(io)?;
            let (mut hash, mut got) = (Sha256::new(), 0u64);
            while let Some(b) = r.chunk().await.map_err(fail)? {
                hash.update(&b);
                f.write_all(&b).map_err(io)?;
                got += b.len() as u64;
                if !progress(got as f32 / total as f32) {
                    let _ = std::fs::remove_file(&part);
                    return Err("scaricamento annullato".into());
                }
            }
            f.sync_all().map_err(io)?;
            drop(f);
            let hex: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
            if hex != self.sha256 {
                let _ = std::fs::remove_file(&part);
                return Err("il modello scaricato non è quello giusto".into());
            }
            std::fs::rename(&part, &path).map_err(io)
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub who: String,
    pub from: Duration,
    pub to: Duration,
    pub text: String,
}

type Job = (String, Duration, Vec<f32>);

/// Trascrive una frase alla volta, in un thread suo, senza rallentare la chiamata.
pub struct Scribe {
    jobs: Sender<Job>,
    lines: Receiver<Result<Vec<Line>, String>>,
    waiting: usize,
}

impl Scribe {
    pub fn start(model: PathBuf, language: String) -> Scribe {
        let (jobs, rx) = channel::<Job>();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            let mut engine = None;
            for (who, at, pcm) in rx {
                // Il modello si carica alla prima frase: chi tace non lo paga.
                let e = engine.get_or_insert_with(|| Engine::load(&model, &language));
                let r = e.as_mut().map_err(|e| e.clone()).and_then(|e| e.lines(who, at, pcm));
                if tx.send(r).is_err() {
                    return;
                }
            }
        });
        Scribe { jobs, lines, waiting: 0 }
    }

    pub fn write(&mut self, who: String, at: Duration, pcm: Vec<f32>) {
        // Un colpo di tosse non è una frase.
        if pcm.len() > RATE as usize / 3 && self.jobs.send((who, at, pcm)).is_ok() {
            self.waiting += 1;
        }
    }

    pub fn busy(&self) -> bool {
        self.waiting > 0
    }

    /// Aggiunge le righe pronte, in ordine di tempo. Vero se è cambiato qualcosa.
    pub fn collect(&mut self, all: &mut Vec<Line>, error: &mut Option<String>) -> bool {
        let mut new = false;
        loop {
            match self.lines.try_recv() {
                Ok(Ok(l)) => {
                    all.extend(l);
                    all.sort_by_key(|l| l.from);
                }
                Ok(Err(e)) => *error = Some(e),
                Err(std::sync::mpsc::TryRecvError::Empty) => return new,
                Err(_) => {
                    self.waiting = 0;
                    return new;
                }
            }
            self.waiting = self.waiting.saturating_sub(1);
            new = true;
        }
    }
}

pub struct Engine {
    state: whisper_rs::WhisperState,
    language: String,
    threads: i32,
}

impl Engine {
    pub fn load(model: &std::path::Path, language: &str) -> Result<Engine, String> {
        #[cfg(target_arch = "x86_64")]
        if !(is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")) {
            return Err("questo processore è troppo vecchio per la trascrizione".into());
        }
        whisper_rs::install_logging_hooks();
        let fail = |e: whisper_rs::WhisperError| format!("la trascrizione non parte: {e}");
        let ctx = WhisperContext::new_with_params(model, WhisperContextParameters::default()).map_err(fail)?;
        let state = ctx.create_state().map_err(fail)?;
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let mut e = Engine { state, language: language.into(), threads: (cores * 3 / 4).clamp(1, 6) as i32 };
        if language.is_empty() {
            // La prima volta riconoscere la lingua guarda 30 secondi interi: meglio farlo su un secondo di silenzio.
            e.lines(String::new(), Duration::ZERO, vec![0.0; RATE as usize])?;
        }
        Ok(e)
    }

    pub fn lines(&mut self, who: String, at: Duration, mut pcm: Vec<f32>) -> Result<Vec<Line>, String> {
        let long = pcm.len();
        // Sotto il secondo il modello non risponde.
        pcm.resize(long.max(RATE as usize) + RATE as usize / 5, 0.0);
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_n_threads(self.threads);
        p.set_language(Some(if self.language.is_empty() { "auto" } else { &self.language }));
        p.set_no_context(true);
        p.set_suppress_blank(true);
        p.set_suppress_nst(true);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        // Il modello lavora sempre su 30 secondi: per una frase breve se ne può guardare un pezzo.
        let need = (pcm.len() as f32 / RATE as f32 * 50.0) as i32 + 64;
        p.set_audio_ctx(need.clamp(512, 1500));
        self.state.full(p, &pcm).map_err(|e| format!("trascrizione interrotta: {e}"))?;
        let end = at + Duration::from_secs_f32(long as f32 / RATE as f32);
        let mut out = Vec::new();
        for s in self.state.as_iter() {
            let text = s.to_str_lossy().map_err(|e| e.to_string())?.trim().to_string();
            // "[Musica]", "(applausi)" e simili.
            let aside = text.starts_with(['[', '(', '*', '♪']) && text.ends_with([']', ')', '*', '♪']);
            if text.is_empty() || aside || s.no_speech_probability() > 0.8 {
                continue;
            }
            let t = |cs: i64| (at + Duration::from_millis(cs.max(0) as u64 * 10)).min(end);
            out.push(Line { who: who.clone(), from: t(s.start_timestamp()), to: t(s.end_timestamp()), text });
        }
        Ok(out)
    }
}

fn clock(d: Duration, sep: char) -> String {
    let ms = d.as_millis();
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Sottotitoli: stando accanto al video, i lettori li caricano da soli.
pub fn srt(lines: &[Line]) -> String {
    let one = |(i, l): (usize, &Line)| {
        let to = l.to.max(l.from + Duration::from_millis(500));
        format!("{}\n{} --> {}\n{}: {}\n\n", i + 1, clock(l.from, ','), clock(to, ','), l.who, l.text)
    };
    lines.iter().enumerate().map(one).collect()
}

/// Da leggere: una riga nuova solo quando cambia chi parla.
pub fn txt(lines: &[Line]) -> String {
    let mut out = String::new();
    let mut last = None;
    for l in lines {
        if last == Some(&l.who) {
            out.push(' ');
        } else {
            let s = l.from.as_secs();
            out += &format!("{}[{:02}:{:02}] {}: ", if last.is_some() { "\n" } else { "" }, s / 60, s % 60, l.who);
            last = Some(&l.who);
        }
        out += &l.text;
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn testo_e_sottotitoli() {
        let s = Duration::from_secs;
        let line =
            |who: &str, from, to, text: &str| Line { who: who.into(), from: s(from), to: s(to), text: text.into() };
        let all = [line("Anna", 1, 2, "Ciao."), line("Anna", 3, 4, "Come va?"), line("Bruno", 65, 66, "Bene.")];
        assert_eq!(txt(&all), "[00:01] Anna: Ciao. Come va?\n[01:05] Bruno: Bene.\n");
        assert!(srt(&all).starts_with("1\n00:00:01,000 --> 00:00:02,000\nAnna: Ciao.\n\n2\n"));
        assert!(srt(&all).contains("00:01:05,000 --> 00:01:06,000"));
    }
}
