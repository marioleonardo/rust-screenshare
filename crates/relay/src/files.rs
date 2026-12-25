//! I file della chat, di passaggio: spariscono appena li hanno tutti, o dopo una settimana.

use axum::body::Body;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;

const WEEK: u64 = 7 * 24 * 3600;
const HOUR: u64 = 3600;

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
        Files { dir, max, total: max.saturating_mul(20), all: Mutex::new(all) }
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
            let keep = age < if e.to.is_empty() { HOUR } else { WEEK };
            if !keep {
                self.forget(id);
            }
            keep
        });
    }

    pub async fn put(&self, from: &str, body: Body) -> Result<String, String> {
        self.sweep();
        let used: u64 = self.all.lock().unwrap().values().map(|e| e.size).sum();
        if used >= self.total {
            return Err("il server è pieno: riprova più tardi".into());
        }
        let io = |e: std::io::Error| {
            eprintln!("file della chat: {e}");
            "il server non riesce a salvare il file".to_string()
        };
        tokio::fs::create_dir_all(&self.dir).await.map_err(io)?;
        let id = format!("{:032x}", rand::random::<u128>());
        let path = self.dir.join(&id);
        let r = async {
            let mut f = tokio::fs::File::create_new(&path).await.map_err(io)?;
            let (mut size, mut body) = (0u64, body.into_data_stream());
            while let Some(b) = body.next().await {
                let b = b.map_err(|_| "invio interrotto")?;
                size += b.len() as u64;
                if size > self.max || used + size > self.total {
                    return Err(format!("il file supera i {} MB", self.max >> 20));
                }
                f.write_all(&b).await.map_err(io)?;
            }
            f.flush().await.map_err(io)?;
            Ok(size)
        };
        match r.await {
            Ok(size) => {
                let e = Entry { from: from.into(), to: HashSet::new(), size, born: now() };
                self.all.lock().unwrap().insert(id.clone(), e);
                Ok(id)
            }
            Err(e) => {
                let _ = tokio::fs::remove_file(&path).await;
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

    pub fn got(&self, id: &str, by: &str) {
        let mut all = self.all.lock().unwrap();
        let Some(e) = all.get_mut(id) else { return };
        if e.to.remove(by) && e.to.is_empty() {
            all.remove(id);
            self.forget(id);
        }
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
        // Un riavvio non lo perde.
        let f = Files::new(Some(&dir), 1000);
        let (path, size) = f.find(&id, "b").unwrap();
        assert_eq!((std::fs::read(&path).unwrap().as_slice(), size), (&b"ciao"[..], 4));
        f.got(&id, "b");
        assert!(f.find(&id, "b").is_none() && path.is_file());
        f.got(&id, "c");
        assert!(!path.exists() && std::fs::read_dir(dir.join("file")).unwrap().next().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
