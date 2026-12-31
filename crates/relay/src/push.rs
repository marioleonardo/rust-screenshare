//! Gli avvisi a pagina chiusa: passano dal servizio del browser, che li trasporta senza poterli leggere.
//! Cifratura RFC 8291, firma del server RFC 8292.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use futures_util::StreamExt;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, ECDH_P256};
use ring::hkdf::{Salt, HKDF_SHA256};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING as ES256};
use serde::Serialize;
use std::path::Path;
use std::time::Duration;
use video::look::{About, Note};
use video::team::Push;

/// Solo questi: altrimenti chiunque potrebbe far chiamare al server un indirizzo a sua scelta.
const SERVICES: [&str; 4] =
    ["fcm.googleapis.com", ".push.services.mozilla.com", ".push.apple.com", ".notify.windows.com"];
const RECORD: u32 = 4096;

/// Un avviso da mandare a un browser.
#[derive(Clone)]
pub struct Bell {
    pub to: Push,
    pub note: Note,
    /// La conversazione da aprire.
    pub with: String,
}

#[derive(Serialize)]
struct Page<'a> {
    title: &'a str,
    text: &'a str,
    with: &'a str,
}

pub struct Pusher {
    http: reqwest::Client,
    key: EcdsaKeyPair,
    /// Quella che il browser vuole vedere.
    pub public: String,
    also: Option<String>,
}

fn known(url: &str, also: Option<&str>) -> bool {
    if also.is_some_and(|a| url.starts_with(a)) {
        return true;
    }
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    let Some(host) = u.host_str() else { return false };
    let ours = |s: &&str| if s.starts_with('.') { host.ends_with(*s) } else { host == *s };
    u.scheme() == "https" && u.port().is_none() && u.username().is_empty() && SERVICES.iter().any(ours)
}

/// Quello che ha mandato il browser ha senso.
pub fn valid(p: &Push, also: Option<&str>) -> bool {
    let long = |t: &str, n: usize| B64.decode(t).is_ok_and(|b| b.len() == n);
    p.url.len() <= 1024 && p.site.len() <= 256 && known(&p.url, also) && long(&p.key, 65) && long(&p.auth, 16)
}

struct Len(usize);

impl ring::hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn expand(salt: &[u8], from: &[u8], info: &[&[u8]], out: &mut [u8]) {
    let prk = Salt::new(HKDF_SHA256, salt).extract(from);
    prk.expand(info, Len(out.len())).and_then(|o| o.fill(out)).expect("misure giuste");
}

/// `shared`: il segreto comune tra le due chiavi.
fn seal(shared: &[u8], theirs: &[u8], ours: &[u8], auth: &[u8], salt: &[u8; 16], text: &[u8]) -> Vec<u8> {
    let (mut ikm, mut key, mut nonce) = ([0; 32], [0; 16], [0; 12]);
    expand(auth, shared, &[b"WebPush: info\0", theirs, ours], &mut ikm);
    expand(salt, &ikm, &[b"Content-Encoding: aes128gcm\0"], &mut key);
    expand(salt, &ikm, &[b"Content-Encoding: nonce\0"], &mut nonce);
    let mut data = text.to_vec();
    data.push(2);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key).expect("16 byte"));
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data).expect("testo corto");
    let mut out = salt.to_vec();
    out.extend(RECORD.to_be_bytes());
    out.push(ours.len() as u8);
    out.extend(ours);
    out.extend(data);
    out
}

fn encrypt(p: &Push, text: &[u8]) -> Option<Vec<u8>> {
    let (theirs, auth) = (B64.decode(&p.key).ok()?, B64.decode(&p.auth).ok()?);
    let mine = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).ok()?;
    let ours = mine.compute_public_key().ok()?;
    let to = UnparsedPublicKey::new(&ECDH_P256, &theirs);
    agree_ephemeral(mine, &to, |shared| seal(shared, &theirs, ours.as_ref(), &auth, &rand::random(), text)).ok()
}

