//! Messaggi del team: chi c'è, chi trasmette, voce, puntatori e controllo remoto.
//! Passano da `/team`, separati dal video: un frame grosso non deve far aspettare la voce.

use crate::chat::{Body, Call, Card, Contact, Group, Meeting, Office, Said, Status, Wishes};
use crate::proto::Shape;
use crate::Result;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub const TEAM_VERSION: u32 = 2;
pub const MAX_TEXT: usize = 96 * 1024;
/// La voce: 48 kHz mono, un pacchetto ogni 20 ms.
pub const RATE: u32 = 48_000;
pub const SAMPLES: usize = 960;
pub const MAX_VOICE: usize = 1500;
const VOICE: u8 = 2;
const VOICE_HEADER: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// In attesa in background: riceve solo l'elenco delle trasmissioni.
    Agent,
    Window,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    /// Vale finché il server resta acceso.
    pub id: u32,
    /// Sempre uguale per la stessa persona, senza rivelare chi è in Zitadel.
    #[serde(default)]
    pub tag: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guest {
    pub person: u32,
    pub mic: bool,
    /// Sta registrando o trascrivendo: lo devono sapere tutti.
    #[serde(default)]
    pub recording: bool,
    #[serde(default)]
    pub hand: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub id: u32,
    pub by: Person,
    pub title: String,
    /// Per collegarsi al video come in una stanza qualsiasi.
    pub room: String,
    /// Diverso per ogni persona: smette di valere quando perde l'accesso.
    pub pin: String,
    #[serde(default)]
    pub guests: Vec<Guest>,
    /// Chi può usare mouse e tastiera di chi trasmette.
    #[serde(default)]
    pub control: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Posizioni da 0 a 1 rispetto all'immagine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Input {
    Move {
        at: [f32; 2],
    },
    Button {
        at: [f32; 2],
        button: Button,
        down: bool,
    },
    Scroll {
        x: i32,
        y: i32,
    },
    Text {
        text: String,
    },
    /// Tasto premuto e rilasciato, col nome che ha nel web: "Enter", "ArrowLeft", "c"…
    /// Così un tasto non può restare premuto se cade la linea.
    Key {
        key: String,
        /// Il tasto principale: Ctrl, o Cmd su Mac.
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        alt: bool,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        meta: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Ask {
    Hello {
        version: u32,
        id_token: String,
        access_token: String,
        /// Casuale, uguale per agente e finestra dello stesso computer.
        device: String,
        kind: Kind,
    },
    /// Chiede di trasmettere; in `only` i `tag` di chi può vedere, vuoto = tutto il team.
    Share {
        title: String,
        #[serde(default)]
        only: Vec<String>,
    },
    /// Apre o chiude il link per chi non è del team. Solo chi trasmette.
    OpenLink {
        share: u32,
        on: bool,
    },
    Join {
        share: u32,
    },
    Leave {
        share: u32,
    },
    Mic {
        share: u32,
        on: bool,
    },
    Recording {
        share: u32,
        on: bool,
    },
    /// Alza o abbassa la mano.
    Hand {
        share: u32,
        on: bool,
    },
    /// "Vuoi parlare?": l'altro decide se aprire il suo microfono.
    AskVoice {
        share: u32,
        person: u32,
    },
    AskControl {
        share: u32,
    },
    /// Da chi trasmette: tutti quelli che possono comandare. Da chi guarda: rinuncia lui.
    LetControl {
        share: u32,
        people: Vec<u32>,
    },
    Point {
        share: u32,
        at: [f32; 2],
    },
    Draw {
        share: u32,
        shape: Shape,
    },
    Input {
        share: u32,
        input: Input,
    },
    /// Al posto di `Hello`, per chi entra in una riunione dal link senza avere un account.
    Guest {
        version: u32,
        name: String,
        meeting: String,
        pin: String,
    },
    /// Vuole i messaggi. `keeps`: questo computer li salva, e il server li mette da parte per lui.
    Inbox {
        keeps: bool,
    },
    Say {
        id: String,
        to: String,
        body: Body,
    },
    /// Il messaggio numero `n` è al sicuro: il server può dimenticarlo.
    Got {
        n: u64,
    },
    /// Crea o cambia un gruppo.
    Group {
        group: Group,
    },
    /// Esce da un gruppo; chi lo gestisce lo scioglie.
    Quit {
        group: String,
    },
    Prefer {
        wishes: Wishes,
    },
    /// La mia chiave pubblica. Senza `replace` quella che c'è già resta: è di un altro mio computer.
    Key {
        key: String,
        #[serde(default)]
        replace: bool,
    },
    Status {
        status: Status,
        #[serde(default)]
        note: String,
    },
    /// Sta scrivendo.
    Typing {
        to: String,
    },
    /// Letto fino a qui, anche sugli altri miei computer.
    Read {
        with: String,
        at: u64,
    },
    /// Messaggi conservati sul server, prima di `before` (millisecondi).
    Past {
        with: String,
        before: u64,
    },
    /// Cancella dal server una conversazione conservata.
    Purge {
        with: String,
    },
    /// Apre una chiamata, o quella di una riunione. `only` come in `Share`.
    Call {
        title: String,
        only: Vec<String>,
        #[serde(default)]
        meeting: Option<String>,
    },
    /// Crea o cambia una riunione.
    Plan {
        meeting: Meeting,
    },
    Cancel {
        meeting: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Tell {
    Welcome {
        me: Person,
        team: String,
    },
    /// `again`: basta rientrare con un accesso aggiornato.
    Error {
        message: String,
        #[serde(default)]
        again: bool,
    },
    /// Chi è collegato adesso.
    People {
        people: Vec<Person>,
    },
    Shares {
        shares: Vec<Share>,
    },
    /// Con questi dati si trasmette al relay.
    Granted {
        share: u32,
        room: String,
        pin: String,
        key: String,
    },
    /// Il PIN del link aperto a tutti, o None se è chiuso. Lo riceve solo chi trasmette.
    Link {
        share: u32,
        pin: Option<String>,
    },
    Refused {
        message: String,
    },
    /// Sullo stesso computer è aperta una finestra: l'agente può stare fermo.
    Window {
        open: bool,
    },
    VoiceAsked {
        share: u32,
        by: Person,
    },
    ControlAsked {
        share: u32,
        by: Person,
    },
    Pointed {
        share: u32,
        by: u32,
        at: [f32; 2],
    },
    Drawn {
        share: u32,
        by: u32,
        shape: Shape,
    },
    Did {
        share: u32,
        by: u32,
        input: Input,
    },
    /// La posta è aperta. `boot` cambia se il server riparte; `pass` serve per i file.
    Ready {
        boot: String,
        pass: String,
        max_file: u64,
        /// Il server può mandare inviti per posta.
        mail: bool,
    },
    Contacts {
        contacts: Vec<Contact>,
    },
    Cards {
        cards: Vec<Card>,
    },
    Office {
        office: Box<Office>,
    },
    /// Qualcosa non si può fare.
    Notice {
        message: String,
    },
    Typing {
        with: String,
        by: Contact,
    },
    /// Dal più vecchio. `more`: ce ne sono altri prima.
    Past {
        with: String,
        said: Vec<Said>,
        more: bool,
    },
    Said {
        n: u64,
        said: Said,
    },
    Sent {
        id: String,
        at: u64,
    },
    Unsent {
        id: String,
        message: String,
    },
    /// La chiamata chiesta è aperta, e chi l'ha chiesta è già dentro.
    Called {
        share: u32,
    },
    /// Arriva sempre prima di `Shares`.
    Calls {
        calls: Vec<Call>,
    },
    Meetings {
        meetings: Vec<Meeting>,
    },
    /// Com'è andata con una riunione, inviti compresi.
    Planned {
        message: String,
        ok: bool,
    },
}

/// Quello che serve per accedere, chiesto al server prima del login.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Login {
    pub issuer: String,
    pub client_id: String,
    pub web_client_id: String,
    #[serde(default = "scopes")]
    pub scopes: String,
}

fn scopes() -> String {
    SCOPES.into()
}

/// Quelli di Zitadel; altri provider ignorano o cambiano gli ultimi due.
pub const SCOPES: &str =
    "openid profile email offline_access urn:zitadel:iam:user:resourceowner urn:zitadel:iam:org:project:roles";

pub fn json(m: &impl Serialize) -> String {
    serde_json::to_string(m).expect("messaggio serializzabile")
}

pub fn parse<T: DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    pub seq: u16,
    pub share: u32,
    /// Lo scrive il server: nessuno può parlare a nome di altri.
    pub by: u32,
}

pub fn pack_voice(v: Voice, opus: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(VOICE_HEADER + opus.len());
    b.extend_from_slice(&[VOICE, 0]);
    b.extend_from_slice(&v.seq.to_le_bytes());
    b.extend_from_slice(&v.share.to_le_bytes());
    b.extend_from_slice(&v.by.to_le_bytes());
    b.extend_from_slice(opus);
    b
}

pub fn unpack_voice(b: &[u8]) -> Result<(Voice, &[u8])> {
    if b.len() <= VOICE_HEADER || b.len() > VOICE_HEADER + MAX_VOICE || b[0] != VOICE {
        return Err("pacchetto voce non valido".into());
    }
    let n = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    Ok((Voice { seq: u16::from_le_bytes([b[2], b[3]]), share: n(4), by: n(8) }, &b[VOICE_HEADER..]))
}
