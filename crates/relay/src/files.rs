//! I file della chat, di passaggio: spariscono appena li hanno tutti, o dopo una settimana.

use crate::team;
use axum::body::Body;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;

const WEEK: u64 = 7 * 24 * 3600;
const HOUR: u64 = 3600;
/// File in attesa che può avere uno solo.
const MAX_EACH: usize = 1000;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    /// Chi lo ha mandato, come casella.
    from: String,
    /// Le caselle che devono ancora prenderlo.
    to: HashSet<String>,
    size: u64,
    born: u64,
}

pub struct Files {
    dir: PathBuf,
    pub max: u64,
    /// Spazio per tutti insieme.
    total: u64,
    all: Mutex<HashMap<String, Entry>>,
    /// Byte dei caricamenti in corso.
    coming: AtomicU64,
}

struct Coming<'a>(&'a AtomicU64, u64);

impl Coming<'_> {
    fn add(&mut self, n: u64) {
        self.0.fetch_add(n, Relaxed);
        self.1 += n;
    }
}

impl Drop for Coming<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Relaxed);
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Files {
    pub fn new(data: Option<&PathBuf>, max: u64) -> Files {
        let temp =
            || std::env::temp_dir().join(format!("proj-file-{}-{:08x}", std::process::id(), rand::random::<u32>()));
        let dir = data.map_or_else(temp, |d| d.join("file"));
        let mut all = HashMap::new();
        // Dopo un riavvio si ritrovano quelli che aspettavano ancora qualcuno.
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = f.path();
            let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if path.extension().is_some_and(|e| e == "json") {
                let entry = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
                if let Some(e) = entry.filter(|_| dir.join(&id).is_file()) {
                    all.insert(id, e);
                }
            }
        }
        // Quello che resta è di un caricamento interrotto.
        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = f.path();
            if !all.contains_key(path.file_stem().unwrap_or_default().to_string_lossy().as_ref()) {
                let _ = std::fs::remove_file(path);
            }
        }
        Files { dir, max, total: max.saturating_mul(20), all: Mutex::new(all), coming: AtomicU64::new(0) }
    }

    fn forget(&self, id: &str) {
        let _ = std::fs::remove_file(self.dir.join(id));
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.json")));
    }

    fn sweep(&self) {
        let now = now();
        let mut all = self.all.lock().unwrap();
        all.retain(|id, e| {
            let age = now.saturating_sub(e.born);
            // Da un'altra azienda il messaggio arriva subito dopo.
            let alone = if e.from.starts_with(team::OUTSIDE) { HOUR / 6 } else { HOUR };
            let keep = age < if e.to.is_empty() { alone } else { WEEK };
            if !keep {
                self.forget(id);
            }
            keep
        });
    }

    pub async fn put(&self, from: &str, body: Body) -> Result<String, String> {
        self.put_as(format!("{:032x}", rand::random::<u128>()), from, body).await
    }

    /// Con un nome già scelto, da un altro server. Se c'è già, resta quello.
    pub async fn put_as(&self, id: String, from: &str, body: Body) -> Result<String, String> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("file non valido".into());
        }
        self.sweep();
        let full =
            || self.all.lock().unwrap().values().map(|e| e.size).sum::<u64>() + self.coming.load(Relaxed) > self.total;
        // Nessuno da solo può riempire lo spazio di tutti.
        let share = |n: u64| {
            let all = self.all.lock().unwrap();
            let his = || all.values().filter(|e| e.from == from);
            his().map(|e| e.size).sum::<u64>() + n > self.total / 4 || his().count() >= MAX_EACH
        };
        // Si libera anche se chi carica se ne va a metà.
        let mut mine = Coming(&self.coming, 0);
        let io = |e: std::io::Error| {
            eprintln!("file della chat: {e}");
            "il server non riesce a salvare il file".to_string()
        };
        tokio::fs::create_dir_all(&self.dir).await.map_err(io)?;
        let path = self.dir.join(&id);
        let mut body = body.into_data_stream();
        // Se c'è già non è nostro: non va toccato.
        let mut f = tokio::fs::File::create_new(&path).await.map_err(io)?;
        let r = async {
            while let Some(b) = body.next().await {
                let b = b.map_err(|_| "invio interrotto")?;
                mine.add(b.len() as u64);
                if mine.1 > self.max {
                    return Err(format!("il file supera i {} MB", self.max >> 20));
                }
                if share(mine.1) {
                    return Err("hai già troppi file in attesa che altri li prendano: riprova più tardi".into());
                }
                if full() {
                    return Err("il server è pieno: riprova più tardi".into());
                }
                f.write_all(&b).await.map_err(io)?;
            }
            if share(mine.1) {
                return Err("hai già troppi file in attesa che altri li prendano: riprova più tardi".into());
            }
            f.flush().await.map_err(io)?;
            Ok(mine.1)
        };
        match r.await {
            Ok(size) => {
                let e = Entry { from: from.into(), to: HashSet::new(), size, born: now() };
                self.all.lock().unwrap().insert(id.clone(), e);
                Ok(id)
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
                // Chiudendo mentre l'altro spedisce ancora, vedrebbe la linea cadere e non il perché.
                let rest = async {
                    let mut left = self.max.max(16 << 20);
                    while let Some(Ok(b)) = body.next().await {
                        left = left.saturating_sub(b.len() as u64);
                        if left == 0 {
                            break;
                        }
                    }
                };
                let _ = tokio::time::timeout(Duration::from_secs(20), rest).await;
                Err(e)
            }
        }
    }

    /// Segna chi lo deve ricevere. Falso se chi scrive non è chi lo ha caricato.
    pub fn hold(&self, id: &str, from: &str, to: &[String]) -> bool {
        let mut all = self.all.lock().unwrap();
        let Some(e) = all.get_mut(id).filter(|e| e.from == from) else { return false };
        e.to.extend(to.iter().cloned());
        let _ = std::fs::write(self.dir.join(format!("{id}.json")), serde_json::to_vec(e).unwrap());
        true
    }

    pub fn sent_by(&self, id: &str, from: &str) -> bool {
        self.all.lock().unwrap().get(id).is_some_and(|e| e.from == from)
    }

    pub fn size(&self, id: &str) -> Option<u64> {
        self.all.lock().unwrap().get(id).map(|e| e.size)
    }

    pub fn got(&self, id: &str, by: &str) {
        let mut all = self.all.lock().unwrap();
        let Some(e) = all.get_mut(id) else { return };
        if e.to.remove(by) && e.to.is_empty() {
            all.remove(id);
            self.forget(id);
        }
    }

    pub fn path(&self, id: &str) -> Option<PathBuf> {
        self.all.lock().unwrap().contains_key(id).then(|| self.dir.join(id))
    }

    /// Dov'è, se questa casella lo aspetta.
    pub fn find(&self, id: &str, by: &str) -> Option<(PathBuf, u64)> {
        let all = self.all.lock().unwrap();
        all.get(id).filter(|e| e.to.contains(by)).map(|e| (self.dir.join(id), e.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resta_finche_non_lo_hanno_tutti() {
        let dir = std::env::temp_dir().join(format!("proj-file-prova-{}", std::process::id()));
        let f = Files::new(Some(&dir), 1000);
        assert!(f.put("a", Body::from(vec![0; 1001])).await.unwrap_err().contains("supera"));
        let id = f.put("a", Body::from("ciao")).await.unwrap();
        let to = ["b".to_string(), "c".to_string()];
        assert!(!f.hold(&id, "b", &to), "solo chi lo ha caricato");
        assert!(f.hold(&id, "a", &to) && f.find(&id, "a").is_none());
        // Un riavvio non lo perde, e butta i caricamenti rimasti a metà.
        let half = dir.join("file").join("a-meta");
        std::fs::write(&half, "x").unwrap();
        let f = Files::new(Some(&dir), 1000);
        assert!(!half.exists());
        let (path, size) = f.find(&id, "b").unwrap();
        assert_eq!((std::fs::read(&path).unwrap().as_slice(), size), (&b"ciao"[..], 4));
        f.got(&id, "b");
        assert!(f.find(&id, "b").is_none() && path.is_file());
        f.got(&id, "c");
        assert!(!path.exists() && std::fs::read_dir(dir.join("file")).unwrap().next().is_none());
        // Venti file grandi al massimo, poi basta.
        for n in 0..20 {
            f.put(&format!("{}", n / 5), Body::from(vec![0; 1000])).await.unwrap();
        }
        assert!(f.put("0", Body::from("x")).await.unwrap_err().contains("in attesa"), "da solo non riempie tutto");
        assert!(f.put("a", Body::from("x")).await.unwrap_err().contains("pieno"));
        assert_eq!(f.coming.load(Relaxed), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
