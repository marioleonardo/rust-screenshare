//! I messaggi restano qui, in file di testo dentro la cartella dell'app: una riga per ogni cosa successa.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{create_dir_all, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use video::chat::*;

const MONTH: u64 = 30 * 24 * 3600 * 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd)]
pub enum Tick {
    /// Non ancora arrivato al server.
    #[default]
    Waiting,
    Sent,
    Arrived,
    Read,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    File { name: String, size: u64, path: Option<PathBuf> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub from: Contact,
    pub at: u64,
    pub content: Content,
    pub mine: bool,
    pub tick: Tick,
    pub error: Option<String>,
    /// Emoji per persona.
    pub reactions: BTreeMap<String, String>,
}

#[derive(Default)]
pub struct Thread {
    pub messages: Vec<Message>,
    /// Ora dell'ultimo messaggio letto.
    pub read: u64,
    /// Lunghezza del file quando è stato letto: se cambia, ci ha scritto l'agente.
    len: u64,
}

impl Thread {
    pub fn unread(&self) -> usize {
        self.messages.iter().rev().take_while(|m| m.at > self.read).filter(|m| !m.mine).count()
    }

    fn find(&mut self, id: &str) -> Option<&mut Message> {
        self.messages.iter_mut().rev().find(|m| m.id == id)
    }
}

/// Una riga del file.
#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Line {
    Said { said: Said },
    Sent { id: String, at: u64 },
    Path { id: String, path: PathBuf },
    Read { at: u64 },
}

pub struct Book {
    dir: PathBuf,
    pub me: Contact,
    threads: BTreeMap<String, Thread>,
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

/// Questi file fanno qualcosa appena aperti: meglio mostrare solo dove sono.
pub fn risky(name: &str) -> bool {
    const BAD: [&str; 26] = [
        "exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "lnk", "reg", "jar", "app",
        "dmg", "pkg", "command", "sh", "desktop", "run", "appimage", "deb", "rpm", "url",
    ];
    let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase());
    ext.is_none_or(|e| BAD.contains(&e.as_str()))
}