/// La chiave del server. Va tenuta: se cambia, i browser devono iscriversi di nuovo.
fn pair(data: Option<&Path>) -> Option<EcdsaKeyPair> {
    let (rng, file) = (SystemRandom::new(), data.map(|d| d.join("push.key")));
    if let Some(old) = file.as_ref().and_then(|f| std::fs::read(f).ok()) {
        if let Ok(k) = EcdsaKeyPair::from_pkcs8(&ES256, &old, &rng) {
            return Some(k);
        }
    }
    let new = EcdsaKeyPair::generate_pkcs8(&ES256, &rng).ok()?;
    if let Some(f) = file {
        if let Err(e) = private(&f, new.as_ref()) {
            eprintln!("la chiave degli avvisi non si salva: {e}");
        }
    }
    EcdsaKeyPair::from_pkcs8(&ES256, new.as_ref(), &rng).ok()
}

/// La legge solo chi fa girare il server.
pub(crate) fn private(to: &Path, data: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))?;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(to)?, data)
}

impl Pusher {
    pub fn new(data: Option<&Path>, also: Option<String>) -> Option<Pusher> {
        crate::client::tls();
        let key = pair(data)?;
        let public = B64.encode(key.public_key().as_ref());
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .ok()?;
        Some(Pusher { http, key, public, also })
    }

    pub fn valid(&self, p: &Push) -> bool {
        valid(p, self.also.as_deref())
    }

    /// Dice al servizio chi siamo, per dodici ore al massimo.
    fn pass(&self, p: &Push) -> Option<String> {
        let to = reqwest::Url::parse(&p.url).ok()?.origin().ascii_serialization();
        let until = crate::team::now() / 1000 + 12 * 3600;
        let claims = serde_json::json!({ "aud": to, "exp": until, "sub": p.site });
        let body = format!("{}.{}", B64.encode(r#"{"typ":"JWT","alg":"ES256"}"#), B64.encode(claims.to_string()));
        let sign = self.key.sign(&SystemRandom::new(), body.as_bytes()).ok()?;
        Some(format!("vapid t={body}.{}, k={}", B64.encode(sign), self.public))
    }

    /// Falso se quel browser non è più iscritto.
    async fn send(&self, b: &Bell) -> bool {
        let page = Page { title: &b.note.title, text: &b.note.text, with: &b.with };
        let data = serde_json::to_vec(&page).ok().and_then(|t| encrypt(&b.to, &t));
        let Some((data, pass)) = data.zip(self.pass(&b.to)) else { return false };
        // Una chiamata persa da un minuto non interessa più; un messaggio sì.
        let ttl = if b.note.about == About::Call { "45" } else { "86400" };
        let r = self
            .http
            .post(&b.to.url)
            .header("authorization", pass)
            .header("content-encoding", "aes128gcm")
            .header("content-type", "application/octet-stream")
            .header("ttl", ttl)
            .header("urgency", "high")
            .body(data);
        match r.send().await.map(|r| r.status().as_u16()) {
            Ok(404 | 410) => return false,
            Ok(200..300) => {}
            Ok(n) => eprintln!("avviso non accettato dal servizio del browser: {n}"),
            // L'errore non ripete l'indirizzo: è quello personale di un browser.
            Err(e) => eprintln!("avviso non spedito: {}", e.without_url()),
        }
        true
    }

    /// Li manda tutti, e restituisce gli indirizzi che non valgono più.
    pub async fn ring(&self, all: Vec<Bell>) -> Vec<String> {
        let send = |b: Bell| async move { (!self.send(&b).await).then_some(b.to.url) };
        futures_util::stream::iter(all).map(send).buffer_unordered(16).filter_map(|r| async { r }).collect().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cifra_come_dice_l_rfc() {
        let d = |t: &str| B64.decode(t).unwrap();
        // L'esempio dell'RFC 8291, riletto anche con un'altra libreria.
        let out = seal(
            &d("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"),
            &d("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &d("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"),
            &d("BTBZMqHH6r4Tts7J_aSIgg"),
            &d("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap(),
            b"When I grow up, I want to be a watermelon",
        );
        assert_eq!(B64.encode(out), "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN");
    }

    #[test]
    fn solo_i_servizi_dei_browser() {
        for ok in ["https://fcm.googleapis.com/fcm/send/x", "https://web.push.apple.com/x"] {
            assert!(known(ok, None), "{ok}");
        }
        for no in [
            "http://fcm.googleapis.com/x",
            "https://fcm.googleapis.com.example.com/x",
            "https://fcm.googleapis.com@example.com/x",
            "https://fcm.googleapis.com:8443/x",
            "https://example.com/web.push.apple.com",
            "https://127.0.0.1/x",
            "file:///etc/passwd",
        ] {
            assert!(!known(no, None), "{no}");
        }
    }
}
