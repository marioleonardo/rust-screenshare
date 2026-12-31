//! Le conversazioni e la loro cifratura completa, uguali per app e browser: il server passa e conserva i messaggi senza poterli leggere.
//!
//! Ogni persona ha una chiave sola, ricavata dal suo codice di recupero: chi lo scrive su un
//! computer nuovo rilegge tutto. Ogni messaggio ha una chiave propria, chiusa per ogni persona con
//! X25519 e firmata con Ed25519. Se qualcuno ruba il codice legge anche il passato.

mod ring;
pub mod talk;

pub use ring::{Mystery, Ring, Standing};

use base64::{prelude::BASE64_URL_SAFE_NO_PAD as B64, Engine};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use video::chat::Sealed;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, Zeroizing};

/// Senza I, L, O e U: non si confondono leggendoli.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE: usize = 20;
/// I messaggi si allungano a multipli di questo: la lunghezza vera non si vede.
const PAD: usize = 256;
/// I file si chiudono a pezzi, così non serve tenerli interi in memoria.
pub const CHUNK: usize = 1 << 20;
pub const EXTRA: usize = 16;

pub type Result<T> = std::result::Result<T, String>;

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("numeri casuali del sistema");
    b
}

/// Un codice nuovo: otto gruppi di quattro caratteri, con un controllo contro gli errori di battitura.
pub fn new_code() -> String {
    let mut b: [u8; CODE] = random();
    b[CODE - 1] = check(&b);
    let mut n = b.iter().flat_map(|v| (0..8).rev().map(move |i| v >> i & 1));
    let mut out = String::new();
    for i in 0..CODE * 8 / 5 {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        let v = (0..5).fold(0, |a, _| a << 1 | n.next().unwrap() as usize);
        out.push(LETTERS[v] as char);
    }
    b.zeroize();
    out
}

fn check(b: &[u8; CODE]) -> u8 {
    Sha256::digest(&b[..CODE - 1])[0]
}

/// La chiave di una persona.
#[derive(Clone)]
pub struct Keys {
    sign: SigningKey,
    open: StaticSecret,
}

impl Keys {
    /// None se il codice è scritto male.
    pub fn from_code(code: &str) -> Option<Keys> {
        let mut bits = Zeroizing::new(Vec::with_capacity(CODE * 8));
        for c in code.chars().filter(|c| c.is_ascii_alphanumeric()) {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let v = LETTERS.iter().position(|l| *l as char == c)?;
            bits.extend((0..5).rev().map(|i| (v >> i & 1) as u8));
        }
        if bits.len() != CODE * 8 {
            return None;
        }
        let mut b = Zeroizing::new([0u8; CODE]);
        bits.chunks(8).zip(b.iter_mut()).for_each(|(c, b)| *b = c.iter().fold(0, |a, v| a << 1 | v));
        if b[CODE - 1] != check(&b) {
            return None;
        }
        let k = hkdf::Hkdf::<Sha256>::new(Some(b"rustrovo"), &b[..CODE - 1]);
        let part = |what: &[u8]| {
            let mut o = Zeroizing::new([0u8; 32]);
            k.expand(what, o.as_mut()).expect("32 byte");
            o
        };
        Some(Keys { sign: SigningKey::from_bytes(&part(b"firma 1")), open: StaticSecret::from(*part(b"apri 1")) })
    }

    /// Quella da dare a tutti.
    pub fn public(&self) -> String {
        let open = PublicKey::from(&self.open);
        B64.encode([self.sign.verifying_key().to_bytes(), *open.as_bytes()].concat())
    }
}

fn split(public: &str) -> Result<(VerifyingKey, PublicKey)> {
    let bad = || "chiave non valida".to_string();
    let b: [u8; 64] = B64.decode(public).ok().and_then(|b| b.try_into().ok()).ok_or_else(bad)?;
    let sign = VerifyingKey::from_bytes(b[..32].try_into().unwrap()).map_err(|_| bad())?;
    if sign.is_weak() {
        return Err(bad());
    }
    Ok((sign, PublicKey::from(<[u8; 32]>::try_from(&b[32..]).unwrap())))
}

