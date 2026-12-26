//! La cronologia: un file per conversazione e per giorno, su disco o su un S3 compatibile.
//! I nomi dei file non dicono di chi è la conversazione.

use crate::{Config, S3};
use futures_util::{StreamExt, TryStreamExt};
use object_store::aws::AmazonS3Builder;
use object_store::buffered::BufWriter;
use object_store::local::LocalFileSystem;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use video::chat::{Body, Said};
use video::team::{json, parse};

const DAY: u64 = 24 * 3600 * 1000;
pub const PAGE: usize = 60;
/// Oltre questi byte una risposta non sta comoda in un messaggio.
const HEAVY: usize = 300 << 10;
/// Un giorno riletto resta in memoria per un po'.
const WARM: Duration = Duration::from_secs(120);

type Key = (String, u64);

struct Part {
    said: Vec<Said>,
    dirty: bool,
    used: Instant,
}

pub struct Past {
    store: Arc<dyn ObjectStore>,
    days: u64,
    parts: tokio::sync::Mutex<HashMap<Key, Part>>,
}

fn oops(e: object_store::Error) -> String {
    eprintln!("cronologia: {e}");
    "la cronologia sul server non risponde".into()
}

fn place((conv, day): &Key) -> Path {
    Path::from(format!("storia/{conv}/{day:06}.jsonl"))
}

fn attachment(org: &str, id: &str) -> Path {
    Path::from(format!("allegati/{org}/{id}"))
}

fn day(p: &Path) -> Option<u64> {
    p.filename()?.strip_suffix(".jsonl")?.parse().ok()
}

fn s3(c: &S3) -> Result<Arc<dyn ObjectStore>, String> {
    crate::client::tls();
    let b = AmazonS3Builder::new()
        .with_endpoint(&c.endpoint)
        .with_bucket_name(&c.bucket)
        .with_region(&c.region)
        .with_access_key_id(&c.key.0)
        .with_secret_access_key(&c.secret.0)
        // In chiaro solo se l'indirizzo lo dice, per esempio tra due container.
        .with_allow_http(c.endpoint.starts_with("http://"));
    // L'errore non ripete la configurazione: contiene le chiavi.
    Ok(Arc::new(b.build().map_err(|_| "configurazione S3 non valida")?))
}

impl Past {
    /// None se non c'è dove metterla.
    pub fn new(cfg: &Config) -> Option<Past> {
        let disk = |d: &PathBuf| {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            let _ = std::fs::set_permissions(d, std::os::unix::fs::PermissionsExt::from_mode(0o700));
            let l = LocalFileSystem::new_with_prefix(d).map_err(|e| e.to_string())?;
            Ok(Arc::new(l) as Arc<dyn ObjectStore>)
        };
        let store = match (&cfg.s3, &cfg.data) {
            (Some(c), _) => s3(c),
            (None, Some(d)) => disk(&d.join("cronologia")),
            _ => return None,
        };
        let store = store.map_err(|e: String| eprintln!("cronologia spenta: {e}")).ok()?;
        Some(Past { store, days: cfg.days.max(1) as u64, parts: Default::default() })
    }

    fn oldest(&self, now: u64) -> u64 {
        (now / DAY).saturating_sub(self.days)
    }

    async fn read(&self, k: &Key) -> Result<Vec<Said>, String> {
        let r = match self.store.get(&place(k)).await {
            Err(object_store::Error::NotFound { .. }) => return Ok(Vec::new()),
            r => r.map_err(oops)?.bytes().await.map_err(oops)?,
        };
        // Una riga rovinata non deve nascondere le altre.
        Ok(String::from_utf8_lossy(&r).lines().filter_map(|l| parse(l).ok()).collect())
    }