impl Book {
    pub fn open(server: &str, me: Contact, light: bool) -> Book {
        let hash = ring::digest::digest(&ring::digest::SHA256, format!("{server}\n{}", me.tag).as_bytes());
        let name: String = hash.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect();
        let dir = crate::login::folder().join("chat").join(name);
        let mut b = Book { dir, me, threads: BTreeMap::new(), light, recent: VecDeque::new() };
        if !light {
            for f in std::fs::read_dir(&b.dir).into_iter().flatten().flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                if let Some(t) = name.strip_suffix(".jsonl") {
                    b.load(if t == "team" { EVERYONE } else { t });
                }
            }
        }
        b
    }

    fn path(&self, with: &str) -> PathBuf {
        self.dir.join(if with == EVERYONE { "team.jsonl".into() } else { format!("{with}.jsonl") })
    }

    fn load(&mut self, with: &str) {
        let Ok(f) = File::open(self.path(with)) else { return };
        let mut t = Thread { len: f.metadata().map_or(0, |m| m.len()), ..Thread::default() };
        for l in BufReader::new(f).lines().map_while(Result::ok) {
            // Una riga lasciata a metà da uno spegnimento non deve nascondere le altre.
            if let Ok(l) = serde_json::from_str(&l) {
                apply(&mut t, &self.me.tag, l);
            }
        }
        self.threads.insert(with.into(), t);
    }

    /// Rilegge quello che nel frattempo ha scritto l'agente.
    pub fn refresh(&mut self, with: &str) {
        let len = std::fs::metadata(self.path(with)).map_or(0, |m| m.len());
        if len != self.threads.get(with).map_or(0, |t| t.len) {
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
            let t = self.threads.entry(with.into()).or_default();
            t.len = len.unwrap_or(t.len);
            apply(t, &self.me.tag, l);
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

    /// Un messaggio arrivato, o scritto da qui. Falso se c'era già.
    pub fn add(&mut self, said: Said) -> bool {
        let with = said.with(&self.me.tag).to_string();
        if !(with == EVERYONE || plain(&with)) {
            return false;
        }
        if !self.light {
            self.refresh(&with);
        }
        let old =
            self.recent.contains(&said.id) || self.threads.get_mut(&with).is_some_and(|t| t.find(&said.id).is_some());
        if old {
            return false;
        }
        self.recent.push_back(said.id.clone());
        if self.recent.len() > 500 {
            self.recent.pop_front();
        }
        self.write(&with, Line::Said { said });
        true
    }

    pub fn sent(&mut self, id: &str, at: u64) {
        if let Some(w) = self.place(id) {
            self.write(&w, Line::Sent { id: id.into(), at });
        }
    }

    /// Scritto da un altro mio computer: è già partito.
    pub fn elsewhere(&mut self, with: &str, id: &str, at: u64) {
        self.write(with, Line::Sent { id: id.into(), at });
    }

    pub fn failed(&mut self, id: &str, e: String) {
        if let Some(m) = self.threads.values_mut().find_map(|t| t.find(id)) {
            m.error = Some(e);
        }
    }

    pub fn saved(&mut self, with: &str, id: &str, path: PathBuf) {
        self.write(with, Line::Path { id: id.into(), path });
    }

    fn place(&mut self, id: &str) -> Option<String> {
        self.threads.iter_mut().find_map(|(w, t)| t.find(id).is_some().then(|| w.clone()))
    }

    /// Segna come letta una conversazione. Restituisce i messaggi di cui avvisare chi li ha scritti.
    pub fn read(&mut self, with: &str) -> Vec<String> {
        let Some(t) = self.threads.get(with).filter(|t| t.unread() > 0) else { return Vec::new() };
        let new = t.messages.iter().rev().take_while(|m| m.at > t.read).filter(|m| !m.mine);
        let ids = new.map(|m| m.id.clone()).take(200).collect();
        let at = t.messages.last().map_or(0, |m| m.at);
        self.write(with, Line::Read { at });
        if with == EVERYONE {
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
            Tick::Sent => restarted && w != EVERYONE,
            _ => false,
        };
        let all = self.threads.iter().flat_map(|(w, t)| t.messages.iter().map(move |m| (w, m)));
        all.filter(|(w, m)| m.mine && m.at > old && due(w, m)).map(|(w, m)| (w.clone(), m.clone())).collect()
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

    /// Dove mettere un file ricevuto.
    pub fn place_for(&self, id: &str, name: &str) -> PathBuf {
        let id: String = id.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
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

fn apply(t: &mut Thread, me: &str, l: Line) {
    let said = match l {
        Line::Sent { id, at } => {
            if let Some(m) = t.find(&id) {
                (m.tick, m.error) = (if m.tick < Tick::Sent { Tick::Sent } else { m.tick }, None);
                m.at = at;
                t.messages.sort_by_key(|m| m.at);
            }
            return;
        }
        Line::Path { id, path: p } => {
            if let Some(Message { content: Content::File { path, .. }, .. }) = t.find(&id) {
                *path = Some(p);
            }
            return;
        }
        Line::Read { at } => return t.read = t.read.max(at),
        Line::Said { said } => said,
    };
    let mine = said.from.tag == me;
    let content = match said.body {
        Body::Text { text } => Content::Text(text),
        Body::File { name, size, .. } => Content::File { name, size, path: None },
        Body::React { to, emoji } => {
            if let Some(m) = t.find(&to) {
                m.reactions.remove(&said.from.tag);
                if !emoji.is_empty() {
                    m.reactions.insert(said.from.tag, emoji);
                }
            }
            return;
        }
        Body::Seen { ids, read } => {
            let tick = if read { Tick::Read } else { Tick::Arrived };
            for id in ids {
                // Letto da un altro mio computer: non è più da leggere nemmeno qui.
                let at = t.find(&id).map(|m| {
                    if m.mine && !mine && m.tick < tick {
                        m.tick = tick;
                    }
                    m.at
                });
                if mine && read {
                    t.read = t.read.max(at.unwrap_or(0));
                }
            }
            return;
        }
    };
    if t.find(&said.id).is_some() {
        return;
    }
    let m = Message {
        id: said.id,
        from: said.from,
        at: said.at,
        content,
        mine,
        tick: Tick::Waiting,
        error: None,
        reactions: BTreeMap::new(),
    };
    let at = t.messages.partition_point(|x| x.at <= m.at);
    t.messages.insert(at, m);
}

/// Avvisa per tempo delle riunioni, una volta sola: cinque minuti prima e all'inizio.
pub fn remind(all: &[Meeting], told: &mut HashSet<(String, u64, bool)>) -> Vec<(String, String)> {
    let now = now() / 1000;
    let mut out = Vec::new();
    for m in all {
        let (soon, started) = (m.start.saturating_sub(300) <= now, m.start <= now);
        if !soon || now > m.start + 120 || !told.insert((m.id.clone(), m.start, started)) {
            continue;
        }
        let text = if started { "Inizia adesso".into() } else { format!("Tra {} min", (m.start - now).div_ceil(60)) };
        out.push((m.title.clone(), text));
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
        let n = notify_rust::Notification::new().appname("Condivisione schermo").summary(&title).body(&short).show();
        if let Err(e) = n {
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

pub async fn upload(server: &str, pass: &str, path: PathBuf) -> Result<String, String> {
    let (c, url) = http(server, None)?;
    let data = tokio::task::spawn_blocking(move || std::fs::read(path)).await.map_err(|e| e.to_string())?;
    let data = data.map_err(|e| format!("il file non si legge: {e}"))?;
    let r = c.post(url).bearer_auth(pass).body(data).send().await.map_err(|e| e.without_url().to_string())?;
    let (ok, text) = (r.status().is_success(), r.text().await.unwrap_or_default());
    if ok {
        Ok(text)
    } else {
        Err(text)
    }
}

/// None se sul server non c'è più.
pub async fn download(server: &str, pass: &str, id: &str, to: &Path) -> Result<Option<()>, String> {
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
    std::fs::rename(&part, to).map_err(io)?;
    Ok(Some(()))
}

/// Nomi di chi ha reagito, raggruppati per emoji.
pub fn reactions(m: &Message, names: &HashMap<String, String>) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for (tag, e) in &m.reactions {
        let name = names.get(tag).cloned().unwrap_or_else(|| "Qualcuno".into());
        match out.iter_mut().find(|o| o.0 == *e) {
            Some(o) => o.1.push(name),
            None => out.push((e.clone(), vec![name])),
        }
    }
    out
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
        Body::Text { text: t.into() }
    }

    #[test]
    fn conversazioni_salvate_e_rilette() {
        let dir = std::env::temp_dir().join(format!("proj-chat-{}", std::process::id()));
        let new =
            |light| Book { dir: dir.clone(), me: who("io"), threads: BTreeMap::new(), light, recent: VecDeque::new() };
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
    fn nomi_di_file_innocui() {
        assert_eq!(file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(file_name("..."), "file");
        assert_eq!(file_name("a:b?.txt"), "a_b_.txt");
        assert!(risky("foto.jpg.EXE") && risky("senza") && !risky("foto.jpg"));
    }

    #[test]
    fn promemoria_una_volta_sola() {
        let start = now() / 1000 + 200;
        let mut m = Meeting { id: "a".into(), title: "Punto".into(), start, ..Meeting::default() };
        let mut told = HashSet::new();
        assert_eq!(remind(&[m.clone()], &mut told), [("Punto".to_string(), "Tra 4 min".to_string())]);
        assert!(remind(&[m.clone()], &mut told).is_empty());
        m.start -= 210;
        assert_eq!(remind(&[m.clone()], &mut told)[0].1, "Inizia adesso");
        m.start -= 1000;
        assert!(remind(&[m], &mut told).is_empty());
    }
}
