//! Messaggi del team: chi c'è, chi trasmette, voce, puntatori e controllo remoto.
//! Passano da `/team`, separati dal video: un frame grosso non deve far aspettare la voce.

use crate::admin::{Act, Desk};
use crate::ally::Deal;
use crate::board::Op;
use crate::chat::{Body, Call, Card, Contact, Group, Knock, Meeting, Office, Said, Seat, Status, Wishes};
use crate::proto::Shape;
use crate::Result;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Cambia solo se app e server non possono più capirsi. Per il resto quello che non si conosce si ignora.
pub const TEAM_VERSION: u32 = 2;
/// Cresce a ogni aggiunta: chi parla con un server più vecchio sa cosa non può chiedergli. La 0.3 vale 0.
pub const LEVEL: u32 = 7;
pub const MAX_TEXT: usize = 96 * 1024;
/// La voce: 48 kHz mono, un pacchetto ogni 20 ms.
pub const RATE: u32 = 48_000;
pub const SAMPLES: usize = 960;
pub const MAX_VOICE: usize = 1500;
const VOICE: u8 = 2;
const CAMERA: u8 = 3;
const HEADER: usize = 12;
/// Un'immagine di webcam. Sono foto intere: se una si perde non importa, e la voce passa prima.
pub const MAX_CAMERA: usize = 48 * 1024;
/// Le faccine che si mandano in chiamata.
pub const CHEERS: [&str; 6] = ["👍", "👏", "❤", "😂", "😮", "🎉"];
/// Per quanti millisecondi si vedono.
pub const CHEER_MS: u64 = 4000;
/// Quanto resta un sottotitolo.
pub const CAPTION_MS: u64 = 7000;
/// Quanto può essere lunga una frase dei sottotitoli.
pub const MAX_CAPTION: usize = 600;
/// Quante webcam insieme in una chiamata.
pub const MAX_CAMERAS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// In attesa in background: riceve solo l'elenco delle trasmissioni.
    Agent,
    Window,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    #[serde(default)]
    pub cam: bool,
    #[serde(default)]
    pub captions: bool,
    #[serde(flatten)]
    pub seat: Seat,
}

impl Guest {
    pub fn seat(&self) -> u32 {
        self.seat.number(self.person)
    }