    async fn part<'a>(&self, all: &'a mut HashMap<Key, Part>, k: &Key) -> Result<&'a mut Part, String> {
        if !all.contains_key(k) {
            let said = self.read(k).await?;
            all.insert(k.clone(), Part { said, dirty: false, used: Instant::now() });
        }
        let p = all.get_mut(k).unwrap();
        p.used = Instant::now();
        Ok(p)
    }

    /// I giorni salvati di una conversazione, dal più vecchio.
    async fn list(&self, conv: &str, all: &HashMap<Key, Part>) -> Result<Vec<u64>, String> {
        let prefix = Path::from(format!("storia/{conv}"));
        let found: Vec<_> = self.store.list(Some(&prefix)).try_collect().await.map_err(oops)?;
        let mut days: Vec<u64> = found.iter().filter_map(|o| day(&o.location)).collect();
        days.extend(all.keys().filter(|k| k.0 == conv).map(|k| k.1));
        days.sort_unstable();
        days.dedup();
        Ok(days)
    }

    pub async fn add(&self, conv: &str, said: &Said) -> Result<(), String> {
        // "Letto" e "arrivato" passano e basta.
        if matches!(said.body, Body::Seen { .. }) {
            return Ok(());
        }
        let mut all = self.parts.lock().await;
        if let Body::Delete { to } = &said.body {
            let days = self.list(conv, &all).await?;
            let mine = |s: &Said| s.id == *to && s.from.tag == said.from.tag;
            let mut found = false;
            for d in &days {
                let p = self.part(&mut all, &(conv.into(), *d)).await?;
                let before = p.said.len();
                p.said.retain(|s| !mine(s));
                found |= p.said.len() != before;
                p.dirty |= p.said.len() != before;
            }
            // Solo chi lo ha scritto può eliminarlo, con tutto quello che lo riguarda.
            if !found {
                return Ok(());
            }
            for d in days {
                let p = self.part(&mut all, &(conv.into(), d)).await?;
                let before = p.said.len();
                p.said.retain(|s| s.body.target() != Some(to));
                p.dirty |= p.said.len() != before;
            }
        }
        let p = self.part(&mut all, &(conv.into(), said.at / DAY)).await?;
        if !p.said.iter().any(|s| s.id == said.id && s.from.tag == said.from.tag) {
            p.said.push(said.clone());
            p.said.sort_by_key(|s| s.at);
            p.dirty = true;
        }
        Ok(())
    }

    /// Una pagina prima di `before`, dal più vecchio, e se ce n'è ancora. `since`: da quando può leggere.
    pub async fn page(&self, conv: &str, before: u64, since: u64) -> Result<(Vec<Said>, bool), String> {
        let now = crate::team::now();
        let mut all = self.parts.lock().await;
        let first = self.oldest(now).max(since / DAY);
        let days = self.list(conv, &all).await?;
        let (mut out, mut size, mut more) = (Vec::new(), 0, false);
        'days: for d in days.into_iter().rev().filter(|d| *d >= first && *d <= before / DAY) {
            let p = self.part(&mut all, &(conv.into(), d)).await?;
            for s in p.said.iter().rev().filter(|s| s.at < before && s.at >= since) {
                if out.len() >= PAGE || size > HEAVY {
                    more = true;
                    break 'days;
                }
                size += json(s).len();
                out.push(s.clone());
            }
        }
        // Due messaggi nello stesso istante non si dividono tra due pagine.
        if more {
            let last = out.last().map_or(0, |s| s.at);
            if out.iter().any(|s| s.at != last) {
                out.retain(|s| s.at != last);
            }
        }
        out.reverse();
        Ok((out, more))
    }

    pub async fn purge(&self, conv: &str) -> Result<(), String> {
        let mut all = self.parts.lock().await;
        for d in self.list(conv, &all).await? {
            let k = (conv.to_string(), d);
            all.remove(&k);
            match self.store.delete(&place(&k)).await {
                Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
                Err(e) => return Err(oops(e)),
            }
        }
        Ok(())
    }

    /// Scrive quello che è cambiato. Quello che non riesce resta da scrivere.
    pub async fn flush(&self) {
        let mut all = self.parts.lock().await;
        let mut said = false;
        for (k, p) in all.iter_mut().filter(|(_, p)| p.dirty) {
            let r = match p.said.is_empty() {
                true => match self.store.delete(&place(k)).await {
                    Err(object_store::Error::NotFound { .. }) => Ok(()),
                    r => r,
                },
                false => {
                    let text: String = p.said.iter().map(|s| json(s) + "\n").collect();
                    self.store.put(&place(k), text.into()).await.map(|_| ())
                }
            };
            match r {
                Ok(()) => p.dirty = false,
                Err(e) if !said => {
                    said = true;
                    eprintln!("cronologia non salvata, riprovo: {e}");
                }
                Err(_) => {}
            }
        }
        all.retain(|_, p| p.dirty || p.used.elapsed() < WARM);
    }

    /// Butta quello che è più vecchio del previsto.
    pub async fn sweep(&self) {
        let now = crate::team::now();
        let oldest = self.oldest(now);
        self.parts.lock().await.retain(|k, _| k.1 >= oldest);
        let limit = now.saturating_sub(self.days * DAY) as i64;
        for prefix in ["storia", "allegati"] {
            let mut found = self.store.list(Some(&Path::from(prefix)));
            while let Some(o) = found.next().await {
                let Ok(o) = o else { break };
                let old = match prefix {
                    "storia" => day(&o.location).is_some_and(|d| d < oldest),
                    _ => o.last_modified.timestamp_millis() < limit,
                };
                if old {
                    if let Err(e) = self.store.delete(&o.location).await {
                        eprintln!("cronologia: {e}");
                    }
                }
            }
        }
    }

    /// Tiene un allegato insieme ai messaggi.
    pub async fn keep_file(&self, org: &str, id: &str, from: &PathBuf) -> Result<(), String> {
        let e = |e: std::io::Error| {
            eprintln!("cronologia: {e}");
            "la cronologia sul server non prende il file".to_string()
        };
        let mut f = tokio::fs::File::open(from).await.map_err(e)?;
        let mut w = BufWriter::new(self.store.clone(), attachment(org, id));
        match tokio::io::copy(&mut f, &mut w).await {
            Ok(_) => w.shutdown().await.map_err(e),
            Err(x) => {
                let _ = w.abort().await;
                Err(e(x))
            }
        }
    }

    pub async fn file(&self, org: &str, id: &str) -> Option<(u64, axum::body::Body)> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let r = self.store.get(&attachment(org, id)).await.ok()?;
        Some((r.meta.size, axum::body::Body::from_stream(r.into_stream())))
    }

    /// Le conversazioni in memoria, per le prove.
    #[cfg(test)]
    async fn cold(&self) {
        self.flush().await;
        self.parts.lock().await.clear();
    }
}

