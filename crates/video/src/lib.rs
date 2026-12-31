//! Moduli di compressione e protocollo, condivisi da app desktop, relay e versione web.

pub mod admin;
pub mod ally;
pub mod board;
pub mod chat;
#[cfg(feature = "native")]
mod ffmpeg;
#[cfg(feature = "native")]
mod h264;
pub mod look;
mod mjpeg;
pub mod ogg;
mod params;
pub mod proto;
pub mod segment;
pub mod stun;
pub mod synth;
pub mod team;
mod tiles;

pub use params::{Codec, Params, Preset};

/// La versione di app, server e web: escono insieme.
pub const APP: &str = env!("CARGO_PKG_VERSION");

/// `1.2.3` in numeri.
pub fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut p = v.split('.').map(|n| n.parse().ok());
    let all = [p.next()??, p.next()??, p.next()??];
    p.next().is_none().then_some(all)
}

/// `v` è più nuova di questa.
pub fn newer(v: &str) -> bool {
    numbers(v) > numbers(APP)
}

/// Limite alle dimensioni accettate dalla rete (8K).
pub const MAX_PIXELS: usize = 7680 * 4320;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Default, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// RGBA, 4 byte per pixel, senza padding.
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Self {
        let mut rgba = vec![0; width as usize * height as usize * 4];
        rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        Self { width, height, rgba }
    }

    pub fn check(&self) -> Result<()> {
        check_size(self.width, self.height)?;
        if self.rgba.len() != self.width as usize * self.height as usize * 4 {
            return Err("buffer e dimensioni non corrispondono".into());
        }
        Ok(())
    }

    /// Ritaglio sempre valido: rientra nei bordi e ha lati pari, come vuole H.264.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Frame {
        if self.width < 2 || self.height < 2 {
            return self.clone();
        }
        let x = x.min(self.width - 2);
        let y = y.min(self.height - 2);
        let w = w.clamp(2, self.width - x) & !1;
        let h = h.clamp(2, self.height - y) & !1;
        if (x, y, w, h) == (0, 0, self.width, self.height) {
            return self.clone();
        }
        let stride = self.width as usize * 4;
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..y + h {
            let start = row as usize * stride + x as usize * 4;
            rgba.extend_from_slice(&self.rgba[start..start + w as usize * 4]);
        }
        Frame { width: w, height: h, rgba }
    }

    /// Aggiunge nero a destra e sotto: gli encoder H.264 rifiutano le immagini troppo piccole.
    pub fn at_least(self, min_width: u32, min_height: u32) -> Frame {
        let (w, h) = (self.width.max(min_width), self.height.max(min_height));
        if (w, h) == (self.width, self.height) || self.rgba.is_empty() {
            return self;
        }
        let mut f = Frame::new(w, h);
        let (from, to) = (self.width as usize * 4, w as usize * 4);
        for (a, b) in self.rgba.chunks_exact(from).zip(f.rgba.chunks_exact_mut(to)) {
            b[..from].copy_from_slice(a);
        }
        f
    }

    /// Riduce mediando i pixel, finché l'altezza rientra in `max_height`.
    pub fn fit_height(self, max_height: u32) -> Frame {
        if max_height == 0 || self.height <= max_height {
            return self;
        }
        let h = max_height & !1;
        let w = ((self.width as u64 * h as u64 / self.height as u64) as u32).max(2) & !1;
        let edges =
            |n: u32, src: u32| -> Vec<usize> { (0..=n).map(|i| (i as u64 * src as u64 / n as u64) as usize).collect() };
        let (xs, ys) = (edges(w, self.width), edges(h, self.height));
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in ys.windows(2) {
            for x in xs.windows(2) {
                let mut sum = [0u32; 3];
                for row in y[0]..y[1] {
                    let at = row * self.width as usize * 4;
                    for p in self.rgba[at + x[0] * 4..at + x[1] * 4].as_chunks::<4>().0 {
                        (0..3).for_each(|c| sum[c] += p[c] as u32);
                    }
                }
                let n = ((y[1] - y[0]) * (x[1] - x[0])) as u32;
                rgba.extend_from_slice(&[(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
            }
        }
        Frame { width: w, height: h, rgba }
    }
}

/// Oltre, molte schede video non sanno mostrare l'immagine.
const MAX_SIDE: u32 = 8192;

pub fn check_size(width: u32, height: u32) -> Result<()> {
    if width < 2 || height < 2 || width > MAX_SIDE || height > MAX_SIDE || width as usize * height as usize > MAX_PIXELS
    {
        return Err(format!("dimensioni non valide: {width}x{height}"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Encoded {
    pub key: bool,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

pub trait Encoder: Send {
    /// Zero pacchetti se nulla è cambiato; più di uno se il codec lavora in differita.
    fn encode(&mut self, frame: &Frame, force_key: bool) -> Result<Vec<Encoded>>;
    /// Vero se un'immagine identica alla precedente può non essere passata a `encode`.
    fn can_skip_identical(&self) -> bool {
        true
    }
    fn describe(&self) -> String;
}

pub trait Decoder: Send {
    /// Aggiorna `out`; false se il pacchetto non produce ancora un'immagine.
    fn decode(&mut self, data: &[u8], width: u32, height: u32, out: &mut Frame) -> Result<bool>;
}

pub fn encoder(params: &Params) -> Result<Box<dyn Encoder>> {
    let p = params.clone().sane();
    match p.codec {
        Codec::Tiles => Ok(Box::new(tiles::TilesEncoder::new(p))),
        Codec::Mjpeg => Ok(Box::new(mjpeg::MjpegEncoder::new(p))),
        #[cfg(feature = "native")]
        Codec::H264Classic => Ok(Box::new(h264::ClassicEncoder)),
        #[cfg(feature = "native")]
        Codec::H264 => Ok(Box::new(h264::SessionEncoder::new(p)?)),
        #[cfg(feature = "native")]
        Codec::Ffmpeg => Ok(Box::new(ffmpeg::FfmpegEncoder::new(p)?)),
        #[cfg(not(feature = "native"))]
        other => Err(format!("{} non è disponibile su questa piattaforma", other.label())),
    }
}

pub fn decoder(codec: Codec) -> Result<Box<dyn Decoder>> {
    match codec {
        Codec::Tiles => Ok(Box::new(tiles::TilesDecoder::default())),
        Codec::Mjpeg => Ok(Box::new(mjpeg::MjpegDecoder)),
        #[cfg(feature = "native")]
        Codec::H264 | Codec::H264Classic | Codec::Ffmpeg => Ok(Box::new(h264::H264Decoder::new()?)),
        #[cfg(not(feature = "native"))]
        other => Err(format!("{} va decodificato dal browser", other.label())),
    }
}

/// Encoder H.264 di FFmpeg che funzionano davvero su questa macchina, dal più veloce.
#[cfg(feature = "native")]
pub fn ffmpeg_encoders() -> &'static [&'static str] {
    ffmpeg::available()
}

/// PSNR in dB; infinito se le immagini sono identiche.
pub fn psnr(a: &Frame, b: &Frame) -> f64 {
    if (a.width, a.height) != (b.width, b.height) {
        return 0.0;
    }
    let sum: u64 = a
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba.as_chunks::<4>().0)
        .map(|(p, q)| (0..3).map(|i| (p[i] as i64 - q[i] as i64).pow(2) as u64).sum::<u64>())
        .sum();
    let mse = sum as f64 / (a.width as f64 * a.height as f64 * 3.0);
    10.0 * (255.0f64 * 255.0 / mse).log10()
}

/// Un'immagine JPEG qualsiasi, per esempio di una webcam.
pub fn jpeg(data: &[u8]) -> Result<Frame> {
    mjpeg::open(data)
}

/// Un'immagine di webcam pronta da mandare in una chiamata.
pub fn camera(f: &Frame, height: u32) -> Result<Vec<u8>> {
    let f = f.clone().fit_height(height);
    for quality in [60, 40, 20] {
        let b = mjpeg::compress(&f.rgba, f.width as usize, f.height as usize, quality, jpeg_encoder::ColorType::Rgba)?;
        if b.len() <= team::MAX_CAMERA {
            return Ok(b);
        }
    }
    Err("immagine troppo pesante".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioni() {
        assert_eq!((numbers("0.10.2"), numbers("0.4"), numbers("0.4.0-x")), (Some([0, 10, 2]), None, None));
        assert!(newer("99.0.0") && !newer(APP) && !newer("0.3.9") && !newer(""));
    }
}
