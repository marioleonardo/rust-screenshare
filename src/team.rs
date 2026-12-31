//! Collegamento al team: presenza, avvisi, voce, richieste. Uno per processo.

use crate::camera::{Camera, Feed};
use crate::chat::{self, Book, Content, Known};
use crate::login::{self, Failure, Tokens};
use crate::pair::{self, Event, Line, Meet, Pair};
use crate::recording::{Live, Names, Packet, Source, Tap};
use crate::voice::{self, Tuning, Voice};
use crate::Notify;
use futures_util::{SinkExt, StreamExt};
use relay::tokio_tungstenite::tungstenite::Message;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::time::timeout;
use video::admin::Desk;
use video::board::{Board, Op};
use video::chat::*;
use video::look::{About, Note};
use video::proto::Shape;
use video::team::*;

/// Il server si fa sentire ogni 50 secondi.
const SILENCE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Connecting,
    Online,
    Offline(String),
    /// L'accesso è scaduto o revocato.
    Login,
    Denied(String),
    /// Questo dispositivo è stato scollegato da un altro mio dispositivo.
    Cut(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wants {
    /// Vogliono che parli io.
    Voice,
    /// Vogliono usare il mio mouse e la mia tastiera.
    Control,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub share: u32,
    pub by: Person,
    pub wants: Wants,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Granted {
    pub share: u32,
    pub room: String,
    pub pin: String,
    pub key: String,
}

#[derive(Clone, Default)]
pub struct State {
    pub phase: Phase,
    pub me: Option<Person>,
    pub team: String,
    /// Cosa sa fare il server, e la versione dell'app che offre.
    pub level: u32,
    pub app: String,
    pub people: Vec<Person>,
    pub shares: Vec<Share>,
    /// Vero dopo il primo elenco: prima, "nessuno trasmette" non vuol dire nulla.
    pub listed: bool,
    pub requests: Vec<Request>,
    pub pointers: HashMap<(u32, u32), ([f32; 2], Instant)>,
    /// Chi si è sentito da poco.
    pub talking: HashMap<(u32, u32), Instant>,
    pub granted: Option<Granted>,
    pub refused: Option<String>,
    /// PIN dei link aperti a tutti, per trasmissione.
    pub links: HashMap<u32, String>,
    /// Un'altra finestra è aperta su questo computer (solo per l'agente).
    pub window: bool,
    /// Trasmissione per cui il microfono è aperto.
    pub mic: Option<u32>,
    pub contacts: Vec<Contact>,
    pub meetings: Vec<Meeting>,
    pub calls: Vec<Call>,
    /// La chiamata in cui sono.
    pub call: Option<u32>,
    /// Chiamata in cui si vede la mia webcam.
    pub cam: Option<u32>,
    /// La lavagna, e di che chiamata è: può arrivare poco prima dello spostamento in una stanza.
    pub board: (u32, Arc<Board>),
    /// I miei messaggi programmati.
    pub later: Vec<Said>,
    /// Vocali che si stanno trascrivendo.
    pub writing: HashSet<String>,
    /// La posta è aperta: PIN per i file, peso massimo, inviti per posta.
    pub post: Option<(String, u64, bool)>,
    /// Regole, gruppi, preferenze e chiavi.
    pub office: Office,
    /// Chi sta scrivendo adesso, per conversazione.
    pub typing: HashMap<String, (Contact, Instant)>,
    /// Conversazioni di cui il server ha altri messaggi più vecchi.
    pub more: HashMap<String, bool>,
    /// Qualcosa non è andato, da far sapere.
    pub notice: Option<String>,
    /// Novità da notificare: titolo e testo.
    pub notes: Vec<Note>,
    /// Il server sa che questa finestra è davanti.
    pub front: bool,
    /// Le faccine appena mandate, per chiamata e posto.
    pub cheers: HashMap<(u32, u32), (String, Instant)>,
    /// Gli ultimi sottotitoli della chiamata: chi parla, cosa dice, quando è arrivato.
    pub captions: Vec<(u32, String, Instant)>,
    /// Quando sono occupate le persone che ho chiesto.
    pub busy: Option<Vec<(u64, u64)>>,
    /// Com'è andata con l'ultima riunione salvata.
    pub planned: Option<(String, bool)>,
    /// La pagina di chi amministra, e com'è andata l'ultima richiesta.
    pub desk: Option<Desk>,
    pub ruled: Option<(String, bool)>,
    /// Ospiti che aspettano alla porta delle room di cui mi occupo.
    pub knocks: Vec<Knock>,
    /// La room in cui si è appena entrati.
    pub entered: Option<String>,
    /// La persona di un'altra azienda appena trovata.
    pub found: Option<String>,
    /// Trasmissione da fermare: l'ho chiesto dall'icona o da un altro dispositivo.
    pub stop: Option<u32>,
}

impl State {
    fn caption(&mut self, who: u32, text: String) {
        // I vecchi si tengono: chi guarda decide per quanto mostrarli.
        self.captions.push((who, text, Instant::now()));
        let extra = self.captions.len().saturating_sub(3);
        self.captions.drain(..extra);
    }

    /// In due e senza server: quello che si dice non deve passare di lì.
    pub fn private(&self) -> bool {
        self.in_call().is_some_and(|c| c.direct && c.people.len() == 2)
    }

    /// La faccina di questo posto, se è appena arrivata.
    pub fn cheer(&self, share: u32, seat: u32) -> Option<&str> {
        let fresh = |c: &&(String, Instant)| c.1.elapsed() < Duration::from_millis(CHEER_MS);
        self.cheers.get(&(share, seat)).filter(fresh).map(|c| c.0.as_str())
    }

    pub fn name(&self, person: u32) -> &str {
        // Può essere il posto di un secondo dispositivo.
        let guest = self.shares.iter().flat_map(|s| &s.guests).find(|g| g.seat() == person).map(|g| g.person);
        let person = guest.unwrap_or(person);
        let known = self.people.iter().chain(self.shares.iter().map(|s| &s.by)).find(|p| p.id == person);
        let same = |p: &&video::chat::Caller| p.person == person || p.seat() == person;
        let caller = || self.calls.iter().flat_map(|c| &c.people).find(same).map(|p| p.name.as_str());
        known.map(|p| p.name.as_str()).or_else(caller).unwrap_or("Qualcuno")
    }

    /// Un altro mio dispositivo è già in questa chiamata: qui si entra muti, per non fischiare.
    pub fn twin(&self, call: u32) -> Option<&video::chat::Caller> {
        let me = self.me.as_ref()?.id;
        self.calls.iter().find(|c| c.id == call)?.people.iter().find(|p| p.person == me && !p.is_me(me))
    }

    /// Il nome di una conversazione: gruppo, persona o tutto il team.
    pub fn title(&self, with: &str) -> Option<String> {
        if with == EVERYONE {
            return Some("Tutto il team".into());
        }
        let group = self.office.groups.iter().find(|g| g.id == with).map(|g| g.name.clone());
        group
            .or_else(|| self.contacts.iter().find(|c| c.tag == with).map(|c| c.name.clone()))
            .or_else(|| self.office.outsider(with).map(|o| o.name.clone()))
    }

    pub fn card(&self, tag: &str) -> Option<&Card> {
        self.office.card(tag)
    }

    /// È collegata, qui o nella sua azienda.
    pub fn here(&self, tag: &str) -> bool {
        self.people.iter().any(|p| p.tag == tag) || self.office.outsider(tag).is_some_and(|o| o.online)
    }

    pub fn in_call(&self) -> Option<&Call> {
        self.calls.iter().find(|c| Some(c.id) == self.call)
    }

    pub fn share(&self, id: u32) -> Option<&Share> {
        self.shares.iter().find(|s| s.id == id)
    }
}

enum Cmd {
    Ask(Ask),
    Voice(Vec<u8>),
    /// C'è un'immagine della webcam da mandare.
    Camera,
    /// File da caricare, poi il messaggio: conversazione, id, percorso.
    Upload(String, String, PathBuf),
    /// Allegato da scaricare: conversazione, id, file, chiave, dove metterlo.
    Fetch(String, String, String, Option<String>, PathBuf),
}

/// Quello che gli altri fanno sulla mia trasmissione. Arriva dal thread di rete, così funziona
/// anche con la finestra ridotta a icona.
pub enum Remote {
    Shape(Shape),
    /// Chi, e cosa.
    Input(u32, Input),
}

type Handler = Box<dyn FnMut(Remote) + Send>;

/// L'ultima immagine arrivata da una webcam, in JPEG: si apre solo se si guarda.
#[derive(Clone)]
pub struct Shot {
    pub jpeg: Arc<Vec<u8>>,
    pub seq: u16,
    at: Instant,
}

struct Shared {
    handler: Mutex<Option<(u32, Handler)>>,
    /// Trasmissione e persone a cui ho concesso io il controllo: non basta che lo dica il server.
    allowed: Mutex<Vec<(u32, u32)>>,
    state: Mutex<State>,
    /// Trasmissioni seguite: dopo una caduta ci si rientra.
    joined: Mutex<HashSet<u32>>,
    /// Quelle di cui si vuole sentire la voce.
    muted: Mutex<HashSet<u32>>,
    voice: Mutex<Option<Voice>>,
    cam: Mutex<Option<Feed>>,
    /// Immagine da mandare. Se la rete è lenta resta solo l'ultima.
    outgoing: Mutex<Option<Vec<u8>>>,
    shots: Mutex<HashMap<(u32, u32), Shot>>,
    /// La strada diretta con l'altro della chiamata, se si è in due.
    pair: Mutex<Option<Pair>>,
    /// Pacchetti già arrivati, di voce e di webcam: trasmissione, persona, webcam.
    seen: Mutex<HashMap<(u32, u32, bool), Seen>>,
    tuning: Mutex<Tuning>,
    book: Mutex<Option<Book>>,
    /// Chiamate già annunciate.
    rung: Mutex<HashSet<u32>>,
    server: String,
    kind: Kind,
    tap: Tap,
    /// Come `tap`, per i sottotitoli.
    live: Tap,
    /// Chiamata per cui questo computer scrive i sottotitoli.
    captions: Mutex<Option<u32>>,
    recording: Mutex<Option<u32>>,
    stop: AtomicBool,
    notify: Notify,
}

impl Shared {
    /// Non si è più in questa chiamata: via tutto quello che si apriva per lei.
    fn quit(&self, s: &mut State, share: u32) {
        self.joined.lock().unwrap().remove(&share);
        self.tap.close(share);
        self.live.close(share);
        self.captions.lock().unwrap().take_if(|c| *c == share);
        s.captions.clear();
        let voice = self.voice.lock().unwrap();
        if s.mic == Some(share) {
            s.mic = None;
            voice.iter().for_each(|v| v.mic(false));
        }
        voice.iter().for_each(|v| v.forget(share));
        if s.cam == Some(share) {
            s.cam = None;
            *self.cam.lock().unwrap() = None;
        }
        self.shots.lock().unwrap().retain(|k, _| k.0 != share);
        self.seen.lock().unwrap().retain(|k, _| k.0 != share);
        self.pair.lock().unwrap().take_if(|p| p.share == share);
        s.call = s.call.filter(|c| *c != share);
        if s.board.0 == share {
            s.board = Default::default();
        }
    }

    /// La strada diretta di questa chiamata, se c'è.
    fn line(&self, share: u32) -> Option<Arc<Line>> {
        self.pair.lock().unwrap().as_ref().filter(|p| p.share == share)?.line()
    }

    /// La strada diretta verso la persona di questa chat, se in chiamata c'è solo lei.
    fn line_to(&self, tag: &str) -> Option<Arc<Line>> {
        let (share, with) = self.pair.lock().unwrap().as_ref().map(|p| (p.share, p.with))?;
        let s = self.state.lock().unwrap();
        let person = s.people.iter().find(|p| p.tag == tag)?.id;
        let c = s.calls.iter().find(|c| c.id == share)?;
        let there = c.people.iter().any(|p| p.seat() == with && p.person == person);
        drop(s);
        self.line(share).filter(|l| there && l.good())
    }

    fn update<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let r = f(&mut self.state.lock().unwrap());
        (self.notify)();
        r
    }
}

/// L'indirizzo è quello del proprio server, che fa da tramite.
fn away(server: &str) -> bool {
    server.contains("/away/")
}

pub struct Lobby {
    shared: Arc<Shared>,
    tx: UnboundedSender<Cmd>,
    thread: Option<JoinHandle<()>>,
    pub server: String,
}

impl Lobby {
    pub fn start(server: String, device: String, kind: Kind, notify: Notify) -> Lobby {
        let shared = Arc::new(Shared {
            handler: Mutex::default(),
            allowed: Mutex::default(),
            state: Mutex::default(),
            joined: Mutex::default(),
            muted: Mutex::default(),
            voice: Mutex::default(),
            cam: Mutex::default(),
            outgoing: Mutex::default(),
            shots: Mutex::default(),
            pair: Mutex::default(),
            seen: Mutex::default(),
            tuning: Mutex::default(),
            book: Mutex::default(),
            rung: Mutex::default(),
            server: server.clone(),
            kind,
            tap: Tap::default(),
            live: Tap::default(),
            captions: Mutex::default(),
            recording: Mutex::default(),
            stop: AtomicBool::new(false),
            notify,
        });
        let (tx, rx) = unbounded_channel();
        let (s, address) = (shared.clone(), server.clone());
        let thread = std::thread::spawn(move || {
            match tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(2).build() {
                Ok(rt) => {
                    early(&s);
                    rt.block_on(network(&s, &address, &device, kind, rx))
                }
                Err(e) => s.update(|s| s.phase = Phase::Offline(e.to_string())),
            }
        });
        Lobby { shared, tx, thread: Some(thread), server }
    }

    /// Una chiamata di un'altra azienda: finisce con lei.
    pub fn away(&self) -> bool {
        away(&self.server)
    }

    pub fn state(&self) -> State {
        self.shared.state.lock().unwrap().clone()
    }

    pub fn ask(&self, a: Ask) {
        let _ = self.tx.send(Cmd::Ask(a));
    }

    /// Dice al server se la finestra è sotto gli occhi: se lo è, il telefono non suona.
    pub fn front(&self, on: bool) {
        self.shared.update(|s| s.front = on);
        self.ask(Ask::Front { on });
    }

    /// Prima di una nuova richiesta da amministratore: la risposta di prima non vale più.
    pub fn forget_ruled(&self) {
        self.shared.update(|s| s.ruled = None);
    }

    /// Per farsi ridisegnare da un altro thread.
    pub fn notify(&self) -> Notify {
        self.shared.notify.clone()
    }

    /// Per chiedere da un altro thread.
    pub fn asker(&self) -> impl Fn(Ask) + Send + 'static {
        let tx = self.tx.clone();
        move |a| drop(tx.send(Cmd::Ask(a)))
    }

    pub fn join(&self, share: u32, listen: bool) {
        self.shared.joined.lock().unwrap().insert(share);
        self.listen(share, listen);
        self.ask(Ask::Join { share });
    }

    pub fn leave(&self, share: u32) {
        if self.shared.state.lock().unwrap().mic == Some(share) {
            self.mic(None);
        }
        self.shared.quit(&mut self.shared.state.lock().unwrap(), share);
        self.ask(Ask::Leave { share });
    }

    /// Chiama qualcuno, tutto il team o una riunione. Il microfono si apre a parte.
    pub fn call(&self, title: String, only: Vec<String>, meeting: Option<String>) {
        self.ask(Ask::Call { title, only, meeting });
    }

    pub fn enter(&self, call: u32) {
        self.hang_up();
        let alone = self.shared.state.lock().unwrap().twin(call).is_none();
        self.shared.update(|s| s.call = Some(call));
        self.join(call, alone);
    }

    pub fn hang_up(&self) {
        let old = self.shared.state.lock().unwrap().call;
        if let Some(c) = old {
            self.leave(c);
        }
        (self.shared.notify)();
    }

    /// Accende la webcam nella chiamata in cui sono, o la spegne. Solo su un gesto di chi usa il computer.
    pub fn camera(&self, id: Option<&str>) {
        let mut s = self.shared.state.lock().unwrap();
        if let Some(share) = s.cam.take() {
            *self.shared.cam.lock().unwrap() = None;
            self.ask(Ask::Camera { share, on: false });
        }
        if let (Some(id), Some(share)) = (id, s.call) {
            let (weak, tx) = (Arc::downgrade(&self.shared), self.tx.clone());
            let people = Arc::downgrade(&self.shared);
            let size = move || {
                let n = people.upgrade().and_then(|s| Some(s.state.lock().unwrap().in_call()?.people.len()));
                camera_size(n.unwrap_or(2))
            };
            let mut seq = 0u16;
            let send = move |jpeg: Vec<u8>| {
                let Some(s) = weak.upgrade() else { return };
                seq = seq.wrapping_add(1);
                let b = pack_camera(video::team::Voice { seq, share, by: 0 }, &jpeg);
                if s.line(share).is_some_and(|l| l.picture(&b)) {
                    return (s.notify)();
                }
                if s.outgoing.lock().unwrap().replace(b).is_none() {
                    let _ = tx.send(Cmd::Camera);
                }
                (s.notify)();
            };
            *self.shared.cam.lock().unwrap() = Some(Feed::start(id, size, send));
            s.cam = Some(share);
            self.ask(Ask::Camera { share, on: true });
        }
        drop(s);
        (self.shared.notify)();
    }

    /// La mia webcam, per rivedermi.
    pub fn mirror(&self) -> Option<Arc<Camera>> {
        self.shared.cam.lock().unwrap().as_ref().map(|f| f.camera.clone())
    }

    /// L'ultima immagine della webcam di una persona, se è fresca.
    pub fn shot(&self, share: u32, person: u32) -> Option<Shot> {
        let s = self.shared.shots.lock().unwrap().get(&(share, person)).cloned();
        s.filter(|s| s.at.elapsed() < Duration::from_secs(5))
    }

    /// Un messaggio che parte più tardi. A sé stessi è un promemoria.
    pub fn say_later(&self, to: &str, body: Body, at: u64) -> Result<(), String> {
        if self.state().post.is_none() {
            return Err("non sei collegato: riprova tra poco".into());
        }
        let mine = self.state().me.is_some_and(|m| m.tag == to);
        let id = if mine { format!("{REMINDER}{}", chat::new_id()) } else { chat::new_id() };
        let body = self.book(|b| b.dress(to, &id, &body)).unwrap_or(Ok(body))?;
        self.ask(Ask::Later { id, to: to.into(), body, at });
        Ok(())
    }

    /// Con "Non disturbare" non ce ne sono.
    pub fn take_notes(&self) -> Vec<Note> {
        let mut s = self.shared.state.lock().unwrap();
        let all = std::mem::take(&mut s.notes);
        let me = s.me.as_ref().and_then(|m| s.card(&m.tag));
        if me.is_some_and(|c| c.status == Status::Quiet) {
            Vec::new()
        } else {
            all
        }
    }

    /// I messaggi salvati qui. None finché non ci si è collegati almeno una volta.
    pub fn book<T>(&self, f: impl FnOnce(&mut Book) -> T) -> Option<T> {
        self.shared.book.lock().unwrap().as_mut().map(f)
    }

    /// Manda qualcosa: i messaggi restano in lista anche a linea caduta, e partono appena torna.
    pub fn say(&self, to: &str, body: Body) -> Result<(), String> {
        let id = chat::new_id();
        if !body.letter() && self.state().post.is_none() {
            // Il "letto" si perde e basta: non vale la pena di inseguirlo.
            let quiet = matches!(body, Body::Seen { .. });
            return if quiet { Ok(()) } else { Err("non sei collegato: riprova tra poco".into()) };
        }
        let sent = self.book(|b| {
            let body = b.dress(to, &id, &body)?;
            let said = Said { id: id.clone(), from: b.me.clone(), to: to.into(), at: chat::now(), body: body.clone() };
            b.own(said);
            Ok::<_, String>(body)
        });
        let body = sent.unwrap_or(Err("non ti sei ancora collegato al team".into()))?;
        self.ask(Ask::Say { id, to: to.into(), body });
        Ok(())
    }

    /// Manda un messaggio vocale: i pacchetti Opus di `voice::Recorder`.
    pub fn send_voice(&self, to: &str, packets: &[Vec<u8>]) -> Result<(), String> {
        if packets.is_empty() {
            return Err("non si è sentita nessuna voce".into());
        }
        let name = format!("vocale-{}.ogg", jiff::ZonedDateTime::now().strftime("%Y-%m-%d-%H%M%S"));
        let path =
            self.book(|b| b.place_for(to, &chat::new_id(), &name)).ok_or("non ti sei ancora collegato al team")?;
        let mut o = std::fs::File::options();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let save = std::fs::create_dir_all(path.parent().unwrap())
            .and_then(|_| std::io::Write::write_all(&mut o.open(&path)?, &video::ogg::write(packets)));
        save.map_err(|e| format!("il messaggio non si salva: {e}"))?;
        self.send(to, path, Some(name), Some(video::ogg::seconds(packets.len())))
    }

    pub fn send_file(&self, to: &str, path: PathBuf) -> Result<(), String> {
        self.send(to, path, None, None)
    }

    fn send(&self, to: &str, path: PathBuf, name: Option<String>, voice: Option<u32>) -> Result<(), String> {
        let size = std::fs::metadata(&path).map_err(|e| format!("il file non si legge: {e}"))?;
        if !size.is_file() {
            return Err("si possono mandare solo file, non cartelle".into());
        }
        let near = self.shared.line_to(to).is_some();
        let max = self.state().post.map(|p| if near { pair::MAX_FILE } else { p.1 });
        if let Some(max) = max.filter(|m| size.len() > *m) {
            return Err(format!("il file supera i {} MB", max >> 20));
        }
        let name = name.unwrap_or_else(|| chat::file_name(&path.file_name().unwrap_or_default().to_string_lossy()));
        let id = chat::new_id();
        let ready = self.book(|b| {
            let body = Body::File { name, size: size.len(), file: String::new(), key: None, voice };
            b.dress(to, &id, &body)?;
            b.own(Said { id: id.clone(), from: b.me.clone(), to: to.into(), at: chat::now(), body });
            b.saved(to, &id, path.clone());
            Ok::<_, String>(())
        });
        ready.unwrap_or(Err("non ti sei ancora collegato al team".into()))?;
        let _ = self.tx.send(Cmd::Upload(to.into(), id, path));
        Ok(())
    }

    /// Mette per iscritto un messaggio vocale, su questo computer.
    pub fn transcribe(&self, with: &str, id: &str, model: PathBuf, language: String) {
        let path = |b: &mut Book| match &b.thread(with)?.find(id)?.content {
            Content::File { path: Some(p), .. } => Some(p.clone()),
            _ => None,
        };
        let Some(path) = self.book(path).flatten() else { return };
        self.shared.update(|s| _ = s.writing.insert(id.into()));
        let (shared, with, id) = (self.shared.clone(), with.to_string(), id.to_string());
        std::thread::spawn(move || {
            let run = || {
                let packets = video::ogg::read(&std::fs::read(path).map_err(|e| e.to_string())?)?;
                crate::speech::note(&packets, &model, &language).map_err(Into::into)
            };
            let r: Result<String, Box<dyn std::error::Error + Send + Sync>> = run();
            if let (Ok(t), Some(b)) = (&r, shared.book.lock().unwrap().as_mut()) {
                let t = if t.is_empty() { "(non si capisce nessuna parola)" } else { t };
                b.heard(&with, &id, t.into());
            }
            shared.update(|s| {
                s.writing.remove(&id);
                s.notice = r.err().map(|e| format!("Trascrizione non riuscita: {e}")).or(s.notice.take());
            });
        });
    }

    /// Rimanda un messaggio che non è partito.
    pub fn retry(&self, to: &str, id: &str) -> Result<(), String> {
        let m = self.book(|b| b.pending(false).into_iter().find(|(w, m)| w == to && m.id == id)).flatten();
        let Some((_, m)) = m else { return Ok(()) };
        if let Content::File { path: Some(p), .. } = m.content {
            let _ = self.tx.send(Cmd::Upload(to.into(), id.into(), p));
        } else if let Some(body) = chat::again(&m) {
            let body = self.book(|b| b.dress(to, id, &body)).unwrap_or(Ok(body))?;
            self.ask(Ask::Say { id: id.into(), to: to.into(), body });
        }
        Ok(())
    }

    /// Una conversazione è sotto gli occhi: chi ha scritto lo viene a sapere, e gli altri miei computer pure.
    pub fn read(&self, with: &str) {
        let read = self.book(|b| {
            let at = b.thread(with).and_then(|t| t.to_read()).map(|r| r.1);
            at.map(|at| (b.read(with), at))
        });
        let Some((ids, at)) = read.flatten() else { return };
        self.ask(Ask::Read { with: with.into(), at });
        if !ids.is_empty() {
            let _ = self.say(with, Body::Seen { ids, read: true });
        }
    }

    /// Chiede al server i messaggi prima dei più vecchi che si hanno qui.
    pub fn older(&self, with: &str) {
        let first = self.book(|b| b.thread(with).and_then(|t| t.messages.first().map(|m| m.at))).flatten();
        self.ask(Ask::Past { with: with.into(), before: first.unwrap_or(u64::MAX) });
    }

    /// Gli ultimi messaggi conservati, per chi arriva da un altro computer.
    pub fn latest(&self, with: &str) {
        self.shared.state.lock().unwrap().more.insert(with.into(), false);
        self.ask(Ask::Past { with: with.into(), before: u64::MAX });
    }

    /// Cambia le proprie preferenze, qui e sul server.
    pub fn prefer(&self, f: impl FnOnce(&mut Wishes)) {
        let Some(wishes) = self.book(|b| b.choose(f)) else { return };
        self.shared.update(|s| s.office.mine = wishes.clone());
        self.ask(Ask::Prefer { wishes });
    }

    /// Prende un allegato conservato sul server.
    pub fn fetch(&self, with: &str, id: &str) {
        let find = |b: &mut Book| match &b.thread(with)?.find(id)?.content {
            Content::File { name, file, key, .. } => Some((b.place_for(with, id, name), file.clone(), key.clone())),
            _ => None,
        };
        let Some((path, file, key)) = self.book(find).flatten() else { return };
        let _ = self.tx.send(Cmd::Fetch(with.into(), id.into(), file, key, path));
    }

    pub fn tune(&self, t: Tuning) {
        if let Some(v) = &*self.shared.voice.lock().unwrap() {
            v.tune(t.clone());
        }
        *self.shared.tuning.lock().unwrap() = t;
    }

    pub fn listen(&self, share: u32, on: bool) {
        let mut m = self.shared.muted.lock().unwrap();
        if on {
            m.remove(&share);
        } else {
            m.insert(share);
        }
    }

    /// Le voci di una trasmissione, anche quelle che non si stanno ascoltando, più la mia.
    pub fn tap(&self, share: u32, to: std::sync::mpsc::Sender<Packet>) {
        self.shared.tap.open(share, to);
    }

    /// Dice a tutti che si sta registrando, o che si è smesso.
    pub fn recording(&self, share: Option<u32>) {
        let old = std::mem::replace(&mut *self.shared.recording.lock().unwrap(), share);
        if let Some(share) = old.filter(|o| Some(*o) != share) {
            self.shared.tap.close(share);
            self.ask(Ask::Recording { share, on: false });
        }
        if let Some(share) = share {
            self.ask(Ask::Recording { share, on: true });
        }
    }

    /// Scrive i sottotitoli di una chiamata, per me e per gli altri, finché non si butta via quello che torna.
    pub fn subtitle(&self, share: u32, model: std::path::PathBuf, language: String) -> Live {
        let (weak, tx) = (Arc::downgrade(&self.shared), self.tx.clone());
        let say = move |from: Source, text: String| {
            let Some(shared) = weak.upgrade() else { return };
            let who = match from {
                Source::Person(p) => p,
                _ => 0,
            };
            let private = shared.update(|s| {
                let me = s.me.as_ref().map_or(0, |m| m.id);
                let mine = s.in_call().and_then(|c| c.people.iter().find(|p| p.is_me(me))).map(|p| p.seat());
                s.caption(if who == 0 { mine.unwrap_or(0) } else { who }, text.clone());
                s.private()
            });
            if !private {
                let _ = tx.send(Cmd::Ask(Ask::Caption { share, who, text }));
            }
        };
        let (live, to) = Live::start(model, language, say, self.shared.notify.clone());
        self.shared.live.open(share, to);
        live
    }

    /// Dice agli altri che i sottotitoli li scrive questo computer, o che ha smesso.
    pub fn captions(&self, share: Option<u32>) {
        let old = std::mem::replace(&mut *self.shared.captions.lock().unwrap(), share);
        if let Some(share) = old.filter(|o| Some(*o) != share) {
            self.ask(Ask::Captions { share, on: false });
        }
        if let Some(share) = share.filter(|s| Some(*s) != old) {
            self.ask(Ask::Captions { share, on: true });
        }
    }

    /// Per dare un nome a chi parla, da un altro thread.
    pub fn names(&self) -> Names {
        let shared = Arc::downgrade(&self.shared);
        Box::new(move |p| shared.upgrade().map_or("Qualcuno".into(), |s| s.state.lock().unwrap().name(p).to_string()))
    }

    /// Questo schermo o questa chiamata sono di questo server.
    pub fn has(&self, share: u32) -> bool {
        let s = self.shared.state.lock().unwrap();
        s.share(share).is_some() || s.calls.iter().any(|c| c.id == share)
    }

    pub fn calling(&self) -> bool {
        self.shared.state.lock().unwrap().call.is_some()
    }

    /// In questa chiamata si è collegati direttamente: che strada fa e quanto ci mette.
    pub fn near(&self, share: u32) -> Option<(&'static str, Duration)> {
        self.shared.pair.lock().unwrap().as_ref().filter(|p| p.share == share)?.near()
    }

    pub fn listening(&self, share: u32) -> bool {
        !self.shared.muted.lock().unwrap().contains(&share)
    }

    /// Apre il microfono verso una trasmissione, o lo chiude. Va chiamata solo su un gesto
    /// di chi usa il computer: nessun messaggio dalla rete arriva fin qui.
    pub fn mic(&self, share: Option<u32>) {
        let old = std::mem::replace(&mut self.shared.state.lock().unwrap().mic, share);
        if old == share {
            return;
        }
        if let Some(o) = old {
            self.voice(|v| v.mic(false));
            self.ask(Ask::Mic { share: o, on: false });
        }
        if let Some(s) = share {
            self.ask(Ask::Mic { share: s, on: true });
            self.voice(|v| v.mic(true));
        }
        (self.shared.notify)();
    }

    /// Lascia usare mouse e tastiera a una persona, o glieli toglie. Possono averli in più di uno.
    pub fn let_control(&self, share: u32, person: u32, on: bool) {
        let mut allowed = self.shared.allowed.lock().unwrap();
        allowed.retain(|a| *a != (share, person));
        if on {
            allowed.push((share, person));
        }
        self.ask(Ask::LetControl { share, people: people(&allowed, share) });
    }

    /// Vero finché questa persona può comandare questa trasmissione. Si controlla prima di ogni gesto.
    pub fn control_open(&self, share: u32) -> impl Fn(u32) -> bool + Send + Clone + 'static {
        let shared = Arc::downgrade(&self.shared);
        move |person| {
            shared.upgrade().is_some_and(|s| {
                let given = s.allowed.lock().unwrap().contains(&(share, person));
                given && s.state.lock().unwrap().phase == Phase::Online
            })
        }
    }

    /// Chi riceve disegni e comandi per la mia trasmissione.
    pub fn handle(&self, share: Option<(u32, Handler)>) {
        self.shared.allowed.lock().unwrap().clear();
        *self.shared.handler.lock().unwrap() = share;
    }

    pub fn voice_status(&self) -> voice::Status {
        self.shared.voice.lock().unwrap().as_ref().map(Voice::status).unwrap_or_default()
    }

    fn voice(&self, f: impl FnOnce(&Voice)) {
        with_voice(&self.shared, &self.tx, f)
    }

    /// Toglie una richiesta dopo la risposta.
    pub fn answered(&self, r: &Request) {
        self.shared.update(|s| s.requests.retain(|x| x != r));
    }

    /// Permessi e rifiuti si leggono una volta sola.
    pub fn take<T: Default>(&self, f: impl FnOnce(&mut State) -> &mut T) -> T {
        std::mem::take(f(&mut self.shared.state.lock().unwrap()))
    }
}

