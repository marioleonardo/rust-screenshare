//! Messaggi WebSocket: il video viaggia in binario, tutto il resto in JSON.

use crate::{Codec, Encoded, Result};
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const HEADER: usize = 20;
/// Oltre questa misura un messaggio viene rifiutato.
pub const MAX_MESSAGE: usize = 32 * 1024 * 1024;
const VIDEO: u8 = 1;
const SOUND: u8 = 2;
const SOUND_HEADER: usize = 8;
/// Un pacchetto da 20 ms dell'audio del computer.
pub const MAX_SOUND: usize = 1500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoHeader {
    pub codec: Codec,
    pub key: bool,
    pub seq: u32,
    /// Millisecondi Unix all'acquisizione, per misurare il ritardo.
    pub time_ms: u64,
    pub width: u32,
    pub height: u32,
}

pub fn pack(codec: Codec, seq: u32, time_ms: u64, e: &Encoded) -> Vec<u8> {
    let mut b = Vec::with_capacity(HEADER + e.data.len());
    b.extend_from_slice(&[VIDEO, codec.id(), e.key as u8, 0]);
    b.extend_from_slice(&seq.to_le_bytes());
    b.extend_from_slice(&time_ms.to_le_bytes());
    b.extend_from_slice(&(e.width as u16).to_le_bytes());
    b.extend_from_slice(&(e.height as u16).to_le_bytes());
    b.extend_from_slice(&e.data);
    b
}

pub fn unpack(b: &[u8]) -> Result<(VideoHeader, &[u8])> {
    if b.len() < HEADER || b[0] != VIDEO {
        return Err("messaggio video non valido".into());
    }
    let head = VideoHeader {
        codec: Codec::from_id(b[1]).ok_or("codec sconosciuto")?,
        key: b[2] == 1,
        seq: u32::from_le_bytes(b[4..8].try_into().unwrap()),
        time_ms: u64::from_le_bytes(b[8..16].try_into().unwrap()),
        width: u16::from_le_bytes([b[16], b[17]]) as u32,
        height: u16::from_le_bytes([b[18], b[19]]) as u32,
    };
    crate::check_size(head.width, head.height)?;
    Ok((head, &b[HEADER..]))
}

/// Il video può arrivare dal server o direttamente: si cambia solo su un'immagine completa più nuova.
#[derive(Default)]
pub struct Paths {
    direct: bool,
    last: u32,
}

impl Paths {
    /// Vero se va mostrata.
    pub fn take(&mut self, direct: bool, b: &[u8]) -> bool {
        let Ok((h, _)) = unpack(b) else { return true };
        if direct != self.direct {
            if !h.key || h.seq.wrapping_sub(self.last) > u32::MAX / 2 {
                return false;
            }
            self.direct = direct;
        }
        self.last = h.seq;
        true
    }
}

/// Audio del computer di chi trasmette: Opus stereo.
pub fn pack_sound(seq: u32, opus: &[u8]) -> Vec<u8> {
    let mut b = vec![SOUND, 0, 0, 0];
    b.extend_from_slice(&seq.to_le_bytes());
    b.extend_from_slice(opus);
    b
}

pub fn unpack_sound(b: &[u8]) -> Option<(u32, &[u8])> {
    let ok = b.len() > SOUND_HEADER && b.len() <= SOUND_HEADER + MAX_SOUND && b[0] == SOUND;
    ok.then(|| (u32::from_le_bytes(b[4..8].try_into().unwrap()), &b[SOUND_HEADER..]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Publisher,
    Viewer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Live,
    Paused,
    Blank,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Line,
    Arrow,
    Circle,
    Text,
}

/// Annotazione, in coordinate 0-1 rispetto all'immagine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub kind: ShapeKind,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub color: [u8; 4],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// Come il router di qualcuno assegna le porte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Nat {
    /// Indirizzi non visti da fuori, o non si sa.
    #[default]
    Unknown,
    /// Sempre la stessa porta.
    Easy,
    /// Una porta diversa per ogni destinazione.
    Hard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    /// Primo messaggio di chi si collega.
    Hello {
        version: u32,
        role: Role,
        room: String,
        #[serde(default)]
        pin: String,
        /// Chiave per trasmettere, se il server la richiede.
        #[serde(default)]
        key: String,
        /// Casuale, scelto da chi trasmette: solo chi lo conosce può riprendere la stanza.
        #[serde(default)]
        owner: String,
        /// Da un browser: direttamente ci si parla solo con WebRTC.
        #[serde(default)]
        web: bool,
    },
    Welcome,
    Error {
        message: String,
    },
    /// Serve un'immagine completa.
    NeedKey,
    Viewers {
        count: usize,
    },
    Status {
        state: State,
    },
    Shapes {
        shapes: Vec<Shape>,
    },
    /// Siete in due: provate a collegarvi senza di me. `stun` sono `:porta` di questo server o `host:porta`.
    Meet {
        token: String,
        stun: Vec<String>,
        /// L'ha deciso chi gestisce la room: vale anche per chi l'ha spento nelle sue impostazioni.
        #[serde(default)]
        must: bool,
        /// Almeno uno dei due è un browser.
        #[serde(default)]
        web: bool,
    },
    /// Dove trovarmi, e l'impronta del certificato da pretendere.
    Peer {
        token: String,
        addrs: Vec<String>,
        cert: String,
        #[serde(default)]
        nat: Nat,
        /// Con WebRTC c'è questo al posto del certificato, e `addrs` sono candidati.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        sdp: String,
    },
    /// Chi trasmette ha perso il collegamento diretto e vuole riprovare.
    Again,
}

impl Msg {
    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("messaggio serializzabile")
    }

    pub fn parse(s: &str) -> Result<Msg> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }
}
