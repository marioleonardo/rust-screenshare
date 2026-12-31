//! Gli errori in un file, per capire cosa non va. Mai messaggi, nomi, indirizzi o chiavi.

use crate::login;
use log::{Level, LevelFilter, Log, Metadata, Record};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

const FILES: [&str; 2] = ["finestra", "attesa"];
/// Oltre, si ricomincia tenendo quello di prima.
const MOST: u64 = 256 << 10;

struct Diary {
    /// Sul terminale, se lo chiede `RUST_LOG`.
    screen: env_logger::Logger,
    name: &'static str,
    file: Mutex<Option<File>>,
}

fn ours(m: &Metadata) -> bool {
    let known = ["screenshare", "relay", "video", "seal", "crash"].iter().any(|t| m.target().starts_with(t));
    m.level() <= if known { Level::Info } else { Level::Error }
}

fn path(name: &str, old: bool) -> PathBuf {
    login::folder().join(format!("diario-{name}{}.log", if old { "-prima" } else { "" }))
}

fn now() -> String {
    jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S").to_string()
}

impl Diary {
    fn note(&self, line: &str) {
        let Ok(mut f) = self.file.lock() else { return };
        if f.as_ref().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() > MOST) {
            *f = None;
            let _ = std::fs::rename(path(self.name, false), path(self.name, true));
        }
        if f.is_none() {
            let _ = std::fs::create_dir_all(login::folder());
            let mut o = File::options();
            o.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            *f = o.open(path(self.name, false)).ok();
        }
        if let Some(f) = f.as_mut() {
            let _ = writeln!(f, "{} {}", now(), clean(line));
        }
    }
}

impl Log for Diary {
    fn enabled(&self, m: &Metadata) -> bool {
        ours(m) || self.screen.enabled(m)
    }

    fn log(&self, r: &Record) {
        self.screen.log(r);
        if ours(r.metadata()) {
            self.note(&format!("{} {}: {}", r.level(), r.target(), r.args()));
        }
    }

    fn flush(&self) {}
}

/// `agent`: l'attesa a finestra chiusa, che ha un diario suo.
pub fn start(agent: bool) {
    let screen = env_logger::Logger::from_default_env();
    let level = screen.filter().max(LevelFilter::Info);
    let diary = Diary { screen, name: FILES[agent as usize], file: Mutex::default() };
    if log::set_boxed_logger(Box::new(diary)).is_ok() {
        log::set_max_level(level);
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let at = p.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        // Il testo può contenere di tutto: si tiene solo dove è successo.
        log::error!(target: "crash", "errore interno in {at}");
        before(p);
    }));
}

/// Toglie quello che può dire chi o dove: indirizzi, posta, percorsi, codici.
fn clean(line: &str) -> String {
    let home = dirs::home_dir().map(|h| h.display().to_string()).filter(|h| h.len() > 3);
    let line = home.map_or(line.to_string(), |h| line.replace(&h, "~"));
    let word = |w: &str| {
        let bare = w.trim_matches(|c: char| !c.is_alphanumeric() && c != ':' && c != '~' && c != '/');
        let ip = |s: &str| s.parse::<std::net::IpAddr>().is_ok() || s.parse::<std::net::SocketAddr>().is_ok();
        let hide = if w.contains("://") {
            "[indirizzo]"
        } else if w.contains('@') {
            "[posta]"
        } else if ip(bare) || ip(w.trim_matches(['(', ')', ',', '.', ';', '"', '\''])) {
            "[ip]"
        } else if host(bare) {
            "[server]"
        } else if code(bare) {
            "[codice]"
        } else {
            return w.to_string();
        };
        hide.to_string()
    };
    line.lines().next().unwrap_or("").split(' ').map(word).collect::<Vec<_>>().join(" ").chars().take(500).collect()
}

/// `nome.dominio.it` o `nome.dominio.it:porta`, ma non un file di codice o una versione.
fn host(w: &str) -> bool {
    let w = w.trim_end_matches(':');
    let name = w.rsplit_once(':').filter(|(_, p)| p.parse::<u16>().is_ok()).map_or(w, |(n, _)| n);
    let Some((_, end)) = name.rsplit_once('.') else { return false };
    let fine = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let file = ["rs", "json", "log", "txt", "so", "dll", "exe", "ron"].contains(&end);
    fine && end.len() >= 2 && end.chars().all(|c| c.is_ascii_alphabetic()) && !file
}

/// Lungo e senza senso: può essere una chiave.
fn code(w: &str) -> bool {
    let part = |p: &str| {
        p.len() >= 16
            && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_=+".contains(c))
            && p.chars().any(|c| c.is_ascii_digit())
    };
    w.split(['/', '.', '=', ':', '"', '\'']).any(part)
}

/// Tutto quello che serve a chi deve capire il problema, in un testo.
pub fn report(facts: &[(&str, String)]) -> String {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut t = format!(
        "Rustrovo {}, {} {}, {cores} core\nRaccolto il {}\n",
        video::APP,
        std::env::consts::OS,
        std::env::consts::ARCH,
        now()
    );
    for (name, v) in facts {
        t += &format!("{name}: {}\n", clean(v));
    }
    for (name, old) in FILES.iter().flat_map(|n| [(n, true), (n, false)]) {
        if let Ok(log) = std::fs::read_to_string(path(name, old)) {
            t += &format!("\n== {name}{}\n{log}", if old { ", prima" } else { "" });
        }
    }
    t
}

/// Scrive il testo dove si trovano i file scaricati.
pub fn save(facts: &[(&str, String)]) -> Result<PathBuf, String> {
    let test = std::env::var_os("PROJ_HOME").map(PathBuf::from);
    let dir = test.or_else(dirs::download_dir).or_else(dirs::home_dir).ok_or("nessuna cartella dove salvare")?;
    let file = dir.join("rustrovo-diagnosi.txt");
    std::fs::write(&file, report(facts)).map_err(|e| e.to_string())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nel_diario_non_finisce_chi_o_dove() {
        for (dirty, fine) in [
            ("webcam: dispositivo occupato", "webcam: dispositivo occupato"),
            ("apro https://schermo.example.com/#s=1&p=2 adesso", "apro [indirizzo] adesso"),
            ("anna@example.com non risponde", "[posta] non risponde"),
            ("visto da 192.0.2.7:7878 come (198.51.100.4)", "visto da [ip] come [ip]"),
            ("schermo.example.com: nome sconosciuto", "[server] nome sconosciuto"),
            ("errore interno in src/ui/mod.rs:12", "errore interno in src/ui/mod.rs:12"),
            ("chiave eyJhbGciOiJSUzI1NiJ9abc rifiutata", "chiave [codice] rifiutata"),
            ("versione 0.4.0", "versione 0.4.0"),
            ("prima riga\nseconda", "prima riga"),
        ] {
            assert_eq!(clean(dirty), fine);
        }
    }
}