impl Drop for Lobby {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // Sveglia il thread, che altrimenti dorme.
        let _ = self.tx.send(Cmd::Voice(Vec::new()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Il motore audio nasce alla prima voce: chi non ascolta non paga nulla.
fn with_voice(shared: &Arc<Shared>, tx: &UnboundedSender<Cmd>, f: impl FnOnce(&Voice)) {
    let mut v = shared.voice.lock().unwrap();
    let v = v.get_or_insert_with(|| {
        let (tx, weak) = (tx.clone(), Arc::downgrade(shared));
        let mut seq = 0u16;
        Voice::start(shared.tuning.lock().unwrap().clone(), move |opus| {
            let share = weak.upgrade().and_then(|s| s.state.lock().unwrap().mic);
            if let (Some(share), Some(s)) = (share, weak.upgrade()) {
                s.tap.push(share, Source::Me, seq.into(), &opus);
                s.live.push(share, Source::Me, seq.into(), &opus);
                let b = pack_voice(video::team::Voice { seq, share, by: 0 }, &opus);
                seq = seq.wrapping_add(1);
                if !s.line(share).is_some_and(|l| l.voice(&b)) {
                    let _ = tx.send(Cmd::Voice(b));
                }
            }
        })
    });
    f(v);
}

/// Le chat di questo computer si vedono subito, senza aspettare il server.
fn early(shared: &Shared) {
    let Some(k) = Known::load(&shared.server).filter(|_| shared.kind == Kind::Window) else { return };
    let who = Contact { tag: k.me.tag.clone(), name: k.me.name.clone() };
    let book = Book::open(&shared.server, who, false);
    let office = book.office.clone();
    *shared.book.lock().unwrap() = Some(book);
    shared.update(|s| (s.me, s.team, s.contacts, s.office) = (Some(k.me), k.team, k.contacts, office));
}

/// Per la prossima volta.
fn know(shared: &Shared, s: &State) {
    if let Some(me) = s.me.clone().filter(|_| shared.kind == Kind::Window) {
        Known { me, team: s.team.clone(), contacts: s.contacts.clone() }.save(&shared.server);
    }
}

async fn network(shared: &Arc<Shared>, server: &str, device: &str, kind: Kind, mut rx: UnboundedReceiver<Cmd>) {
    let mut tokens: Option<Tokens> = None;
    let mut wait = 1.0;
    // Per i pacchetti in arrivo, che possono far nascere il motore audio.
    let (back, mut own) = unbounded_channel();
    while !shared.stop.load(Relaxed) {
        let since = Instant::now();
        let end = connected(shared, server, device, kind, &mut tokens, &mut rx, &back, &mut own).await;
        if shared.stop.load(Relaxed) {
            return;
        }
        shared.update(|s| {
            let ended = matches!(end, Phase::Login | Phase::Denied(_) | Phase::Cut(_));
            if ended && s.mic.is_some() {
                if let Some(v) = &*shared.voice.lock().unwrap() {
                    v.mic(false);
                }
            }
            if ended {
                *shared.cam.lock().unwrap() = None;
            }
            let (mic, call) = (s.mic.filter(|_| !ended), s.call.filter(|_| !ended));
            let cam = s.cam.filter(|_| !ended);
            let notes = std::mem::take(&mut s.notes);
            *s = State {
                phase: end.clone(),
                mic,
                call,
                cam,
                board: std::mem::take(&mut s.board),
                notes,
                me: s.me.clone(),
                team: s.team.clone(),
                contacts: std::mem::take(&mut s.contacts),
                office: std::mem::take(&mut s.office),
                ..State::default()
            };
        });
        if let Phase::Offline(e) | Phase::Denied(e) | Phase::Cut(e) = &end {
            log::warn!("team: {e}");
        }
        if matches!(end, Phase::Login | Phase::Denied(_) | Phase::Cut(_)) {
            return;
        }
        // Un collegamento durato un po' azzera l'attesa; il caso evita che rientrino tutti insieme.
        wait = if since.elapsed() > Duration::from_secs(60) { 1.0 } else { f64::min(wait * 2.0, 60.0) };
        let until = tokio::time::Instant::now() + Duration::from_secs_f64(wait * rand::random_range(0.5..1.0));
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(until) => break,
                c = rx.recv() => if c.is_none() || shared.stop.load(Relaxed) { return },
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connected(
    shared: &Arc<Shared>,
    server: &str,
    device: &str,
    kind: Kind,
    tokens: &mut Option<Tokens>,
    rx: &mut UnboundedReceiver<Cmd>,
    back: &UnboundedSender<Cmd>,
    own: &mut UnboundedReceiver<Cmd>,
) -> Phase {
    let offline = Phase::Offline;
    let away = away(server);
    if !away && !tokens.as_ref().is_some_and(Tokens::fresh) {
        *tokens = match login::refresh(server).await {
            Ok(t) => Some(t),
            Err(Failure::Login) => return Phase::Login,
            Err(Failure::Retry(e)) => return offline(e),
        };
    }
    let url = match login::base(server) {
        Ok(b) => format!("ws{}/team", b.trim_start_matches("http")),
        Err(e) => return offline(e),
    };
    let mut ws = match relay::client::dial(&url, 1 << 20).await {
        Ok(ws) => ws,
        Err(e) => return offline(e),
    };
    let mut joined: Vec<Message> = match tokens.clone().filter(|_| !away) {
        Some(t) => {
            let hello = Ask::Hello {
                version: TEAM_VERSION,
                level: LEVEL,
                id_token: t.id,
                access_token: t.access,
                device: device.into(),
                kind,
                name: login::computer(),
                web: false,
            };
            vec![Message::text(json(&hello)), Message::text(json(&Ask::Inbox { keeps: true }))]
        }
        // Chi sono lo dice il mio server.
        None => {
            let (name, meeting, pin) = Default::default();
            let hello = Ask::Guest { version: TEAM_VERSION, level: LEVEL, name, meeting, pin, device: device.into() };
            vec![Message::text(json(&hello))]
        }
    };
    let (all, mic) = (shared.joined.lock().unwrap().clone(), shared.state.lock().unwrap().mic);
    joined.extend(all.iter().map(|s| Message::text(json(&Ask::Join { share: *s }))));
    joined.extend(mic.map(|share| Message::text(json(&Ask::Mic { share, on: true }))));
    let cam = shared.state.lock().unwrap().cam;
    joined.extend(cam.map(|share| Message::text(json(&Ask::Camera { share, on: true }))));
    // Rimasta a metà prima della caduta: senza toglierla non se ne manderebbero altre.
    *shared.outgoing.lock().unwrap() = None;
    let recording = *shared.recording.lock().unwrap();
    joined.extend(recording.map(|share| Message::text(json(&Ask::Recording { share, on: true }))));
    let captions = *shared.captions.lock().unwrap();
    joined.extend(captions.map(|share| Message::text(json(&Ask::Captions { share, on: true }))));
    // Quello che ho deciso a linea caduta vale più di quello che ricorda il server.
    let mine = shared.handler.lock().unwrap().as_ref().map(|h| h.0);
    let given = |share| people(&shared.allowed.lock().unwrap(), share);
    joined.extend(mine.map(|share| Message::text(json(&Ask::LetControl { share, people: given(share) }))));
    for m in joined {
        if ws.send(m).await.is_err() {
            return offline("connessione persa".into());
        }
    }
    let mut heard = Instant::now();
    loop {
        let cmd = tokio::select! {
            m = ws.next() => {
                heard = Instant::now();
                match m {
                    Some(Ok(Message::Text(t))) => {
                        let Ok(m) = parse::<Tell>(&t) else { continue };
                        if let Tell::Error { message, again, cut } = m {
                            *tokens = None;
                            return match (cut, again) {
                                (true, _) => Phase::Cut(message),
                                (_, true) => offline(message),
                                _ => Phase::Denied(message),
                            };
                        }
                        match m {
                            Tell::Said { n, said } => received(shared, back, n, said),
                            Tell::Ready { boot, pass, max_file, mail, .. } => {
                                if shared.kind == Kind::Window {
                                    // L'agente può averci scritto mentre ci si collegava.
                                    let mut b = shared.book.lock().unwrap();
                                    *b = b.take().map(Book::again);
                                }
                                shared.update(|s| s.post = Some((pass, max_file, mail)));
                                resend(shared, back, &boot);
                            }
                            Tell::Cards { cards } => {
                                let o = Office { cards, ..shared.state.lock().unwrap().office.clone() };
                                learn(shared, back, o);
                            }
                            Tell::Office { office } => {
                                let cards = std::mem::take(&mut shared.state.lock().unwrap().office.cards);
                                learn(shared, back, Office { cards, ..*office });
                            }
                            Tell::Meet { share, token, stun, lead, with, web } => {
                                meet(shared, back, Meet { share, token, stun, lead, with, web });
                            }
                            Tell::Peer { share, token, news } => {
                                if let Some(p) = shared.pair.lock().unwrap().as_ref().filter(|p| p.share == share) {
                                    p.hear(&token, &news);
                                }
                            }
                            Tell::Apart { share } => {
                                shared.pair.lock().unwrap().take_if(|p| p.share == share);
                                (shared.notify)();
                            }
                            m => tell(shared, m),
                        }
                    }
                    Some(Ok(Message::Binary(b))) => media(shared, back, &b),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return offline("connessione persa".into()),
                    Some(Ok(_)) => {}
                }
                continue;
            }
            _ = tokio::time::sleep_until((heard + SILENCE).into()) => return offline("il server non risponde".into()),
            c = rx.recv() => c,
            c = own.recv() => c,
        };
        if shared.stop.load(Relaxed) {
            let _ = timeout(Duration::from_millis(300), ws.close(None)).await;
            return Phase::Connecting;
        }
        let m = match cmd {
            Some(Cmd::Ask(a)) => Message::text(json(&a)),
            Some(Cmd::Voice(v)) => Message::binary(v),
            Some(Cmd::Camera) => match shared.outgoing.lock().unwrap().take() {
                Some(b) => Message::binary(b),
                None => continue,
            },
            Some(Cmd::Upload(to, id, path)) => {
                tokio::spawn(send_file(shared.clone(), back.clone(), to, id, path));
                continue;
            }
            Some(Cmd::Fetch(with, id, file, key, path)) => {
                tokio::spawn(fetch(shared.clone(), with, id, file, key, path));
                continue;
            }
            None => return Phase::Connecting,
        };
        if !matches!(timeout(Duration::from_secs(5), ws.send(m)).await, Ok(Ok(()))) {
            return offline("connessione persa".into());
        }
    }
}

/// Voce e webcam degli altri, dal server o dirette.
fn media(shared: &Arc<Shared>, back: &UnboundedSender<Cmd>, b: &[u8]) {
    let first = |v: &video::team::Voice, camera| {
        let mut seen = shared.seen.lock().unwrap();
        let s = seen.entry((v.share, v.by, camera)).or_default();
        if camera {
            s.newest(v.seq)
        } else {
            s.first(v.seq)
        }
    };
    if let Ok((v, jpeg)) = unpack_camera(b) {
        if shared.state.lock().unwrap().call == Some(v.share) && first(&v, true) {
            let shot = Shot { jpeg: Arc::new(jpeg.to_vec()), seq: v.seq, at: Instant::now() };
            shared.shots.lock().unwrap().insert((v.share, v.by), shot);
            (shared.notify)();
        }
    } else if let Ok((v, opus)) = unpack_voice(b) {
        if !first(&v, false) {
            return;
        }
        shared.tap.push(v.share, Source::Person(v.by), v.seq.into(), opus);
        shared.live.push(v.share, Source::Person(v.by), v.seq.into(), opus);
        let listen =
            shared.joined.lock().unwrap().contains(&v.share) && !shared.muted.lock().unwrap().contains(&v.share);
        if listen {
            with_voice(shared, back, |s| s.play(v.share, v.by, v.seq, opus));
        }
        let new = {
            let mut s = shared.state.lock().unwrap();
            let old = s.talking.insert((v.share, v.by), Instant::now());
            old.is_none_or(|t| t.elapsed() > Duration::from_millis(400))
        };
        if new {
            (shared.notify)();
        }
    }
}

/// Il server dice che si è in due: si prova a fare a meno di lui.
fn meet(shared: &Arc<Shared>, back: &UnboundedSender<Cmd>, m: Meet) {
    if shared.state.lock().unwrap().call != Some(m.share) {
        return;
    }
    let (share, with, token) = (m.share, m.with, m.token.clone());
    let (weak, back) = (Arc::downgrade(shared), back.clone());
    let tell = move |e| {
        let Some(s) = weak.upgrade() else { return };
        match e {
            Event::Media(b) => {
                // Chi è e di che chiamata lo dice il server, non lui.
                let v = |v: video::team::Voice| video::team::Voice { share, by: with, ..v };
                match (unpack_camera(&b), unpack_voice(&b)) {
                    (Ok((c, jpeg)), _) if camera_fits(jpeg) => media(&s, &back, &pack_camera(v(c), jpeg)),
                    (_, Ok((o, opus))) => media(&s, &back, &pack_voice(v(o), opus)),
                    _ => {}
                }
            }
            Event::Say(m) => {
                let _ = back.send(Cmd::Ask(Ask::Peer { share, token: token.clone(), news: m.json() }));
            }
            Event::Again => drop(back.send(Cmd::Ask(Ask::Again { share }))),
            Event::Changed => (s.notify)(),
        }
    };
    let weak = Arc::downgrade(shared);
    let place = move |id: &str, name: &str| {
        let s = weak.upgrade()?;
        // Un ospite non manda file: arriverebbero senza un messaggio che dica di chi sono.
        let from = s.state.lock().unwrap().people.iter().find(|p| p.id == with)?.tag.clone();
        let b = s.book.lock().unwrap();
        b.as_ref().map(|b| b.place_for(&from, id, name))
    };
    // Prima si lascia andare quello vecchio.
    shared.pair.lock().unwrap().take();
    *shared.pair.lock().unwrap() = Some(Pair::start(m, &shared.server, Arc::new(place), tell));
}

fn learn(shared: &Shared, back: &UnboundedSender<Cmd>, office: Office) {
    if let Some(b) = shared.book.lock().unwrap().as_mut() {
        if let Some(a) = b.learn(office.clone()) {
            let _ = back.send(Cmd::Ask(a));
        }
    }
    shared.update(|s| s.office = office);
}

/// Il messaggio si conferma solo dopo averlo salvato, file compreso.
fn received(shared: &Arc<Shared>, back: &UnboundedSender<Cmd>, n: u64, said: Said) {
    let mut book = shared.book.lock().unwrap();
    let Some(b) = book.as_mut() else { return };
    let (mine, with) = (said.from.tag == b.me.tag, said.with(&b.me.tag).to_string());
    let new = b.add(said.clone());
    if mine && said.body.letter() {
        b.elsewhere(&with, &said.id, said.at);
    }
    let open = b.ring.unwrap(&said);
    let place = match &open {
        Ok(Body::File { name, file, key, .. }) => Some((b.place_for(&with, &said.id, name), file.clone(), key.clone())),
        _ => None,
    };
    // Un secondo messaggio con lo stesso numero non deve cambiare il file del primo.
    let same = |file: &str| {
        let m = b.thread(&with).and_then(|t| t.find(&said.id));
        m.is_some_and(|m| {
            m.from.tag == said.from.tag && matches!(&m.content, Content::File { file: f, path: None, .. } if f == file)
        })
    };
    let place = place.filter(|(_, file, _)| new || same(file));
    // È già arrivato direttamente, o è andato a un altro mio computer.
    let place = place.filter(|(path, file, _)| {
        let there = path.is_file();
        if there {
            b.saved(&with, &said.id, path.clone());
        }
        !there && !file.is_empty()
    });
    let me = b.me.tag.clone();
    let group = b.office.groups.iter().find(|g| g.id == with).map(|g| g.name.clone());
    drop(book);
    let called = matches!(&open, Ok(Body::Text { mentions, .. }) if mentions.iter().any(|m| *m == me || m == EVERYONE));
    let text = match &open {
        Ok(Body::Text { text, .. }) if called => Some(format!("Ti ha nominato: {text}")),
        Ok(Body::Text { text, .. }) => Some(text.clone()),
        Ok(Body::File { voice: Some(_), .. }) => Some("Ti ha mandato un messaggio vocale".into()),
        Ok(Body::File { name, .. }) => Some(format!("Ti ha mandato {name}")),
        Ok(b @ (Body::Poll { .. } | Body::Task { .. })) => b.brief(),
        Err(_) if said.body.letter() => Some("Messaggio cifrato".into()),
        _ => None,
    };
    if let (true, Some(text)) = (new && mine && said.id.starts_with(REMINDER), &text) {
        shared.update(|s| s.notes.push(Note::new("Promemoria", text.clone(), About::Letter)));
    }
    let about = if matches!(said.body, Body::Sealed(_)) { About::Sealed } else { About::Letter };
    if let Some(text) = text.filter(|_| new && !mine) {
        let title = match group {
            _ if with == EVERYONE => format!("{} al team", said.from.name),
            Some(g) => format!("{} in {g}", said.from.name),
            None => said.from.name.clone(),
        };
        shared.update(|s| {
            s.typing.remove(&with);
            if called || !s.office.mine.mute.contains(&with) {
                s.notes.push(Note::new(title, text, about));
            }
        });
        if with != EVERYONE && !is_group(&with) {
            let body = Body::Seen { ids: vec![said.id.clone()], read: false };
            let _ = back.send(Cmd::Ask(Ask::Say { id: chat::new_id(), to: with.clone(), body }));
        }
    } else {
        (shared.notify)();
    }
    let got = Cmd::Ask(Ask::Got { n });
    let Some((path, file, key)) = place else { return drop(back.send(got)) };
    let (shared, back) = (shared.clone(), back.clone());
    tokio::spawn(async move {
        for wait in [0, 5, 30, 120] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let Some((pass, ..)) = shared.state.lock().unwrap().post.clone() else { return };
            match chat::download(&shared.server, &pass, &file, &path, key.as_deref()).await {
                Ok(found) => {
                    if found.is_some() {
                        if let Some(b) = shared.book.lock().unwrap().as_mut() {
                            b.saved(&with, &said.id, path);
                        }
                    }
                    let _ = back.send(got);
                    return (shared.notify)();
                }
                Err(e) => log::warn!("file non scaricato: {e}"),
            }
        }
        // Non confermato: al prossimo collegamento ritorna.
    });
}

/// Un allegato chiesto a mano, dalla cronologia.
async fn fetch(shared: Arc<Shared>, with: String, id: String, file: String, key: Option<String>, path: PathBuf) {
    let Some((pass, ..)) = shared.state.lock().unwrap().post.clone() else { return };
    let r = chat::download(&shared.server, &pass, &file, &path, key.as_deref()).await;
    if let Ok(Some(())) = &r {
        if let Some(b) = shared.book.lock().unwrap().as_mut() {
            b.saved(&with, &id, path);
        }
    }
    shared.update(|s| match r {
        Ok(Some(())) => {}
        Ok(None) => s.notice = Some("Il file sul server non c'è più.".into()),
        Err(e) => s.notice = Some(format!("File non scaricato: {e}")),
    });
}

async fn send_file(shared: Arc<Shared>, back: UnboundedSender<Cmd>, to: String, id: String, path: PathBuf) {
    let Some((pass, ..)) = shared.state.lock().unwrap().post.clone() else { return };
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    let note = |b: &Book| match &b.thread(&to)?.find(&id)?.content {
        Content::File { name, voice, .. } => Some((name.clone(), *voice)),
        _ => None,
    };
    let known = shared.book.lock().unwrap().as_ref().and_then(note);
    let (name, voice) =
        known.unwrap_or_else(|| (chat::file_name(&path.file_name().unwrap_or_default().to_string_lossy()), None));
    if let Some(l) = shared.line_to(&to) {
        match l.file(&id, &name, &path).await {
            Ok(()) => {
                let body = Body::File { name, size, file: String::new(), key: None, voice };
                let body = shared.book.lock().unwrap().as_ref().map(|b| b.dress(&to, &id, &body));
                if let Some(Ok(body)) = body {
                    drop(back.send(Cmd::Ask(Ask::Say { id, to, body })));
                }
                return;
            }
            Err(e) => log::warn!("il file non è passato direttamente, provo dal server: {e}"),
        }
    }
    let sealed = shared.book.lock().unwrap().as_ref().is_some_and(|b| b.sealed(&to));
    let key = sealed.then(seal::new_file_key);
    let r = chat::upload(&shared.server, &pass, path, key.clone()).await.and_then(|file| {
        let book = shared.book.lock().unwrap();
        let b = book.as_ref().ok_or("non collegato")?;
        // Intanto la conversazione può essere diventata cifrata: il file in chiaro non deve partire.
        if b.sealed(&to) != sealed {
            return Err("la conversazione è cambiata: riprova".into());
        }
        b.dress(&to, &id, &Body::File { name, size, file, key, voice })
    });
    match r {
        Ok(body) => drop(back.send(Cmd::Ask(Ask::Say { id, to, body }))),
        Err(e) => {
            if let Some(b) = shared.book.lock().unwrap().as_mut() {
                b.failed(&id, e);
            }
            (shared.notify)();
        }
    }
}

fn resend(shared: &Shared, back: &UnboundedSender<Cmd>, boot: &str) {
    // L'agente non tiene le conversazioni: ci pensa la finestra.
    if shared.kind == Kind::Agent {
        return;
    }
    let mut book = shared.book.lock().unwrap();
    let Some(b) = book.as_mut() else { return };
    for (to, m) in b.pending(b.restarted(boot)) {
        let _ = back.send(match (&m.content, chat::again(&m)) {
            (Content::File { path: Some(p), .. }, _) => Cmd::Upload(to, m.id, p.clone()),
            (_, Some(body)) => match b.dress(&to, &m.id, &body) {
                Ok(body) => Cmd::Ask(Ask::Say { id: m.id, to, body }),
                Err(e) => {
                    b.failed(&m.id, e);
                    continue;
                }
            },
            _ => continue,
        });
    }
}

fn tell(shared: &Shared, m: Tell) {
    let (share, event) = match m {
        Tell::Drawn { share, shape, .. } => (share, Remote::Shape(shape)),
        Tell::Did { share, by, input } if shared.allowed.lock().unwrap().contains(&(share, by)) => {
            (share, Remote::Input(by, input))
        }
        m => return news(shared, m),
    };
    if let Some((_, f)) = shared.handler.lock().unwrap().as_mut().filter(|h| h.0 == share) {
        f(event);
    }
}

fn news(shared: &Shared, m: Tell) {
    shared.update(|s| match m {
        Tell::Welcome { me, team, level, app } => {
            let mut book = shared.book.lock().unwrap();
            if !away(&shared.server) && book.as_ref().is_none_or(|b| b.me.tag != me.tag) {
                let who = Contact { tag: me.tag.clone(), name: me.name.clone() };
                *book = Some(Book::open(&shared.server, who, shared.kind == Kind::Agent));
            }
            (s.phase, s.me, s.team) = (Phase::Online, Some(me), team);
            (s.level, s.app) = (level, app);
        }
        Tell::Contacts { contacts } => {
            s.contacts = contacts;
            know(shared, s);
        }
        Tell::Meetings { meetings } => s.meetings = meetings,
        Tell::Cheered { share, by, emoji } => {
            s.cheers.retain(|_, c| c.1.elapsed() < Duration::from_millis(CHEER_MS));
            s.cheers.insert((share, by), (emoji, Instant::now()));
        }
        Tell::Caption { share, who, text } if s.call == Some(share) => s.caption(who, text),
        Tell::Caption { .. } => {}
        Tell::Busy { busy } => s.busy = Some(busy),
        Tell::Planned { message, ok } => s.planned = Some((message, ok)),
        Tell::Sent { id, at } => {
            if let Some(b) = shared.book.lock().unwrap().as_mut() {
                b.sent(&id, at);
            }
        }
        Tell::Unsent { id, message } => {
            // Una modifica o un voto rifiutati non hanno un messaggio dove dirlo.
            let e = shared.book.lock().unwrap().as_mut().and_then(|b| b.failed(&id, message));
            s.notice = e.or(s.notice.take());
        }
        Tell::Desk { desk, message, ok } => {
            s.desk = desk.map(|d| *d).or(s.desk.take());
            s.ruled = Some((message, ok));
        }
        Tell::Notice { message } => s.notice = Some(message),
        Tell::Typing { with, by } => drop(s.typing.insert(with, (by, Instant::now()))),
        Tell::Past { with, said, more } => {
            if let Some(b) = shared.book.lock().unwrap().as_mut() {
                b.past(&with, said);
            }
            s.more.insert(with, more);
        }
        Tell::Later { list } => s.later = list,
        // Qui arrivano già gestiti.
        Tell::Meet { .. } | Tell::Peer { .. } | Tell::Apart { .. } => {}
        Tell::Knocks { list } => {
            for k in list.iter().filter(|k| !s.knocks.iter().any(|o| o.id == k.id)) {
                let text = format!("Vuole entrare in {}", s.title(&k.group).unwrap_or_default());
                s.notes.push(Note::new(format!("{} (ospite)", k.name), text, About::Event));
            }
            s.knocks = list;
        }
        Tell::Room { group } => s.entered = Some(group),
        Tell::Found { tag } => s.found = Some(tag),
        Tell::Stop { share } => s.stop = Some(share),
        Tell::Board { share, op } => {
            if matches!(op, Op::All { .. }) {
                s.board = (share, Arc::default());
            }
            if s.board.0 == share {
                Arc::make_mut(&mut s.board.1).apply(op);
            }
        }
        Tell::Called { share } => {
            // Spostati in una stanza: microfono e webcam li riapre chi vuole, sapendo chi c'è.
            let mut muted = shared.muted.lock().unwrap();
            // In una stanza si va col proprio audio com'era.
            let quiet = s.call.map_or(s.twin(share).is_some(), |c| muted.contains(&c));
            muted.remove(&share);
            muted.extend(quiet.then_some(share));
            drop(muted);
            if let Some(old) = s.call.filter(|c| *c != share) {
                shared.quit(s, old);
            }
            shared.joined.lock().unwrap().insert(share);
            s.call = Some(share);
        }
        Tell::Calls { calls } => {
            let me = s.me.as_ref().map(|m| m.id);
            let mut rung = shared.rung.lock().unwrap();
            for c in &calls {
                let inside = c.people.iter().any(|p| Some(p.person) == me);
                if rung.insert(c.id)
                    && !inside
                    && c.of.is_none()
                    && Some(c.by.id) != me
                    && (c.ring || c.meeting.is_some())
                {
                    let text = if c.ring { "Ti sta chiamando".into() } else { format!("È iniziata: {}", c.title) };
                    s.notes.push(Note::new(c.by.name.clone(), text, About::Call));
                }
            }
            rung.retain(|r| calls.iter().any(|c| c.id == *r));
            s.calls = calls;
        }
        Tell::People { people } => s.people = people,
        Tell::Shares { shares } => {
            // Quello che riguarda schermi finiti non serve più.
            let calls: Vec<u32> = s.calls.iter().map(|c| c.id).collect();
            let live = |id: u32| calls.contains(&id) || shares.iter().any(|x| x.id == id);
            if let Some(c) = s.call.filter(|c| !calls.contains(c)) {
                shared.quit(s, c);
            }
            s.requests.retain(|r| live(r.share));
            s.pointers.retain(|k, _| live(k.0));
            s.talking.retain(|k, _| live(k.0));
            s.links.retain(|k, _| live(*k));
            shared.joined.lock().unwrap().retain(|j| live(*j));
            // Chi aveva il controllo e se n'è andato deve richiederlo.
            let had = |list: &[Share], a: (u32, u32)| list.iter().any(|x| x.id == a.0 && x.control.contains(&a.1));
            shared.allowed.lock().unwrap().retain(|a| !had(&s.shares, *a) || had(&shares, *a));
            if s.mic.is_some_and(|m| !live(m)) {
                s.mic = None;
                if let Some(v) = &*shared.voice.lock().unwrap() {
                    v.mic(false);
                }
            }
            (s.shares, s.listed) = (shares, true);
        }
        Tell::Granted { share, room, pin, key } => s.granted = Some(Granted { share, room, pin, key }),
        Tell::Link { share, pin: Some(pin) } => {
            s.links.insert(share, pin);
        }
        Tell::Link { share, pin: None } => {
            s.links.remove(&share);
        }
        Tell::Refused { message } => s.refused = Some(message),
        Tell::Window { open } => s.window = open,
        Tell::VoiceAsked { share, by } => request(s, Request { share, by, wants: Wants::Voice }),
        Tell::ControlAsked { share, by } => request(s, Request { share, by, wants: Wants::Control }),
        Tell::Pointed { share, by, at } => {
            s.pointers.insert((share, by), (at, Instant::now()));
        }
        Tell::Drawn { .. }
        | Tell::Did { .. }
        | Tell::Error { .. }
        | Tell::Said { .. }
        | Tell::Cards { .. }
        | Tell::Office { .. }
        | Tell::Waiting { .. }
        | Tell::Ready { .. } => {}
    });
}

fn people(allowed: &[(u32, u32)], share: u32) -> Vec<u32> {
    allowed.iter().filter(|a| a.0 == share).map(|a| a.1).collect()
}

fn request(s: &mut State, r: Request) {
    if !s.requests.contains(&r) && s.requests.len() < 20 {
        s.requests.push(r);
    }
}
