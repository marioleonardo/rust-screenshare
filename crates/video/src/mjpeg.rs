use crate::{check_size, Decoder, Encoded, Encoder, Frame, Params, Result};
use jpeg_encoder::{ColorType, SamplingFactor};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};

pub fn compress(pixels: &[u8], w: usize, h: usize, quality: u8, color: ColorType) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h / 4);
    let mut enc = jpeg_encoder::Encoder::new(&mut out, quality);
    // Sopra 75 si tiene il colore pieno: il testo colorato resta leggibile.
    enc.set_sampling_factor(if quality >= 75 { SamplingFactor::F_1_1 } else { SamplingFactor::F_2_2 });
    enc.encode(pixels, w as u16, h as u16, color).map_err(|e| e.to_string())?;
    Ok(out)
}

pub fn decompress(data: &[u8], w: usize, h: usize) -> Result<Vec<u8>> {
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA).set_max_width(w).set_max_height(h);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts);
    let px = dec.decode().map_err(|e| format!("jpeg: {e:?}"))?;
    if px.len() != w * h * 4 {
        return Err("jpeg di dimensioni inattese".into());
    }
    Ok(px)
}

pub fn open(data: &[u8]) -> Result<Frame> {
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA).set_max_width(4096);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(data), opts.set_max_height(4096));
    let rgba = dec.decode().map_err(|e| format!("jpeg: {e:?}"))?;
    let (w, h) = dec.dimensions().ok_or("jpeg senza misure")?;
    let f = Frame { width: w as u32, height: h as u32, rgba };
    f.check()?;
    Ok(f)
}

pub struct MjpegEncoder {
    params: Params,
    last: Frame,
}

impl MjpegEncoder {
    pub fn new(params: Params) -> Self {
        Self { params, last: Frame::default() }
    }
}

impl Encoder for MjpegEncoder {
    fn encode(&mut self, f: &Frame, force_key: bool) -> Result<Vec<Encoded>> {
        f.check()?;
        if !force_key && self.last == *f {
            return Ok(vec![]);
        }
        let data = compress(&f.rgba, f.width as usize, f.height as usize, self.params.quality, ColorType::Rgba)?;
        self.last.clone_from(f);
        Ok(vec![Encoded { key: true, width: f.width, height: f.height, data }])
    }

    fn describe(&self) -> String {
        format!("MJPEG, qualità {}", self.params.quality)
    }
}

pub struct MjpegDecoder;

impl Decoder for MjpegDecoder {
    fn decode(&mut self, data: &[u8], width: u32, height: u32, out: &mut Frame) -> Result<bool> {
        check_size(width, height)?;
        out.rgba = decompress(data, width as usize, height as usize)?;
        (out.width, out.height) = (width, height);
        Ok(true)
    }
}
