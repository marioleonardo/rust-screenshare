//! L'app da scaricare: i file di una release, messi in una cartella del server.

use crate::App;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use std::path::PathBuf;
use std::sync::Arc;

/// Come si chiamano nella release, e per chi sono.
const SYSTEMS: [(&str, &str); 4] = [
    ("proj-win-amd64.zip", "Windows"),
    ("proj-macos-arm64.tar.gz", "Mac con Apple Silicon"),
    ("proj-macos-amd64.tar.gz", "Mac Intel"),
    ("proj-linux-amd64.tar.gz", "Linux"),
];

pub struct Apps {
    dir: Option<PathBuf>,
}

impl Apps {
    pub fn new(cfg: &crate::Config) -> Apps {
        Apps { dir: cfg.apps.clone().or_else(|| cfg.data.as_ref().map(|d| d.join("app"))) }
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.as_ref()?.join(name)).ok()
    }

    /// Vuota se non c'è niente da scaricare.
    pub fn version(&self) -> String {
        let v = self.read("versione.txt").unwrap_or_default();
        let v = v.trim().trim_start_matches('v');
        if video::numbers(v).is_some() && !self.list().is_empty() {
            v.into()
        } else {
            String::new()
        }
    }

    /// Nome, sistema, peso e impronta.
    fn list(&self) -> Vec<(&'static str, &'static str, u64, String)> {
        let sums = self.read("SHA256SUMS").unwrap_or_default();
        let one = |(name, system)| {
            let size = std::fs::metadata(self.dir.as_ref()?.join(name)).ok().filter(|m| m.is_file())?.len();
            let sum = sums.lines().find_map(|l| {
                let (sum, n) = l.split_once(char::is_whitespace)?;
                let hex = sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit());
                (hex && n.trim().trim_start_matches('*') == name).then(|| sum.to_string())
            })?;
            Some((name, system, size, sum))
        };
        SYSTEMS.into_iter().filter_map(one).collect()
    }
}

pub(crate) async fn page(State(app): State<Arc<App>>) -> Response {
    let list = app.team.apps.list();
    let version = app.team.apps.version();
    let title = if version.is_empty() { "Rustrovo per computer".into() } else { format!("Rustrovo {version}") };
    let mut body = format!(
        "<!doctype html><html lang=it><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
<title>{title}</title><style>body{{font:16px system-ui;max-width:40rem;margin:3rem auto;padding:0 1rem}}\
code{{font-size:12px;overflow-wrap:anywhere;opacity:.7}}li{{margin:1rem 0}}@media(prefers-color-scheme:dark){{\
body{{background:#1b1b1f;color:#eee}}a{{color:#a6b0ff}}}}</style><h1>{title}</h1>"
    );
    if list.is_empty() {
        body += "<p>Su questo server non c'è ancora l'app da scaricare: chiedila a chi lo gestisce.";
        return (StatusCode::NOT_FOUND, Html(body)).into_response();
    }
    body += "<ul>";
    for (name, system, size, sum) in list {
        body +=
            &format!("<li><a href=\"/app/{name}\">{system}</a>, {} MB<br><code>{sum}</code>", size.div_ceil(1 << 20));
    }
    body += "</ul><p>Il codice sotto ogni file è la sua impronta SHA-256.";
    Html(body).into_response()
}

pub(crate) async fn file(State(app): State<Arc<App>>, Path(name): Path<String>) -> Response {
    let known = app.team.apps.list().into_iter().find(|f| f.0 == name);
    let Some(((name, _, size, _), dir)) = known.zip(app.team.apps.dir.as_ref()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(f) = tokio::fs::File::open(dir.join(name)).await else { return StatusCode::NOT_FOUND.into_response() };
    let head = [
        ("content-type", "application/octet-stream".to_string()),
        ("content-length", size.to_string()),
        ("content-disposition", format!("attachment; filename=\"{name}\"")),
        ("x-content-type-options", "nosniff".into()),
        ("cache-control", "no-cache".into()),
    ];
    (head, Body::from_stream(tokio_util::io::ReaderStream::new(f))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_i_file_della_release_con_la_loro_impronta() {
        let dir = std::env::temp_dir().join(format!("apps-{:x}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = Apps::new(&crate::Config { apps: Some(dir.clone()), ..Default::default() });
        assert_eq!((a.version().as_str(), a.list().len()), ("", 0));
        let w = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
        w("versione.txt", "v0.4.0\n");
        w("proj-win-amd64.zip", "zip");
        w("proj-linux-amd64.tar.gz", "tar");
        assert_eq!(a.version(), "", "senza impronte non si offre nulla");
        w(
            "SHA256SUMS",
            &format!("{}  proj-win-amd64.zip\nnon-una-impronta  proj-linux-amd64.tar.gz\n", "a".repeat(64)),
        );
        assert_eq!(a.version(), "0.4.0");
        assert_eq!(a.list(), [("proj-win-amd64.zip", "Windows", 3, "a".repeat(64))]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