    pub fn is_me(&self, me: u32) -> bool {
        self.seat.mine || self.seat.id == 0 && self.person == me
    }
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
    /// La room in cui trasmette.
    #[serde(default)]
    pub group: Option<String>,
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

/// L'iscrizione di un browser agli avvisi a pagina chiusa.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Push {
    pub url: String,
    pub key: String,
    pub auth: String,
    /// La pagina di questo server, per dire al servizio chi manda gli avvisi.
    pub site: String,
    #[serde(default)]
    pub show: crate::look::Show,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Ask {
    Hello {
        version: u32,
        #[serde(default)]
        level: u32,
        id_token: String,
        access_token: String,
        /// Casuale, uguale per agente e finestra dello stesso computer.
        device: String,
        kind: Kind,
        /// Come si chiama il computer. Il server lo unisce al nome della persona: `mario-portatile`.
        #[serde(default)]
        name: String,
        #[serde(default)]
        web: bool,
    },
    /// Cambia nome a un mio dispositivo.
    Rename {
        device: String,
        name: String,
    },
    /// Scollega un mio dispositivo: per rientrare lì serve un accesso nuovo.
    Unplug {
        device: String,
    },
    /// Chiede di trasmettere; in `only` i `tag` di chi può vedere, vuoto = tutto il team.
    /// Con `group`, a chi è in quella room.
    Share {
        title: String,
        #[serde(default)]
        only: Vec<String>,
        #[serde(default)]
        group: Option<String>,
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
    /// Una faccina che tutti vedono per qualche secondo.
    Cheer {
        share: u32,
        emoji: String,
    },
    /// Questo computer scrive i sottotitoli per tutta la chiamata, o smette.
    Captions {
        share: u32,
        on: bool,
    },
    /// Una frase appena detta; `who` è il posto di chi l'ha detta, 0 se sono io.
    Caption {
        share: u32,
        who: u32,
        text: String,
    },
    /// Quando sono occupate queste persone, in secondi dal 1970. `except`: la riunione che si sta spostando.
    Busy {
        people: Vec<String>,
        from: u64,
        to: u64,
        #[serde(default)]
        except: String,
    },
    /// Accende o spegne la webcam in una chiamata.
    Camera {
        share: u32,
        on: bool,
    },
    /// Divide una chiamata in stanze, con le persone di ognuna. Chi non c'è resta dov'è.
    Rooms {
        share: u32,
        rooms: Vec<Vec<u32>>,
    },
    /// Chiude le stanze e riporta tutti nella chiamata.
    Reunite {
        share: u32,
    },
    Board {
        share: u32,
        op: Op,
    },
    /// Un messaggio da mandare più tardi (millisecondi dal 1970).
    Later {
        id: String,
        to: String,
        body: Body,
        at: u64,
    },
    /// Non mandarlo più.
    NotLater {
        id: String,
    },
    /// Solo per gli amministratori.
    Admin {
        act: Act,
    },
    /// Cerca una persona di un'altra azienda, con l'indirizzo completo.
    Find {
        address: String,
    },
    /// Accetta di parlare con una persona di un'altra azienda, o la blocca.
    Bond {
        tag: String,
        yes: bool,
    },
    /// Collega o scollega un'altra azienda. Solo per gli amministratori.
    Deal {
        deal: Deal,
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
        #[serde(default)]
        level: u32,
        name: String,
        /// Vuota per una room: basta il codice, in `pin`.
        meeting: String,
        pin: String,
        /// Casuale: se cade la linea, chi era già stato accettato rientra subito.
        #[serde(default)]
        device: String,
    },
    /// Entra tra i membri di una room temporanea, col suo codice.
    Room {
        code: String,
    },
    /// Fa entrare un ospite che aspetta, o lo manda via.
    Admit {
        knock: u32,
        yes: bool,
    },
    /// Ferma una mia trasmissione, da qualunque dei miei dispositivi.
    End {
        share: u32,
    },
    /// Avvisa questo browser anche a pagina chiusa, o smetti.
    Push {
        push: Option<Push>,
    },
    /// La finestra è sotto gli occhi, o non lo è più: se lo è, gli altri dispositivi non suonano.
    Front {
        on: bool,
    },
    /// Fa uscire un ospite che è già dentro.
    Oust {
        person: u32,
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
    /// In due, voce e webcam senza passare dal server. Lo decide chi gestisce la room o la chiamata.
    Direct {
        share: u32,
        on: bool,
    },
    /// Per l'altro, mentre ci si cerca: il server lo passa senza leggerlo.
    Peer {
        share: u32,
        token: String,
        news: String,
    },
    /// Il collegamento diretto è caduto: riproviamo.
    Again {
        share: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Tell {
    Welcome {
        me: Person,
        team: String,
        #[serde(default)]
        level: u32,
        /// La versione dell'app che si può scaricare da questo server, se c'è.
        #[serde(default)]
        app: String,
    },
    /// `again`: basta rientrare con un accesso aggiornato.
    Error {
        message: String,
        #[serde(default)]
        again: bool,
        /// L'ho scollegato io da un altro dispositivo: l'accesso salvato qui non vale più.
        #[serde(default)]
        cut: bool,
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
        /// Chiave per gli avvisi a pagina chiusa; vuota se il server non li manda.
        #[serde(default)]
        push: String,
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
    /// Risposta ad `Admin`: com'è andata, e com'è adesso.
    Desk {
        desk: Option<Box<Desk>>,
        message: String,
        ok: bool,
    },
    /// Trovata: ora le si può scrivere.
    Found {
        tag: String,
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
    /// I miei messaggi programmati; `at` è quando partono.
    Later {
        list: Vec<Said>,
    },
    Board {
        share: u32,
        op: Op,
    },
    /// Siete in due: provate a collegarvi senza di me. `stun` come in `Msg::Meet`, `lead` chi comincia.
    Meet {
        share: u32,
        token: String,
        stun: Vec<String>,
        lead: bool,
        /// Il posto dell'altro nella chiamata.
        with: u32,
        /// Come in `Msg::Meet`.
        #[serde(default)]
        web: bool,
    },
    Peer {
        share: u32,
        token: String,
        news: String,
    },
    /// Non si è più in due, o non si può più.
    Apart {
        share: u32,
    },
    /// La chiamata chiesta è aperta e si è già dentro. Anche quando si viene spostati in una stanza.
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
    /// Gli ospiti che posso far entrare.
    Knocks {
        list: Vec<Knock>,
    },
    /// Bisogna aspettare che qualcuno accetti.
    Waiting {
        room: String,
    },
    /// Sono in questa room.
    Room {
        group: String,
    },
    /// Smetti di trasmettere: l'ho chiesto io da un'altra parte.
    Stop {
        share: u32,
    },
    /// `by` è il posto di chi l'ha mandata, che la riceve anche lui.
    Cheered {
        share: u32,
        by: u32,
        emoji: String,
    },
    Caption {
        share: u32,
        who: u32,
        text: String,
    },
    /// In ordine e senza sovrapposizioni. Non dice chi è occupato né con cosa.
    Busy {
        busy: Vec<(u64, u64)>,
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

/// Quanto è alta e quante volte al secondo si manda la webcam: in tanti, più piccola.
pub fn camera_size(people: usize) -> (u32, u32) {
    match people {
        0..=2 => (360, 15),
        3..=4 => (270, 15),
        5..=9 => (180, 12),
        _ => (144, 10),
    }
}

/// Testata di voce e webcam.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    pub seq: u16,
    pub share: u32,
    /// Lo scrive il server: nessuno può parlare a nome di altri.
    pub by: u32,
}

fn pack(kind: u8, v: Voice, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(HEADER + data.len());
    b.extend_from_slice(&[kind, 0]);
    b.extend_from_slice(&v.seq.to_le_bytes());
    b.extend_from_slice(&v.share.to_le_bytes());
    b.extend_from_slice(&v.by.to_le_bytes());
    b.extend_from_slice(data);
    b
}

fn unpack(kind: u8, max: usize, b: &[u8]) -> Result<(Voice, &[u8])> {
    if b.len() <= HEADER || b.len() > HEADER + max || b[0] != kind {
        return Err("pacchetto non valido".into());
    }
    let n = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    Ok((Voice { seq: u16::from_le_bytes([b[2], b[3]]), share: n(4), by: n(8) }, &b[HEADER..]))
}

pub fn pack_voice(v: Voice, opus: &[u8]) -> Vec<u8> {
    pack(VOICE, v, opus)
}

pub fn unpack_voice(b: &[u8]) -> Result<(Voice, &[u8])> {
    unpack(VOICE, MAX_VOICE, b)
}

/// Le dimensioni di un JPEG, senza aprirlo: da un collega arrivano solo immagini piccole.
pub fn camera_fits(jpeg: &[u8]) -> bool {
    let mut at = 2;
    while let Some(h) = jpeg.get(at..at + 9) {
        let size = u16::from_be_bytes([h[2], h[3]]) as usize;
        if h[0] != 0xff || size < 2 {
            return false;
        }
        if matches!(h[1], 0xc0..=0xc2) {
            let (high, wide) = (u16::from_be_bytes([h[5], h[6]]), u16::from_be_bytes([h[7], h[8]]));
            return (1..=1280).contains(&wide) && (1..=1280).contains(&high);
        }
        at += 2 + size;
    }
    false
}

pub fn pack_camera(v: Voice, jpeg: &[u8]) -> Vec<u8> {
    pack(CAMERA, v, jpeg)
}

pub fn unpack_camera(b: &[u8]) -> Result<(Voice, &[u8])> {
    unpack(CAMERA, MAX_CAMERA, b)
}

/// Il colore di una persona, per puntatori e disegni.
pub fn ink(person: u32) -> [u8; 4] {
    const ALL: [[u8; 4]; 6] = [
        [255, 120, 80, 255],
        [90, 190, 255, 255],
        [120, 220, 120, 255],
        [240, 190, 60, 255],
        [210, 140, 255, 255],
        [255, 130, 190, 255],
    ];
    ALL[person as usize % ALL.len()]
}
/// Collegati direttamente, il primo byte di "ti sento da tanti millisecondi": gli altri valori sono voce e webcam.
pub const HELLO: u8 = 0;

/// Quello che app e browser si dicono quando sono collegati con WebRTC.
pub mod rtc {
    use serde::{Deserialize, Serialize};

    /// La testa di un file, prima del contenuto.
    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub struct Parcel {
        /// Il messaggio a cui è allegato.
        pub id: String,
        pub name: String,
        pub size: u64,
    }

    /// I canali: voce e battiti, webcam, schermo, file.
    pub const SMALL: u16 = 0;
    pub const PICTURE: u16 = 1;
    pub const SCREEN: u16 = 2;
    pub const FILE: u16 = 3;
    /// Un'immagine più vecchia di così, in millisecondi, non serve più.
    pub const PICTURE_LIFE: u16 = 300;
    /// Schermo e file vanno a pezzi: i browser non accettano messaggi grandi.
    pub const PIECE: usize = 16 * 1024;
    /// Il primo byte di un battito, seguito dall'ora di chi lo manda; la risposta la ripete.
    pub const PING_ASK: u8 = 255;
    pub const PING_ANSWER: u8 = 254;
    /// Per i file, in testo: comincia il numero, ne ho avuti tanti byte, preso, non preso.
    pub const START: &str = "file";
    pub const MORE: &str = "ancora";
    pub const YES: &str = "si";
    pub const NO: &str = "no";
    /// Quanto se ne può mandare prima di sapere che di là è arrivato.
    pub const AHEAD: u64 = 4 << 20;
}

/// Quali pacchetti sono già arrivati: con due strade aperte la stessa voce può arrivare due volte.
#[derive(Clone, Copy, Default)]
pub struct Seen {
    top: u16,
    bits: u64,
}

impl Seen {
    /// Vero se è la prima volta che si vede.
    pub fn first(&mut self, seq: u16) -> bool {
        let ahead = seq.wrapping_sub(self.top) as i16;
        if self.bits == 0 || ahead >= 64 || ahead <= -64 {
            // Il primo, oppure l'altro ha ricominciato da capo.
            (self.top, self.bits) = (seq, 1);
            return true;
        }
        if ahead > 0 {
            (self.top, self.bits) = (seq, self.bits << ahead | 1);
            return true;
        }
        let bit = 1 << -ahead;
        let new = self.bits & bit == 0;
        self.bits |= bit;
        new
    }

    /// Più nuovo di tutti gli altri: per le immagini, quelle vecchie non servono più.
    pub fn newest(&mut self, seq: u16) -> bool {
        let old = (seq.wrapping_sub(self.top) as i16) < 0;
        self.first(seq) && (self.top == seq || !old)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogni_pacchetto_una_volta_sola() {
        let mut s = Seen::default();
        let got: Vec<bool> = [65534, 65535, 65535, 1, 0, 0, 65534, 2].into_iter().map(|n| s.first(n)).collect();
        assert_eq!(got, [true, true, false, true, true, false, false, true]);
        // Chi riapre l'app ricomincia da zero.
        assert!(s.first(500) && s.first(0) && !s.first(0));
        let mut s = Seen::default();
        assert!(s.newest(10) && s.newest(12) && !s.newest(11) && !s.newest(12));
    }
}