/// Fin dove ha letto ognuno: conversazione e ora.
pub type Marks = BTreeMap<String, u64>;

#[cfg(test)]
mod tests {
    use super::*;
    use video::chat::Contact;

    fn said(id: &str, from: &str, at: u64, body: Body) -> Said {
        Said { id: id.into(), from: Contact { tag: from.into(), name: from.into() }, to: "x".into(), at, body }
    }

    async fn story(cfg: &Config) {
        let p = Past::new(cfg).unwrap();
        let now = crate::team::now();
        let conv = format!("{:032x}", rand::random::<u128>());
        for i in 0..150 {
            // Su tre giorni.
            let at = now - (149 - i) * (DAY / 60);
            p.add(&conv, &said(&i.to_string(), "a", at, Body::text(format!("n {i}")))).await.unwrap();
        }
        p.add(&conv, &said("0", "a", now, Body::text("doppio"))).await.unwrap();
        p.cold().await;
        let (mut before, mut all) = (u64::MAX, Vec::new());
        loop {
            let (page, more) = p.page(&conv, before, 0).await.unwrap();
            assert!(page.windows(2).all(|w| w[0].at <= w[1].at) && page.len() <= PAGE);
            before = page[0].at;
            all.splice(0..0, page);
            if !more {
                break;
            }
        }
        let first: Vec<u32> = all.iter().filter(|s| s.at < now).map(|s| s.id.parse().unwrap()).collect();
        assert_eq!(first, (0..149).collect::<Vec<_>>());
        // Chi è entrato dopo non vede quello di prima.
        assert_eq!(p.page(&conv, u64::MAX, now - DAY / 60).await.unwrap().0.first().unwrap().id, "148");

        // Eliminato: sparisce il testo, con le sue modifiche. Solo da chi lo ha scritto.
        p.add(&conv, &said("e", "a", now, Body::Edit { to: "3".into(), text: "segreto".into() })).await.unwrap();
        p.add(&conv, &said("no", "b", now, Body::Delete { to: "3".into() })).await.unwrap();
        p.cold().await;
        let whole = async || {
            let (mut before, mut all) = (u64::MAX, Vec::new());
            while let Ok((page, more)) = p.page(&conv, before, 0).await {
                before = page.first().map_or(0, |s| s.at);
                all.extend(page);
                if !more {
                    break;
                }
            }
            all
        };
        assert!(whole().await.iter().any(|s| s.id == "3"));
        p.add(&conv, &said("si", "a", now, Body::Delete { to: "3".into() })).await.unwrap();
        p.cold().await;
        let left = whole().await;
        assert!(!left.iter().any(|s| s.id == "3" || s.id == "e") && left.iter().any(|s| s.id == "si"));

        // Più vecchio del previsto: via.
        let old = format!("{:032x}", rand::random::<u128>());
        p.add(&old, &said("v", "a", now - 100 * DAY, Body::text("vecchio"))).await.unwrap();
        p.flush().await;
        assert!(p.store.head(&place(&(old.clone(), (now - 100 * DAY) / DAY))).await.is_ok());
        p.sweep().await;
        assert!(p.store.head(&place(&(old, (now - 100 * DAY) / DAY))).await.is_err());

        // Allegati, anche grandi.
        let f = std::env::temp_dir().join(format!("rustrovo-allegato-{conv}"));
        std::fs::write(&f, vec![7; 12 << 20]).unwrap();
        p.keep_file("org", &conv, &f).await.unwrap();
        std::fs::remove_file(f).unwrap();
        let (size, body) = p.file("org", &conv).await.unwrap();
        assert_eq!((size, axum::body::to_bytes(body, usize::MAX).await.unwrap().len()), (12 << 20, 12 << 20));
        assert!(p.file("altra", &conv).await.is_none() && p.file("org", "../../x").await.is_none());

        p.purge(&conv).await.unwrap();
        assert!(whole().await.is_empty());
    }

    #[tokio::test]
    async fn cronologia_su_disco() {
        let dir = std::env::temp_dir().join(format!("rustrovo-cronologia-{}", std::process::id()));
        story(&Config { data: Some(dir.clone()), ..Config::default() }).await;
        std::fs::remove_dir_all(dir).unwrap();
        assert!(Past::new(&Config::default()).is_none());
    }

    /// Con S3_PROVA=http://chiave:segreto@host:porta/contenitore si prova anche un S3 vero.
    #[tokio::test]
    async fn cronologia_su_s3() {
        let Ok(url) = std::env::var("S3_PROVA") else { return };
        let u = reqwest::Url::parse(&url).unwrap();
        let s3 = S3 {
            endpoint: format!("{}://{}:{}", u.scheme(), u.host_str().unwrap(), u.port_or_known_default().unwrap()),
            bucket: u.path().trim_matches('/').into(),
            region: "us-east-1".into(),
            key: crate::Secret(u.username().into()),
            secret: crate::Secret(u.password().unwrap().into()),
        };
        story(&Config { s3: Some(s3), ..Config::default() }).await;
    }
}