pub fn valid(public: &str) -> bool {
    split(public).is_ok()
}

fn cipher(key: &[u8; 32]) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new(&(*key).into())
}

/// Le chiavi di sotto si usano una volta sola: il contatore può partire da zero.
const ZERO: [u8; 24] = [0; 24];

fn nonce(n: [u8; 24]) -> XNonce {
    n.into()
}

fn wrap_key(shared: &[u8; 32], once: &PublicKey, to: &PublicKey) -> Zeroizing<[u8; 32]> {
    let salt = [once.as_bytes().as_slice(), to.as_bytes()].concat();
    let mut o = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(Some(&salt), shared).expand(b"messaggio 1", o.as_mut()).expect("32 byte");
    o
}

/// Tutto quello che la firma copre. Le lunghezze evitano che pezzi diversi si confondano.
fn signed(context: &str, s: &Sealed) -> Vec<u8> {
    let mut h = Sha256::new();
    let mut add = |b: &[u8]| {
        h.update((b.len() as u64).to_le_bytes());
        h.update(b);
    };
    add(b"rustrovo messaggio 1");
    add(context.as_bytes());
    add(s.key.as_bytes());
    add(s.data.as_bytes());
    add(s.about.as_deref().unwrap_or("").as_bytes());
    add(s.file.as_deref().unwrap_or("").as_bytes());
    add(&[s.letter as u8, s.about.is_some() as u8, s.file.is_some() as u8]);
    for (who, k) in &s.to {
        add(who.as_bytes());
        add(k.as_bytes());
    }
    h.finalize().to_vec()
}

/// Quello che il server deve vedere per fare il suo lavoro.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub about: Option<String>,
    pub file: Option<String>,
    pub letter: bool,
}

/// Chiude `plain` per alcune persone: `tag` e chiave pubblica. `context` lega il messaggio a chi
/// scrive, a chi e al suo numero: altrove non si apre.
pub fn seal(me: &Keys, context: &str, to: &[(String, String)], plain: &[u8], seen: Seen) -> Result<Sealed> {
    let key = Zeroizing::new(random::<32>());
    let once = StaticSecret::from(random::<32>());
    let public = PublicKey::from(&once);
    let mut wraps = Vec::with_capacity(to.len());
    for (tag, k) in to {
        let theirs = split(k)?.1;
        let shared = once.diffie_hellman(&theirs);
        if !shared.was_contributory() {
            return Err("chiave non valida".into());
        }
        let kek = wrap_key(shared.as_bytes(), &public, &theirs);
        let w = cipher(&kek).encrypt(&nonce(ZERO), key.as_slice()).map_err(|_| "cifratura non riuscita")?;
        wraps.push((tag.clone(), B64.encode(w)));
    }
    // Gli spazi in fondo al JSON non cambiano nulla.
    let mut padded = Zeroizing::new(plain.to_vec());
    padded.resize(plain.len().next_multiple_of(PAD), b' ');
    let p = Payload { msg: &padded, aad: context.as_bytes() };
    let data = cipher(&key).encrypt(&nonce(ZERO), p).map_err(|_| "cifratura non riuscita")?;
    let mut s = Sealed {
        key: B64.encode(public.as_bytes()),
        to: wraps,
        data: B64.encode(data),
        sign: String::new(),
        about: seen.about,
        file: seen.file,
        letter: seen.letter,
    };
    s.sign = B64.encode(me.sign.sign(&signed(context, &s)).to_bytes());
    Ok(s)
}

