//! HTTPS senza proxy davanti, per esempio col certificato di Tailscale.

use axum::serve::Listener;
use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
use std::io::{Error, Result};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::{net::TcpStream, task::JoinSet};
use tokio_rustls::{server::TlsStream, TlsAcceptor};

/// Chi si collega e tace non deve occupare il posto a lungo.
const HANDSHAKE: Duration = Duration::from_secs(10);
const MAX_HANDSHAKES: usize = 1024;
/// Ogni quanto rileggere i file: un certificato rinnovato vale senza riavviare.
const RELOAD: Duration = Duration::from_secs(60);

/// Certificato e chiave, in formato PEM.
#[derive(Clone, Debug)]
pub struct Files {
    pub cert: PathBuf,
    pub key: PathBuf,
}

impl Files {
    /// Con `ring`, come il client.
    #[allow(deprecated)]
    fn load(&self) -> Result<TlsAcceptor> {
        let bad = |path: &PathBuf, e: &dyn std::fmt::Display| Error::other(format!("{}: {e}", path.display()));
        let certs =
            CertificateDer::pem_file_iter(&self.cert).and_then(|c| c.collect::<std::result::Result<Vec<_>, _>>());
        let certs = certs.map_err(|e| bad(&self.cert, &e))?;
        let key = PrivateKeyDer::from_pem_file(&self.key).map_err(|e| bad(&self.key, &e))?;
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(Error::other)?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| bad(&self.cert, &e))?;
        Ok(TlsAcceptor::from(Arc::new(cfg)))
    }
}

pub(crate) struct Tls<L> {
    inner: L,
    files: Files,
    acceptor: TlsAcceptor,
    loaded: Instant,
    /// In parallelo: uno lento non ferma gli altri.
    pending: JoinSet<Option<(TlsStream<TcpStream>, SocketAddr)>>,
}

impl<L> Tls<L> {
    pub fn new(inner: L, files: Files) -> Result<Self> {
        let acceptor = files.load()?;
        Ok(Tls { inner, files, acceptor, loaded: Instant::now(), pending: JoinSet::new() })
    }

    fn reload(&mut self) {
        self.loaded = Instant::now();
        match self.files.load() {
            Ok(a) => self.acceptor = a,
            // Magari è a metà del rinnovo: intanto vale quello di prima.
            Err(e) => eprintln!("Certificato non riletto, resta il precedente: {e}"),
        }
    }
}

impl<L: Listener<Io = TcpStream, Addr = SocketAddr>> Listener for Tls<L> {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, SocketAddr) {
        loop {
            tokio::select! {
                (tcp, addr) = self.inner.accept(), if self.pending.len() < MAX_HANDSHAKES => {
                    if self.loaded.elapsed() > RELOAD {
                        self.reload();
                    }
                    let handshake = self.acceptor.accept(tcp);
                    self.pending.spawn(async move {
                        Some((tokio::time::timeout(HANDSHAKE, handshake).await.ok()?.ok()?, addr))
                    });
                }
                Some(done) = self.pending.join_next() => {
                    if let Ok(Some(ready)) = done {
                        return ready;
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> Result<SocketAddr> {
        self.inner.local_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_rinnovo_a_meta_non_spegne_il_server() {
        let dir = std::env::temp_dir().join(format!("relay-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = Files { cert: dir.join("c.pem"), key: dir.join("k.pem") };
        let make = || rcgen::generate_simple_self_signed(["localhost".into()]).unwrap();
        let (old, new) = (make(), make());
        std::fs::write(&files.cert, old.cert.pem()).unwrap();
        std::fs::write(&files.key, old.signing_key.serialize_pem()).unwrap();
        let mut tls = Tls::new((), files.clone()).unwrap();
        let first = Arc::as_ptr(tls.acceptor.config());
        std::fs::write(&files.cert, new.cert.pem()).unwrap();
        tls.reload();
        assert_eq!(first, Arc::as_ptr(tls.acceptor.config()), "certificato e chiave non si corrispondono");
        std::fs::write(&files.key, new.signing_key.serialize_pem()).unwrap();
        tls.reload();
        assert_ne!(first, Arc::as_ptr(tls.acceptor.config()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
