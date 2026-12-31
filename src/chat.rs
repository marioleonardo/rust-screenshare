//! I messaggi restano qui, in file di testo dentro la cartella dell'app: una riga per ogni cosa successa.

use seal::{Ring, Standing};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{create_dir_all, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use video::chat::*;
use video::look::{About, Note};
use video::team::{Ask, Person};

pub use seal::talk::{mentions, reactions, size, Content, Line, Message, Thread, Tick, View};

const MONTH: u64 = 30 * 24 * 3600 * 1000;

pub struct Book {
    dir: PathBuf,
    pub me: Contact,
    server: String,
    threads: BTreeMap<String, Thread>,
    /// Lunghezza dei file quando sono stati letti: se cambia, ci ha scritto l'agente.
    lens: HashMap<String, u64>,
    /// Chiavi, gruppi e regole, anche a linea caduta.
    pub ring: Ring,
    pub office: Office,
    /// L'agente scrive soltanto: non tiene in memoria le conversazioni.
    light: bool,
    recent: VecDeque<String>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn new_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// Arriva dalla rete e diventa un nome di file.
fn plain(tag: &str) -> bool {
    tag.len() <= 64 && tag.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Un nome che nessun sistema interpreta come cartella o altro.
pub fn file_name(name: &str) -> String {
    let bad = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    let n: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    let n = n.trim_matches(['.', ' ']);
    // Si taglia davanti, così resta l'estensione.
    let skip = n.chars().count().saturating_sub(100);
    match n.chars().skip(skip).collect::<String>() {
        n if n.is_empty() => "file".into(),
        n => n,
    }
}

/// Aprendoli potrebbero fare qualcosa: meglio mostrare solo dove sono. Si aprono solo i tipi che si conoscono.
pub fn risky(name: &str) -> bool {
    const GOOD: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "avif", "pdf", "txt", "md", "csv", "log",
        "json", "docx", "xlsx", "pptx", "odt", "ods", "odp", "mp3", "wav", "ogg", "opus", "flac", "m4a", "aac", "mp4",
        "mov", "mkv", "webm", "avi", "zip", "7z", "rar", "gz", "tar", "ics", "vcf",
    ];
    // Lo stesso nome con cui è finito sul disco.
    let ext = Path::new(&file_name(name)).extension().map(|e| e.to_string_lossy().to_lowercase());
    ext.is_none_or(|e| !GOOD.contains(&e.as_str()))
}

/// Lo sostituisce tutto insieme, leggibile solo da chi usa il computer.
fn write(dir: &Path, name: &str, data: &[u8]) {
    let part = dir.join(format!("{name}.{}", std::process::id()));
    let save = || {
        create_dir_all(dir)?;
        let mut o = File::options();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        o.open(&part)?.write_all(data)?;
        std::fs::rename(&part, dir.join(name))
    };
    if let Err(e) = save() {
        log::error!("{name} non si salva: {e}");
    }
}

/// Chi sono e con chi parlo su questo server: le chat si vedono anche prima di collegarsi.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub me: Person,
    pub team: String,
    pub contacts: Vec<Contact>,
}

fn known_at(server: &str) -> (PathBuf, String) {
    let hash = ring::digest::digest(&ring::digest::SHA256, server.as_bytes());
    let name: String = hash.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect();
    (crate::login::folder().join("chat"), format!("{name}.json"))
}

impl Known {
    pub fn load(server: &str) -> Option<Known> {
        let (dir, name) = known_at(server);
        serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok()
    }

    pub fn save(&self, server: &str) {
        let (dir, name) = known_at(server);
        write(&dir, &name, &serde_json::to_vec(self).unwrap());
    }

    pub fn forget(server: &str) {
        let (dir, name) = known_at(server);
        let _ = std::fs::remove_file(dir.join(name));
    }
}

impl Book {
    pub fn open(server: &str, me: Contact, light: bool) -> Book {
        let hash = ring::digest::digest(&ring::digest::SHA256, format!("{server}\n{}", me.tag).as_bytes());
        let name: String = hash.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect();
        let dir = crate::login::folder().join("chat").join(name);
        let mut b = Self::at(dir, server, me, light);
        b.keys();
        if let Some(c) = crate::login::code(server, &b.me.tag) {
            b.ring.unlock(&c);
        }
        if !light {
            b.reload();
        }
        b
    }

    /// Riletto da capo. Le chiavi restano quelle: un portachiavi che non risponde non deve toglierle.
    pub fn again(self) -> Book {
        let mut b = Self::open(&self.server, self.me, false);
        if b.ring.public().is_none() && self.ring.public().is_some() {
            b.ring = self.ring;
            b.reload();
        }
        b
    }

    fn at(dir: PathBuf, server: &str, me: Contact, light: bool) -> Book {
        Book {
            dir,
            ring: Ring::new(&me.tag),
            me,
            server: server.into(),
            threads: BTreeMap::new(),
            lens: HashMap::new(),
            office: Office::default(),
            light,
            recent: VecDeque::new(),
        }
    }

    /// Quello che si stava scrivendo. Dove si scrive cifrato non si salva: resterebbe in chiaro.
    pub fn drafts(&self) -> HashMap<String, String> {
        std::fs::read(self.dir.join("bozze.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn keep_drafts(&self, all: &HashMap<String, String>) {
        let open = |slot: &str| !self.sealed(slot.split('/').next().unwrap_or(slot));
        let all: BTreeMap<_, _> = all.iter().filter(|(s, t)| !t.trim().is_empty() && open(s)).collect();
        self.keep("bozze.json", &serde_json::to_vec(&all).unwrap());
    }

    /// Legge chiavi e gruppi salvati.
    fn keys(&mut self) {
        let read = |n: &str| std::fs::read(self.dir.join(n)).ok();
        let ring = read("chiavi.json").and_then(|b| serde_json::from_slice::<Ring>(&b).ok());
        let office = read("ufficio.json").and_then(|b| serde_json::from_slice::<(Office, Vec<Card>)>(&b).ok());
        if let Some(r) = ring {
            let code = crate::login::code(&self.server, &self.me.tag);
            self.ring = r;
            code.map(|c| self.ring.unlock(&c));
        }
        if let Some((o, cards)) = office {
            self.office = Office { cards, ..o };
        }
    }

    fn reload(&mut self) {
        for f in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if let Some(t) = name.strip_suffix(".jsonl") {
                self.load(if t == "team" { EVERYONE } else { t });
            }
        }
    }

    fn keep(&self, name: &str, data: &[u8]) {
        write(&self.dir, name, data);
    }

    pub fn save_ring(&self) {
        self.keep("chiavi.json", &serde_json::to_vec(&self.ring).unwrap());
    }

    /// Quello che il server ha deciso, e le chiavi degli altri. Restituisce la mia da pubblicare.
    pub fn learn(&mut self, office: Office) -> Option<Ask> {
        if self.light {
            // Le chiavi nuove le approva chi guarda la finestra.
            self.keys();
        }
        self.office = office;
        if self.ring.learn(&self.office) && !self.light {
            self.save_ring();
        }
        if self.light {
            return None;
        }
        self.keep("ufficio.json", &serde_json::to_vec(&(&self.office, &self.office.cards)).unwrap());
        for (with, at) in self.office.read.clone() {
            if self.threads.get(&with).is_some_and(|t| t.read < at) {
                self.write(&with, Line::Read { at });
            }
        }
        if self.office.rules.seal == Rule::Off {
            return None;
        }
        match self.ring.standing(&self.office) {
            // Pronta prima che serva: chi vuole scrivere cifrato non deve aspettare nessuno.
            Standing::Missing => {
                let code = seal::new_code();
                crate::login::set_code(&self.server, &self.me.tag, Some(&code)).ok()?;
                self.ring.unlock(&code);
            }
            Standing::Unpublished => {}
            _ => return None,
        }
        Some(Ask::Key { key: self.ring.public()?, replace: false })
    }

    pub fn code(&self) -> Option<String> {
        crate::login::code(&self.server, &self.me.tag)
    }

    /// Usa qui il codice fatto su un altro computer.
    pub fn enter_code(&mut self, code: &str) -> Result<(), String> {
        let k = seal::Keys::from_code(code).ok_or("il codice non è scritto bene: controllalo")?;
        let mine = self.office.cards.iter().find(|c| c.tag == self.me.tag).map_or("", |c| &c.key);
        if !mine.is_empty() && mine != k.public() {
            return Err("questo codice non è l'ultimo che hai creato, o c'è un errore".into());
        }
        self.use_code(code)
    }

    fn use_code(&mut self, code: &str) -> Result<(), String> {
        crate::login::set_code(&self.server, &self.me.tag, Some(code))?;
        self.ring.unlock(code);
        self.reload();
        Ok(())
    }

    /// La chiave nuova di questa persona è davvero la sua: i messaggi in attesa si aprono.
    pub fn trust(&mut self, tag: &str, digits: &str) -> bool {
        let yes = self.ring.trust(tag, digits);
        if yes {
            self.save_ring();
            self.reload();
        }
        yes
    }

    /// Le proprie preferenze, da mandare al server.
    pub fn choose(&mut self, f: impl FnOnce(&mut Wishes)) -> Wishes {
        let w = self.ring.choose(&mut self.office, f);
        self.save_ring();
        w
    }

    /// Si è visto chi si è aggiunto.
    pub fn noted(&mut self, with: &str) {
        self.ring.noted(with);
        self.save_ring();
    }

    /// Si torna in chiaro, se nessuno chiede il contrario.
    pub fn relax(&mut self, with: &str) {
        if self.ring.relax(&self.office, with) {
            self.save_ring();
        }
    }

    /// Un codice nuovo al posto di quello perso. I messaggi cifrati di prima non si leggono più.
    pub fn new_code(&mut self) -> Result<Ask, String> {
        self.use_code(&seal::new_code())?;
        Ok(Ask::Key { key: self.ring.public().unwrap_or_default(), replace: true })
    }

    /// Come va mandato un messaggio: cifrato, se in questa conversazione si deve.
    pub fn dress(&self, to: &str, id: &str, body: &Body) -> Result<Body, String> {
        self.ring.dress(&self.office, self.threads.get(to), to, id, body)
    }

    pub fn sealed(&self, with: &str) -> bool {
        self.ring.must(&self.office, with)
    }

    pub fn kept(&self, with: &str) -> bool {
        self.office.kept.iter().any(|k| k == with)
    }

    fn path(&self, with: &str) -> PathBuf {
        self.dir.join(if with == EVERYONE { "team.jsonl".into() } else { format!("{with}.jsonl") })
    }

    fn load(&mut self, with: &str) {
        let Ok(f) = File::open(self.path(with)) else { return };
        self.lens.insert(with.into(), f.metadata().map_or(0, |m| m.len()));
        let mut t = Thread::default();
        for l in BufReader::new(f).lines().map_while(Result::ok) {
            // Una riga lasciata a metà da uno spegnimento non deve nascondere le altre.
            if let Ok(l) = serde_json::from_str(&l) {
                t.apply(&self.me.tag, &self.ring, l);
            }
        }
        self.threads.insert(with.into(), t);
    }

    /// Rilegge quello che nel frattempo ha scritto l'agente.
    pub fn refresh(&mut self, with: &str) {
        let len = std::fs::metadata(self.path(with)).map_or(0, |m| m.len());
        if len != self.lens.get(with).copied().unwrap_or(0) {
            self.load(with);
        }
    }

    fn write(&mut self, with: &str, l: Line) {
        let save = || {
            create_dir_all(&self.dir)?;
            let mut o = File::options();
            o.append(true).create(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut f = o.open(self.path(with))?;
            // In un colpo solo: finestra e agente possono scrivere insieme.
            f.write_all(format!("{}\n", serde_json::to_string(&l).unwrap()).as_bytes())?;
            f.metadata().map(|m| m.len())
        };
        let len = save().map_err(|e| log::error!("i messaggi non si salvano: {e}")).ok();
        if !self.light {
            if let Some(n) = len {
                self.lens.insert(with.into(), n);
            }
            self.threads.entry(with.into()).or_default().apply(&self.me.tag, &self.ring, l);
        }
    }

    pub fn threads(&self) -> &BTreeMap<String, Thread> {
        &self.threads
    }

    pub fn thread(&self, with: &str) -> Option<&Thread> {
        self.threads.get(with)
    }

    pub fn unread(&self) -> usize {
        self.threads.values().map(Thread::unread).sum()
    }

    /// Un messaggio arrivato. Falso se c'era già.
    pub fn add(&mut self, said: Said) -> bool {
        self.insert(said, true)
    }

    /// Scritto da qui.
    pub fn own(&mut self, said: Said) -> bool {
        self.insert(said, false)
    }

    fn insert(&mut self, said: Said, far: bool) -> bool {
        let with = said.with(&self.me.tag).to_string();
        if !(with == EVERYONE || plain(&with)) {
            return false;
        }
        if !self.light {
            self.refresh(&with);
        }
        let old = self.recent.contains(&said.id) || self.threads.get(&with).is_some_and(|t| t.knows(&said.id));
        if old {
            return false;
        }
        self.recent.push_back(said.id.clone());
        if self.recent.len() > 500 {
            self.recent.pop_front();
        }
        self.write(&with, Line::Said { said, far });
        true
    }

    /// Una pagina della cronologia del server.
    pub fn past(&mut self, with: &str, all: Vec<Said>) {
        for s in all {
            let (id, at, mine) = (s.id.clone(), s.at, s.from.tag == self.me.tag);
            let new = s.with(&self.me.tag) == with && self.add(s);
            if new && mine {
                self.write(with, Line::Sent { id, at });
            }
        }
    }

    /// Falso se non è un messaggio di qui.
    pub fn sent(&mut self, id: &str, at: u64) {
        if let Some(w) = self.place(id) {
            self.write(&w, Line::Sent { id: id.into(), at });
        }
    }

    /// Scritto da un altro mio computer: è già partito.
    pub fn elsewhere(&mut self, with: &str, id: &str, at: u64) {
        self.write(with, Line::Sent { id: id.into(), at });
    }

    /// Restituisce l'errore se non è di un messaggio: allora va detto altrove.
    pub fn failed(&mut self, id: &str, e: String) -> Option<String> {
        match self.threads.values_mut().find_map(|t| t.find_mut(id)) {
            Some(m) => m.error = Some(e),
            None => return Some(e),
        }
        None
    }

    pub fn saved(&mut self, with: &str, id: &str, path: PathBuf) {
        self.write(with, Line::Path { id: id.into(), path });
    }

    /// Cosa dice un messaggio vocale.
    pub fn heard(&mut self, with: &str, id: &str, text: String) {
        self.write(with, Line::Heard { id: id.into(), text });
    }

    fn place(&self, id: &str) -> Option<String> {
        self.threads.iter().find_map(|(w, t)| t.find(id).is_some().then(|| w.clone()))
    }

    /// Segna come letta una conversazione. Restituisce i messaggi di cui avvisare chi li ha scritti.
    pub fn read(&mut self, with: &str) -> Vec<String> {
        let Some((ids, at)) = self.threads.get(with).and_then(Thread::to_read) else { return Vec::new() };
        self.write(with, Line::Read { at });
        if with == EVERYONE || is_group(with) {
            Vec::new()
        } else {
            ids
        }
    }

    /// Da rimandare: quello che non è partito e, se il server è ripartito, quello che non è arrivato.
    pub fn pending(&self, restarted: bool) -> Vec<(String, Message)> {
        let old = now().saturating_sub(MONTH);
        let due = |w: &str, m: &Message| match m.tick {
            Tick::Waiting => true,
            Tick::Sent => restarted && w != EVERYONE && !is_group(w),
            _ => false,
        };
        let all = self.threads.iter().flat_map(|(w, t)| t.messages.iter().map(move |m| (w, m)));
        // Un testo in chiaro che il server dice mio non va firmato e cifrato: potrebbe averlo scritto lui.
        let known = |w: &str, m: &Message| m.sealed || !m.far && !m.edited || !self.sealed(w);
        all.filter(|(w, m)| m.mine && m.at > old && due(w, m) && known(w, m))
            .map(|(w, m)| (w.clone(), m.clone()))
            .collect()
    }

    /// Vero se il server non è più quello dell'ultima volta.
    pub fn restarted(&self, boot: &str) -> bool {
        let f = self.dir.join("server");
        let old = std::fs::read_to_string(&f).unwrap_or_default();
        if old != boot {
            let _ = create_dir_all(&self.dir).and_then(|_| std::fs::write(f, boot));
        }
        !old.is_empty() && old != boot
    }

    /// Dove mettere un file ricevuto. Il numero lo sceglie chi scrive: da solo non basta a distinguerli.
    pub fn place_for(&self, with: &str, id: &str, name: &str) -> PathBuf {
        let hash = ring::digest::digest(&ring::digest::SHA256, format!("{with}\n{id}").as_bytes());
        let id: String = hash.as_ref()[..16].iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join("file").join(format!("{id}-{}", file_name(name)))
    }

    /// Cancella una conversazione da questo computer, file compresi.
    pub fn forget(&mut self, with: &str) {
        let mine = self.dir.join("file");
        for m in self.threads.remove(with).into_iter().flat_map(|t| t.messages) {
            if let Content::File { path: Some(p), .. } = m.content {
                // Quelli mandati da qui sono dell'utente: non si toccano.
                if p.starts_with(&mine) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        let _ = std::fs::remove_file(self.path(with));
    }
}

/// Il messaggio da rimandare. I file ripassano dal caricamento.
pub fn again(m: &Message) -> Option<Body> {
    Some(match m.content.clone() {
        Content::Text(text) => {
            Body::Text { text, reply: m.reply.clone(), mentions: m.mentions.clone(), under: m.under.clone() }
        }
        Content::Poll { question, options, many } => Body::Poll { question, options, many },
        Content::Task { text, who, due } => Body::Task { text, who, due },
        _ => return None,
    })
}

/// Avvisa per tempo delle riunioni, una volta sola: cinque minuti prima e all'inizio.
pub fn remind(all: &[Meeting], told: &mut HashSet<(String, u64, bool)>) -> Vec<Note> {
    let now = now() / 1000;
    let mut out = Vec::new();
    for m in all {
        let (soon, started) = (m.start.saturating_sub(300) <= now, m.start <= now);
        if !soon || now > m.start + 120 || !told.insert((m.id.clone(), m.start, started)) {
            continue;
        }
        let text: String =
            if started { "Inizia adesso".into() } else { format!("Tra {} min", (m.start - now).div_ceil(60)) };
        out.push(Note::new(m.title.clone(), text, About::Event));
    }
    out
}

fn silence() -> PathBuf {
    crate::login::folder().join("silenzio")
}

/// "Non disturbare" vale per l'agente e per la finestra.
pub fn quiet() -> bool {
    silence().exists()
}

pub fn set_quiet(on: bool) {
    let _ = if on { std::fs::write(silence(), "") } else { std::fs::remove_file(silence()) };
}

/// Notifica del sistema. In un thread: su Linux può aspettare D-Bus.
pub fn notify(title: String, text: String) {
    if std::env::var_os("PROJ_HOME").is_some() || quiet() {
        return;
    }
    std::thread::spawn(move || {
        let short: String = text.chars().take(200).collect();
        let n = notify_rust::Notification::new().appname("Rustrovo").summary(&title).body(&short).show();
        if let Err(e) = n {
            log::warn!("notifica: {e}");
        }
    });
}

/// Una notifica che, cliccata, fa qualcosa.
pub fn offer(title: String, text: String, open: impl FnOnce() + Send + 'static) {
    if std::env::var_os("PROJ_HOME").is_some() {
        return;
    }
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.appname("Rustrovo").summary(&title).body(&text).action("default", "Guarda").action("guarda", "Guarda");
        let mut open = Some(open);
        let done = n.show().map(|h| {
            h.wait_for_action(|a| {
                if let Some(open) = open.take().filter(|_| matches!(a, "default" | "guarda")) {
                    open();
                }
            })
        });
        if let Err(e) = done {
            log::warn!("notifica: {e}");
        }
    });
}

fn http(server: &str, id: Option<&str>) -> Result<(reqwest::Client, String), String> {
    relay::client::tls();
    let c = reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).build().map_err(|e| e.to_string())?;
    let base = crate::login::base(server)?;
    Ok((c, format!("{base}/team/file{}", id.map(|i| format!("/{i}")).unwrap_or_default())))
}

/// Con `key` il server riceve solo dati cifrati.
pub async fn upload(server: &str, pass: &str, path: PathBuf, key: Option<String>) -> Result<String, String> {
    let (c, url) = http(server, None)?;
    let read = move || {
        let data = std::fs::read(path).map_err(|e| format!("il file non si legge: {e}"))?;
        match key {
            Some(k) => seal::seal_file(&k, &data),
            None => Ok(data),
        }
    };
    let data = tokio::task::spawn_blocking(read).await.map_err(|e| e.to_string())??;
    let r = c.post(url).bearer_auth(pass).body(data).send().await.map_err(|e| e.without_url().to_string())?;
    let (ok, text) = (r.status().is_success(), r.text().await.unwrap_or_default());
    if ok {
        Ok(text)
    } else {
        Err(text)
    }
}

/// None se sul server non c'è più.
pub async fn download(server: &str, pass: &str, id: &str, to: &Path, key: Option<&str>) -> Result<Option<()>, String> {
    if !plain(id) {
        return Ok(None);
    }
    let (c, url) = http(server, Some(id))?;
    let mut r = c.get(url).bearer_auth(pass).send().await.map_err(|e| e.without_url().to_string())?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !r.status().is_success() {
        return Err(format!("errore {}", r.status()));
    }
    let io = |e: std::io::Error| e.to_string();
    create_dir_all(to.parent().unwrap()).map_err(io)?;
    let part = to.with_file_name(format!("{}.parte", to.file_name().unwrap_or_default().to_string_lossy()));
    let mut o = File::options();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&part).map_err(io)?;
    while let Some(b) = r.chunk().await.map_err(|e| e.without_url().to_string())? {
        f.write_all(&b).map_err(io)?;
    }
    f.sync_all().map_err(io)?;
    drop(f);
    if let Some(k) = key {
        let (k, from, to) = (k.to_string(), part.clone(), to.to_path_buf());
        let r = tokio::task::spawn_blocking(move || {
            let r = decrypt(&k, &from, &to);
            let _ = std::fs::remove_file(from);
            r
        });
        return r.await.map_err(|e| e.to_string())?.map(Some);
    }
    std::fs::rename(&part, to).map_err(io)?;
    Ok(Some(()))
}

/// Apre un file cifrato un pezzo alla volta. Se è rovinato non ne resta traccia.
fn decrypt(key: &str, from: &Path, to: &Path) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let part = to.with_file_name(format!("{}.aperto", to.file_name().unwrap_or_default().to_string_lossy()));
    let run = || {
        let mut k = seal::FileKey::new(key)?;
        let mut left = std::fs::metadata(from).map_err(io)?.len();
        let mut input = File::open(from).map_err(io)?;
        let mut o = File::options();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut out = o.open(&part).map_err(io)?;
        loop {
            let n = left.min((seal::CHUNK + seal::EXTRA) as u64);
            let mut buf = vec![0; n as usize];
            input.read_exact(&mut buf).map_err(io)?;
            left -= n;
            out.write_all(&k.open(&buf, left == 0)?).map_err(io)?;
            if left == 0 {
                break;
            }
        }
        out.sync_all().map_err(io)?;
        drop(out);
        std::fs::rename(&part, to).map_err(io)
    };
    let r = run();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(tag: &str) -> Contact {
        Contact { tag: tag.into(), name: tag.to_uppercase() }
    }

    fn said(id: &str, from: &str, to: &str, at: u64, body: Body) -> Said {
        Said { id: id.into(), from: who(from), to: to.into(), at, body }
    }

    fn text(t: &str) -> Body {
        Body::text(t)
    }

    #[test]
    fn conversazioni_salvate_e_rilette() {
        let dir = std::env::temp_dir().join(format!("proj-chat-{}", std::process::id()));
        let new = |light| Book::at(dir.clone(), "prova", who("io"), light);
        let mut b = new(false);
        let t = now();
        assert!(b.add(said("1", "anna", "io", t, text("ciao"))));
        assert!(!b.add(said("1", "anna", "io", t, text("ciao"))), "due volte no");
        b.add(said("2", "io", "anna", t + 1, text("eccomi")));
        b.add(said("3", "io", "", t + 2, text("a tutti")));
        assert!(!b.add(said("9", "../../x", "io", t, text("no"))));
        assert_eq!((b.unread(), b.pending(false).len()), (1, 2));
        assert_eq!(b.read("anna"), ["1"]);
        assert!(b.read("anna").is_empty());
        b.sent("2", t + 5);
        b.sent("3", t + 6);
        assert_eq!((b.pending(false).len(), b.pending(true).len()), (0, 1), "al team non si rimanda");
        b.add(said("4", "anna", "io", t + 7, Body::Seen { ids: vec!["2".into()], read: true }));
        b.add(said("5", "anna", "io", t + 8, Body::React { to: "2".into(), emoji: "👍".into() }));
        // L'agente scrive mentre la finestra è aperta.
        new(true).add(said("6", "anna", "io", t + 9, text("dopo")));
        b.refresh("anna");
        let mut again = new(false);
        again.load("anna");
        for b in [&b, &again] {
            let m = &b.thread("anna").unwrap().messages;
            assert_eq!(m.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["1", "2", "6"]);
            assert_eq!((m[1].tick, m[1].reactions["anna"].as_str()), (Tick::Read, "👍"));
            assert_eq!(b.thread("anna").unwrap().unread(), 1);
        }
        b.forget("anna");
        assert!(!dir.join("anna.jsonl").exists() && dir.join("team.jsonl").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn non_si_firma_quello_che_dice_il_server() {
        let dir = std::env::temp_dir().join(format!("proj-firma-{}", std::process::id()));
        let mut b = Book::at(dir.clone(), "prova", who("io"), false);
        let t = now();
        b.own(said("1", "io", "anna", t, text("mio")));
        b.add(said("2", "io", "anna", t + 1, text("lo dice il server")));
        assert_eq!(b.pending(false).len(), 2);
        b.office.sealed = vec!["anna".into()];
        let all: Vec<String> = b.pending(false).into_iter().map(|(_, m)| m.id).collect();
        assert_eq!(all, ["1"]);
        b.add(said("3", "io", "anna", t + 2, Body::Edit { to: "1".into(), text: "cambiato".into() }));
        assert!(b.pending(false).is_empty());
        assert_ne!(b.place_for("anna", "12345678a", "x"), b.place_for("anna", "12345678b", "x"));
        assert_ne!(b.place_for("anna", "1", "x"), b.place_for("bruno", "1", "x"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nomi_di_file_innocui() {
        assert_eq!(file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(file_name("..."), "file");
        assert_eq!(file_name("a:b?.txt"), "a_b_.txt");
        for no in ["foto.jpg.EXE", "senza", "a.exe.", "a.exe ", "a.pif", "a.svg", "a.html", "a.docm", "a.library-ms"] {
            assert!(risky(no), "{no}");
        }
        assert!(!risky("foto.jpg") && !risky("Conti.XLSX"));
    }

    #[test]
    fn promemoria_una_volta_sola() {
        let start = now() / 1000 + 200;
        let mut m = Meeting { id: "a".into(), title: "Punto".into(), start, ..Meeting::default() };
        let mut told = HashSet::new();
        assert_eq!(remind(&[m.clone()], &mut told), [Note::new("Punto", "Tra 4 min", About::Event)]);
        assert!(remind(&[m.clone()], &mut told).is_empty());
        m.start -= 210;
        assert_eq!(remind(&[m.clone()], &mut told)[0].text, "Inizia adesso");
        m.start -= 1000;
        assert!(remind(&[m], &mut told).is_empty());
    }
}