/// Apre un messaggio, solo se lo ha davvero scritto chi ha la chiave `from`.
pub fn open(me: &Keys, tag: &str, context: &str, from: &str, s: &Sealed) -> Result<Vec<u8>> {
    let sign = B64.decode(&s.sign).ok().and_then(|b| Signature::from_slice(&b).ok()).ok_or("firma non valida")?;
    split(from)?.0.verify_strict(&signed(context, s), &sign).map_err(|_| "firma non valida")?;
    let once: [u8; 32] = B64.decode(&s.key).ok().and_then(|b| b.try_into().ok()).ok_or("chiave non valida")?;
    let once = PublicKey::from(once);
    let shared = me.open.diffie_hellman(&once);
    let kek = wrap_key(shared.as_bytes(), &once, &PublicKey::from(&me.open));
    let mine = s.to.iter().filter(|w| w.0 == tag).filter_map(|w| B64.decode(&w.1).ok());
    let key = mine.into_iter().find_map(|w| cipher(&kek).decrypt(&nonce(ZERO), w.as_slice()).ok());
    let key = Zeroizing::new(key.ok_or("questo messaggio non è per la tua chiave")?);
    let key: &[u8; 32] = key.as_slice().try_into().map_err(|_| "chiave non valida")?;
    let data = B64.decode(&s.data).map_err(|_| "messaggio rovinato")?;
    let p = Payload { msg: &data, aad: context.as_bytes() };
    cipher(key).decrypt(&nonce(ZERO), p).map_err(|_| "messaggio rovinato".into())
}

/// Trenta cifre uguali per tutti e due, da confrontare a voce.
pub fn compare(a: &str, b: &str) -> String {
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let mut h = Sha256::digest(format!("rustrovo confronto 1\n{a}\n{b}"));
    // Rallenta chi cerca una chiave con le stesse cifre.
    for _ in 0..20_000 {
        h = Sha256::digest(h);
    }
    let group = |i: usize| {
        let v = h[i * 5..i * 5 + 5].iter().fold(0u64, |a, b| a << 8 | *b as u64);
        format!("{:05}", v % 100_000)
    };
    (0..6).map(group).collect::<Vec<_>>().join(" ")
}

/// Chiude o apre un file, un pezzo alla volta.
pub struct FileKey {
    cipher: XChaCha20Poly1305,
    n: u64,
}

pub fn new_file_key() -> String {
    B64.encode(random::<32>())
}

impl FileKey {
    pub fn new(key: &str) -> Result<FileKey> {
        let k: [u8; 32] = B64.decode(key).ok().and_then(|b| b.try_into().ok()).ok_or("chiave del file non valida")?;
        Ok(FileKey { cipher: cipher(&k), n: 0 })
    }

    /// L'ultimo pezzo è segnato: un file troncato o rimescolato non si apre.
    fn next(&mut self, last: bool) -> XNonce {
        let mut b = ZERO;
        b[..8].copy_from_slice(&self.n.to_le_bytes());
        b[8] = last as u8;
        self.n += 1;
        nonce(b)
    }

    /// Pezzi da `CHUNK` byte, tranne l'ultimo.
    pub fn seal(&mut self, part: &[u8], last: bool) -> Result<Vec<u8>> {
        let n = self.next(last);
        self.cipher.encrypt(&n, part).map_err(|_| "cifratura non riuscita".into())
    }

    /// Pezzi da `CHUNK + EXTRA` byte, tranne l'ultimo.
    pub fn open(&mut self, part: &[u8], last: bool) -> Result<Vec<u8>> {
        let n = self.next(last);
        self.cipher.decrypt(&n, part).map_err(|_| "il file è rovinato".into())
    }
}

/// Tutto insieme, per i file piccoli.
pub fn seal_file(key: &str, data: &[u8]) -> Result<Vec<u8>> {
    run(key, data, CHUNK, FileKey::seal)
}

pub fn open_file(key: &str, data: &[u8]) -> Result<Vec<u8>> {
    run(key, data, CHUNK + EXTRA, FileKey::open)
}

