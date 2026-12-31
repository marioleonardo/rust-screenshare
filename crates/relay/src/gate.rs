//! Limiti per indirizzo: PIN sbagliati e collegamenti che non si sono ancora presentati.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_FAILURES: u32 = 10;
const LOCKOUT: Duration = Duration::from_secs(60);
/// Collegamenti ancora anonimi, per indirizzo e in tutto. Chi trasmette può mandare messaggi
/// grandi, quindi ha un limite più stretto.
const VIEWERS: (usize, usize) = (512, 4096);
const PUBLISHERS: (usize, usize) = (4, 64);

#[derive(Default)]
pub struct Gate {
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
    waiting: Mutex<HashMap<(IpAddr, bool), usize>>,
    turns: Mutex<HashMap<IpAddr, Arc<tokio::sync::Mutex<()>>>>,
}

pub struct Pass {
    gate: Arc<Gate>,
    key: (IpAddr, bool),
}

impl Pass {
    pub fn locked(&self) -> bool {
        self.gate.locked(self.key.0)
    }

    pub fn failed(&self) {
        self.gate.failed(self.key.0);
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let mut w = self.gate.waiting.lock().unwrap();
        if let Some(n) = w.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                w.remove(&self.key);
            }
        }
    }
}

/// Con IPv6 una sola persona ha miliardi di indirizzi: conta la rete, che di solito è una /56.
pub fn network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v) => IpAddr::V6((u128::from(v) >> 72 << 72).into()),
        v4 => v4,
    }
}

impl Gate {
    pub fn locked(&self, ip: IpAddr) -> bool {
        let mut f = self.failures.lock().unwrap();
        f.retain(|_, (_, t)| t.elapsed() < LOCKOUT);
        f.get(&ip).is_some_and(|(n, _)| *n >= MAX_FAILURES)
    }

    pub fn failed(&self, ip: IpAddr) {
        let mut f = self.failures.lock().unwrap();
        let e = f.entry(ip).or_insert((0, Instant::now()));
        *e = (e.0 + 1, Instant::now());
    }

    /// Da tenere finché chi si collega non si è presentato.
    pub fn enter(self: &Arc<Self>, ip: IpAddr, publisher: bool) -> Option<Pass> {
        let (each, all) = if publisher { PUBLISHERS } else { VIEWERS };
        let mut w = self.waiting.lock().unwrap();
        let total: usize = w.iter().filter(|(k, _)| k.1 == publisher).map(|(_, n)| n).sum();
        let n = w.entry((ip, publisher)).or_default();
        if *n >= each || total >= all {
            return None;
        }
        *n += 1;
        Some(Pass { gate: self.clone(), key: (ip, publisher) })
    }

    /// Un controllo alla volta per indirizzo, quando la risposta arriva da un altro server:
    /// tanti tentativi insieme altrimenti passerebbero prima di essere contati.
    pub fn turn(&self, ip: IpAddr) -> Arc<tokio::sync::Mutex<()>> {
        let mut t = self.turns.lock().unwrap();
        t.retain(|_, m| Arc::strong_count(m) > 1);
        t.entry(ip).or_default().clone()
    }
}
