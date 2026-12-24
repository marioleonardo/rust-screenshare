//! Registra in MP4 quello che si vede, qualunque sia il codec della trasmissione.

use crate::mp4::Mp4;
use std::fs::{create_dir_all, File};
use std::io::BufWriter;
use std::path::PathBuf;
use std::time::Instant;
use video::{encoder, Codec, Encoder, Frame, Params};

pub struct Recorder {
    base: PathBuf,
    start: Instant,
    part: u32,
    open: Option<Part>,
}

struct Part {
    path: PathBuf,
    size: (u32, u32),
    enc: Box<dyn Encoder>,
    mp4: Mp4<BufWriter<File>>,
    from: Instant,
}

impl Recorder {
    /// Senza cartella usa quella dei video dell'utente.
    pub fn create(dir: Option<PathBuf>) -> Result<Recorder, String> {
        let dir = dir.or_else(dirs::video_dir).or_else(dirs::home_dir).ok_or("nessuna cartella dove salvare")?;
        create_dir_all(&dir).map_err(|e| e.to_string())?;
        let base = dir.join(format!("schermo-{}", jiff::ZonedDateTime::now().strftime("%Y-%m-%d-%H%M%S")));
        Ok(Recorder { base, start: Instant::now(), part: 0, open: None })
    }

    /// File in corso. Se l'immagine cambia dimensioni ne inizia un altro.
    pub fn path(&self) -> PathBuf {
        self.open.as_ref().map_or(self.base.clone(), |p| p.path.clone())
    }

    pub fn add(&mut self, f: &Frame) -> Result<(), String> {
        if self.open.as_ref().is_none_or(|p| p.size != (f.width, f.height)) {
            if let Some(p) = self.open.take() {
                p.close()?;
            }
            self.part += 1;
            let mut name = self.base.clone().into_os_string();
            name.push(if self.part == 1 { ".mp4".into() } else { format!("-{}.mp4", self.part) });
            let path = PathBuf::from(name);
            let file = File::create_new(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let params =
                Params { codec: Codec::H264, bitrate_kbps: 8000, keyframe_secs: 2, max_height: 0, ..Params::default() };
            self.open = Some(Part {
                path,
                size: (f.width, f.height),
                enc: encoder(&params)?,
                mp4: Mp4::new(BufWriter::new(file), f.width, f.height),
                from: Instant::now(),
            });
        }
        let p = self.open.as_mut().unwrap();
        let at = p.from.elapsed().as_millis() as u64;
        for e in p.enc.encode(f, false)? {
            p.mp4.add(&e.data, e.key, at).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn seconds(&self) -> u64 {
        self.start.elapsed().as_secs()
    }

    pub fn finish(mut self) -> Result<PathBuf, String> {
        let path = self.path();
        self.open.take().ok_or("nessuna immagine ricevuta")?.close()?;
        Ok(path)
    }
}

impl Part {
    fn close(self) -> Result<(), String> {
        let end = self.from.elapsed().as_millis() as u64;
        self.mp4.finish(end).map_err(|e| e.to_string())
    }
}