fn run(key: &str, data: &[u8], size: usize, f: fn(&mut FileKey, &[u8], bool) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    let mut k = FileKey::new(key)?;
    let mut out = Vec::with_capacity(data.len() + EXTRA);
    let mut parts = data.chunks(size).peekable();
    if parts.peek().is_none() {
        return f(&mut k, &[], true);
    }
    while let Some(p) = parts.next() {
        out.extend(f(&mut k, p, parts.peek().is_none())?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person() -> Keys {
        Keys::from_code(&new_code()).unwrap()
    }

    fn list(all: &[(&str, &Keys)]) -> Vec<(String, String)> {
        all.iter().map(|(t, k)| (t.to_string(), k.public())).collect()
    }

    #[test]
    fn codice_di_recupero() {
        let c = new_code();
        assert_eq!((c.len(), c.matches('-').count()), (39, 7));
        let k = Keys::from_code(&c).unwrap().public();
        let messy = c.to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l");
        assert_eq!(Keys::from_code(&messy).unwrap().public(), k);
        // Il controllo è di un byte: qualche errore può passare, ma non dà mai la chiave giusta.
        let wrong = LETTERS.iter().filter(|l| **l != c.as_bytes()[0]);
        let missed: Vec<_> = wrong.filter_map(|l| Keys::from_code(&format!("{}{}", *l as char, &c[1..]))).collect();
        assert!(missed.len() < 5 && missed.iter().all(|m| m.public() != k), "un errore di battitura si vede");
        assert!(Keys::from_code(&c[1..]).is_none() && Keys::from_code("").is_none());
        assert_ne!(k, person().public());
    }

    #[test]
    fn si_apre_solo_a_chi_e_destinato() {
        let (anna, bruno, altro) = (person(), person(), person());
        let to = list(&[("a", &anna), ("b", &bruno)]);
        let s = seal(&anna, "a>b 1", &to, b"{\"x\":1}", Seen { letter: true, ..Seen::default() }).unwrap();
        for (k, t) in [(&anna, "a"), (&bruno, "b")] {
            let o = open(k, t, "a>b 1", &anna.public(), &s).unwrap();
            assert_eq!((o.len(), String::from_utf8(o).unwrap().trim_end()), (PAD, "{\"x\":1}"));
        }
        assert!(open(&altro, "b", "a>b 1", &anna.public(), &s).is_err());
        assert!(open(&bruno, "b", "a>b 2", &anna.public(), &s).is_err(), "spostato altrove");
        assert!(open(&bruno, "b", "a>b 1", &altro.public(), &s).is_err(), "firma di un altro");
        let changed: [fn(&mut Sealed); 6] = [
            |s| s.file = Some("f".into()),
            |s| s.about = Some("9".into()),
            |s| s.letter = false,
            |s| s.data.replace_range(3..4, if &s.data[3..4] == "A" { "B" } else { "A" }),
            |s| s.to.truncate(1),
            |s| s.key = B64.encode([0; 32]),
        ];
        for f in changed {
            let mut t = s.clone();
            f(&mut t);
            assert!(open(&bruno, "b", "a>b 1", &anna.public(), &t).is_err());
        }
        // Una chiave che rende tutto prevedibile non si accetta.
        let weak = B64.encode([anna.sign.verifying_key().to_bytes(), [0; 32]].concat());
        assert!(seal(&anna, "", &[("b".into(), weak)], b"", Seen::default()).is_err());
        assert!(!valid("abc") && valid(&anna.public()));
    }

    #[test]
    fn cifre_da_confrontare() {
        let (a, b, c) = (person().public(), person().public(), person().public());
        assert_eq!(compare(&a, &b), compare(&b, &a));
        assert_ne!(compare(&a, &b), compare(&a, &c));
        assert_eq!(compare(&a, &b).len(), 35);
    }

    #[test]
    fn file_a_pezzi() {
        let key = new_file_key();
        for n in [0, 1, CHUNK, CHUNK + 1, CHUNK * 2 + 7] {
            let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
            let s = seal_file(&key, &data).unwrap();
            assert_eq!(s.len(), n + EXTRA * n.div_ceil(CHUNK).max(1));
            assert!(open_file(&key, &s).unwrap() == data);
            assert!(open_file(&key, &s[..s.len() - 1]).is_err());
            if n > CHUNK {
                assert!(open_file(&key, &s[..CHUNK + EXTRA]).is_err(), "troncato a un pezzo intero");
            }
            assert!(open_file(&new_file_key(), &s).is_err());
        }
    }
}
