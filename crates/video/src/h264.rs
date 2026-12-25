use crate::{check_size, Decoder, Encoded, Encoder, Frame, Params, Result};
use openh264::encoder::{
    BitRate, Complexity, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, RateControlMode, UsageType,
};
use openh264::formats::{RgbaSliceU8, YUVBuffer, YUVSource};
use openh264::{OpenH264API, Timestamp};

fn err(e: openh264::Error) -> String {
    format!("h264: {e}")
}

fn even(f: &Frame) -> Result<()> {
    f.check()?;
    if !f.width.is_multiple_of(2) || !f.height.is_multiple_of(2) {
        return Err("H.264 richiede lati pari".into());
    }
    Ok(())
}

fn yuv(f: &Frame) -> YUVBuffer {
    YUVBuffer::from_rgba8_source(RgbaSliceU8::new(&f.rgba, (f.width as usize, f.height as usize)))
}

/// Il codec della prima versione, tenuto com'era: ogni frame è una immagine completa.
pub struct ClassicEncoder;

impl Encoder for ClassicEncoder {
    fn encode(&mut self, f: &Frame, _force_key: bool) -> Result<Vec<Encoded>> {
        even(f)?;
        let mut enc = openh264::encoder::Encoder::new().map_err(err)?;
        let data = enc.encode(&yuv(f)).map_err(err)?.to_vec();
        Ok(vec![Encoded { key: true, width: f.width, height: f.height, data }])
    }

    fn describe(&self) -> String {
        "OpenH264, encoder nuovo a ogni frame".into()
    }
}

/// Un solo encoder per sessione: dopo la prima immagine viaggiano solo le differenze.
pub struct SessionEncoder {
    enc: openh264::encoder::Encoder,
    params: Params,
    yuv: YUVBuffer,
    frames: u64,
}

impl SessionEncoder {
    pub fn new(params: Params) -> Result<Self> {
        let cfg = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(params.bitrate_kbps * 1000))
            .max_frame_rate(FrameRate::from_hz(params.fps as f32))
            .intra_frame_period(IntraFramePeriod::from_num_frames(params.keyframe_secs * params.fps))
            .complexity(Complexity::Low)
            .num_threads(params.threads)
            .adaptive_quantization(false)
            .background_detection(false)
            // Senza saltare frame OpenH264 non rispetta il bitrate con i contenuti da schermo.
            .skip_frames(true);
        let enc = openh264::encoder::Encoder::with_api_config(OpenH264API::from_source(), cfg).map_err(err)?;
        Ok(Self { enc, params, yuv: YUVBuffer::new(2, 2), frames: 0 })
    }
}

impl Encoder for SessionEncoder {
    fn encode(&mut self, f: &Frame, force_key: bool) -> Result<Vec<Encoded>> {
        even(f)?;
        let size = (f.width as usize, f.height as usize);
        let resized = self.yuv.dimensions() != size;
        if resized {
            // Il controllo della banda ricorda la misura vecchia e salterebbe fotogrammi per secondi.
            if self.frames > 0 {
                *self = Self::new(self.params.clone())?;
            }
            self.yuv = YUVBuffer::new(size.0, size.1);
        } else if force_key && self.frames > 0 {
            self.enc.force_intra_frame();
        }
        self.yuv.read_rgba8(RgbaSliceU8::new(&f.rgba, size));
        let ts = Timestamp::from_millis(self.frames * 1000 / self.params.fps as u64);
        self.frames += 1;
        let bits = self.enc.encode_at(&self.yuv, ts).map_err(err)?;
        let key = matches!(bits.frame_type(), FrameType::IDR);
        let data = bits.to_vec();
        if data.is_empty() {
            return Ok(vec![]);
        }
        Ok(vec![Encoded { key, width: f.width, height: f.height, data }])
    }

    fn describe(&self) -> String {
        format!("OpenH264, {} kbps", self.params.bitrate_kbps)
    }
}

pub struct H264Decoder {
    dec: openh264::decoder::Decoder,
}

impl H264Decoder {
    pub fn new() -> Result<Self> {
        Ok(Self { dec: openh264::decoder::Decoder::new().map_err(err)? })
    }
}

impl Decoder for H264Decoder {
    fn decode(&mut self, data: &[u8], width: u32, height: u32, out: &mut Frame) -> Result<bool> {
        check_size(width, height)?;
        let Some(img) = self.dec.decode(data).map_err(err)? else {
            return Ok(false);
        };
        // Conta la misura scritta nel flusso, non quella dichiarata dalla rete.
        let (w, h) = img.dimensions();
        if (w, h) != (width as usize, height as usize) {
            return Err("dimensioni H.264 diverse da quelle dichiarate".into());
        }
        out.rgba.resize(w * h * 4, 255);
        img.write_rgba8(&mut out.rgba);
        (out.width, out.height) = (width, height);
        Ok(true)
    }
}
