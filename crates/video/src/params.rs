use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    /// Comportamento originale: un encoder nuovo a ogni frame.
    H264Classic,
    H264,
    #[default]
    Tiles,
    Mjpeg,
    Ffmpeg,
}

impl Codec {
    pub const ALL: [Codec; 5] = [Codec::Tiles, Codec::H264, Codec::Ffmpeg, Codec::Mjpeg, Codec::H264Classic];

    pub fn label(self) -> &'static str {
        match self {
            Codec::Tiles => "Riquadri",
            Codec::H264 => "H.264",
            Codec::Ffmpeg => "H.264 hardware (FFmpeg)",
            Codec::Mjpeg => "MJPEG",
            Codec::H264Classic => "H.264 classico",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Codec::Tiles => "Testo perfetto. Ideale per codice, slide e documenti.",
            Codec::H264 => "Banda costante. Adatto a video e animazioni.",
            Codec::Ffmpeg => "Usa la scheda video, se c'è. Richiede FFmpeg installato.",
            Codec::Mjpeg => "Semplice e robusto, ma usa molta banda.",
            Codec::H264Classic => "La versione originale, utile come confronto.",
        }
    }

    pub fn is_h264(self) -> bool {
        matches!(self, Codec::H264 | Codec::H264Classic | Codec::Ffmpeg)
    }

    pub fn uses_bitrate(self) -> bool {
        matches!(self, Codec::H264 | Codec::Ffmpeg)
    }

    pub fn uses_quality(self) -> bool {
        matches!(self, Codec::Tiles | Codec::Mjpeg)
    }

    pub fn id(self) -> u8 {
        self as u8
    }

    pub fn from_id(id: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Text,
    Video,
    LowLatency,
    LowBandwidth,
}

impl Preset {
    pub const ALL: [Preset; 4] = [Preset::Text, Preset::Video, Preset::LowLatency, Preset::LowBandwidth];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Text => "Testo nitido",
            Preset::Video => "Video fluido",
            Preset::LowLatency => "Bassa latenza",
            Preset::LowBandwidth => "Poca banda",
        }
    }

    pub fn params(self) -> Params {
        let base = Params::default();
        match self {
            Preset::Text => Params { fps: 20, quality: 85, max_height: 0, ..base },
            Preset::Video => Params { codec: Codec::H264, fps: 30, bitrate_kbps: 6000, ..base },
            Preset::LowLatency => Params { codec: Codec::H264, fps: 60, bitrate_kbps: 5000, max_height: 720, ..base },
            Preset::LowBandwidth => Params { codec: Codec::H264, fps: 10, bitrate_kbps: 800, max_height: 720, ..base },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    pub codec: Codec,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// 1-100, per le parti fotografiche di Riquadri e per MJPEG.
    pub quality: u8,
    /// Secondi tra due immagini complete (solo H.264).
    pub keyframe_secs: u32,
    /// 0 = risoluzione originale.
    pub max_height: u32,
    /// Deflate al posto di LZ4: meno banda, più CPU.
    pub compact: bool,
    pub threads: u16,
    /// Encoder FFmpeg; vuoto = scelta automatica.
    pub ffmpeg_encoder: String,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            codec: Codec::Tiles,
            fps: 30,
            bitrate_kbps: 4000,
            quality: 80,
            keyframe_secs: 10,
            max_height: 1080,
            compact: true,
            threads: 0,
            ffmpeg_encoder: String::new(),
        }
    }
}

impl Params {
    /// Riporta i valori in un intervallo che nessun encoder rifiuta.
    pub fn sane(mut self) -> Self {
        self.fps = self.fps.clamp(1, 120);
        self.bitrate_kbps = self.bitrate_kbps.clamp(100, 100_000);
        self.quality = self.quality.clamp(1, 100);
        self.keyframe_secs = self.keyframe_secs.clamp(1, 60);
        self.threads = self.threads.min(16);
        if self.max_height != 0 {
            self.max_height = self.max_height.clamp(144, 4320);
        }
        self
    }
}
