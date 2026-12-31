//! Il portachiavi di una persona: la sua chiave, quelle degli altri e quali conversazioni vanno cifrate.
//! Lo usano allo stesso modo l'app e il browser.

use crate::talk::Thread;
use crate::{compare, open, seal, Keys, Result, Seen};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use video::chat::{is_group, Body, Office, Said, Wishes, EVERYONE};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ring {
    me: String,
    /// Le chiavi già viste di ognuno; vale l'ultima. Una nuova va approvata.
    known: BTreeMap<String, Vec<String>>,
    /// Chi ha mostrato una chiave diversa, in attesa che qualcuno la approvi.
    changed: BTreeMap<String, String>,
    /// Conversazioni cifrate almeno una volta: qui non si torna in chiaro nemmeno se lo dice il server.
    sealed: BTreeSet<String>,
    /// «Cifra tutte», scelto qui: il server non la può spegnere.
    all: bool,
    /// Chi legge le room cifrate, e chi si è aggiunto senza che lo si sia ancora visto.
    readers: BTreeMap<String, BTreeSet<String>>,
    fresh: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip)]
    keys: Option<Keys>,
    /// Messaggi già aperti: rileggere una conversazione lunga non deve rifare tutti i conti.
    #[serde(skip)]
    opened: RefCell<HashMap<String, Body>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Non si è ancora sentito il server.
    Unknown,
    /// Nessuna chiave, qui o altrove.
    Missing,
    /// C'è qui ma il server non la conosce.
    Unpublished,
    /// Tutto a posto.
    Ready,
    /// È stata fatta altrove: qui serve quel codice.
    Elsewhere,
}

/// Perché un messaggio non si legge.
#[derive(Clone, Debug, PartialEq)]
pub enum Mystery {
    /// Qui manca il codice di recupero.
    NoKey,
    Broken(String),
}

fn context(from: &str, to: &str, id: &str) -> String {
    format!("{from}\n{to}\n{id}")
}

impl Ring {
    pub fn new(me: &str) -> Ring {
        Ring { me: me.into(), ..Ring::default() }
    }

    /// Il codice è scritto bene e adesso si usa.
    pub fn unlock(&mut self, code: &str) -> bool {
        self.opened.take();
        self.keys = Keys::from_code(code);
        self.keys.is_some()
    }

    pub fn lock(&mut self) {
        self.opened.take();
        self.keys = None;
    }

    pub fn public(&self) -> Option<String> {
        self.keys.as_ref().map(Keys::public)
    }

    /// Quello che il server sa di me: la mia chiave è quella di questo computer?
    pub fn standing(&self, o: &Office) -> Standing {
        let theirs = o.cards.iter().find(|c| c.tag == self.me).map_or("", |c| &c.key);
        match self.public() {
            _ if o.cards.is_empty() => Standing::Unknown,
            None if theirs.is_empty() => Standing::Missing,
            Some(k) if k == theirs => Standing::Ready,
            Some(_) if theirs.is_empty() => Standing::Unpublished,
            _ => Standing::Elsewhere,
        }
    }

    /// Ricorda le chiavi viste per la prima volta. Vero se è cambiato qualcosa da salvare.
    pub fn learn(&mut self, o: &Office) -> bool {
        let all = |r: &Ring| (r.known.clone(), r.changed.clone(), r.sealed.clone(), r.readers.clone());
        let before = all(self);
        for c in
            o.cards.iter().chain(o.outside.iter().map(|x| &x.card)).filter(|c| c.tag != self.me && crate::valid(&c.key))
        {
            let k = self.known.entry(c.tag.clone()).or_default();
            if k.is_empty() {
                k.push(c.key.clone());
            }
            if k.last() == Some(&c.key) {
                self.changed.remove(&c.tag);
            } else {
                self.changed.insert(c.tag.clone(), c.key.clone());
            }
        }
        self.sealed.extend(o.sealed.iter().cloned());
        for g in o.groups.iter().filter(|g| !g.members.is_empty()) {
            if !self.must(o, &g.id) {
                continue;
            }
            let now: BTreeSet<String> = g.members.iter().filter(|m| **m != self.me).cloned().collect();
            if let Some(old) = self.readers.insert(g.id.clone(), now.clone()) {
                let new = self.fresh.entry(g.id.clone()).or_default();
                new.extend(now.difference(&old).cloned());
                new.retain(|m| now.contains(m));
            }
        }
        self.fresh.retain(|_, f| !f.is_empty());
        before != all(self)
    }

    /// Chi si è aggiunto a questa room cifrata e da adesso legge.
    pub fn fresh(&self, with: &str) -> Vec<String> {
        self.fresh.get(with).into_iter().flatten().cloned().collect()
    }

    pub fn noted(&mut self, with: &str) {
        self.fresh.remove(with);
    }

    /// Tutte cifrate, per quanto ne sa questo computer.
    pub fn all(&self, o: &Office) -> bool {
        self.all || o.mine.seal_all
    }

    /// Una scelta fatta qui vale subito qui, qualunque cosa risponda il server.
    pub fn choose(&mut self, o: &mut Office, f: impl FnOnce(&mut Wishes)) -> Wishes {
        let old = Wishes { seal_all: self.all(o), ..o.mine.clone() };
        o.mine = old.clone();
        f(&mut o.mine);
        if o.mine.seal_all != old.seal_all {
            self.all = o.mine.seal_all;
        }
        self.sealed.extend(o.mine.seal.iter().filter(|s| !old.seal.contains(s)).cloned());
        o.mine.clone()
    }

    /// Chi ha cambiato chiave.
    pub fn changed(&self, tag: &str) -> bool {
        self.changed.contains_key(tag)
    }

    /// Si approva la chiave di cui si sono confrontate le cifre, non una arrivata nel frattempo.
    pub fn trust(&mut self, tag: &str, digits: &str) -> bool {
        if self.digits(tag).as_deref() != Some(digits) {
            return false;
        }
        if let Some(k) = self.changed.remove(tag) {
            self.known.entry(tag.into()).or_default().push(k);
        }
        true
    }

    /// Le cifre da confrontare a voce con questa persona.
    pub fn digits(&self, tag: &str) -> Option<String> {
        let theirs = self.changed.get(tag).or(self.known.get(tag)?.last())?;
        Some(compare(&self.public()?, theirs))
    }

    /// Le conversazioni da cui passa solo testo cifrato.
    pub fn must(&self, o: &Office, with: &str) -> bool {
        self.sealed.contains(with) || o.sealed.iter().any(|s| s == with) || self.wants(o, with)
    }

    /// Lo vuole chi usa questo computer. Il canale di tutti resta in chiaro, salvo regola del server.
    fn wants(&self, o: &Office, with: &str) -> bool {
        let open = with == EVERYONE || o.groups.iter().any(|g| g.id == with && g.members.is_empty());
        !open && (self.all || o.rules.seal != video::chat::Rule::Off && o.mine.seals(with))
    }

    /// Torna in chiaro qui, se nessuno chiede più il contrario.
    pub fn relax(&mut self, o: &Office, with: &str) -> bool {
        let free = !o.sealed.iter().any(|s| s == with) && !self.wants(o, with);
        free && self.sealed.remove(with)
    }

    fn readers(&self, o: &Office, with: &str) -> Vec<String> {
        let mut all: Vec<String> = match with {
            EVERYONE => o.cards.iter().map(|c| c.tag.clone()).collect(),
            g if is_group(g) => match o.groups.iter().find(|x| x.id == g) {
                Some(x) if !x.members.is_empty() => x.members.clone(),
                _ => o.cards.iter().map(|c| c.tag.clone()).collect(),
            },
            p => vec![p.into()],
        };
        all.push(self.me.clone());
        all.sort();
        all.dedup();
        all
    }

    /// Come va mandato: cifrato se la conversazione lo è, o se parla di un messaggio che lo era.
    pub fn dress(&self, o: &Office, t: Option<&Thread>, to: &str, id: &str, body: &Body) -> Result<Body> {
        let about = body.target().and_then(|x| t?.find(x)).is_some_and(|m| m.sealed);
        if about || self.must(o, to) {
            self.wrap(o, to, id, body)
        } else {
            Ok(body.clone())
        }
    }

    /// Chiude un messaggio per chi lo deve leggere. Nel team e nei gruppi chi non ha ancora una
    /// chiave resta fuori; in due, senza la sua chiave non si scrive.
    pub fn wrap(&self, o: &Office, to: &str, id: &str, body: &Body) -> Result<Body> {
        // Questi dicono solo di quale messaggio si parla.
        if matches!(body, Body::Seen { .. } | Body::Delete { .. } | Body::Pin { .. } | Body::Sealed(_)) {
            return Ok(body.clone());
        }
        let keys = self.keys.as_ref().ok_or("prima scrivi il tuo codice di recupero nelle impostazioni")?;
        let mut list = Vec::new();
        for tag in self.readers(o, to) {
            if self.changed.contains_key(&tag) {
                return Err("la chiave di una persona è cambiata: controllala prima di scrivere".into());
            }
            let key = if tag == self.me { self.public() } else { self.known.get(&tag).and_then(|k| k.last().cloned()) };
            match key {
                Some(k) => list.push((tag, k)),
                None if to == EVERYONE || is_group(to) => {}
                None => return Err("questa persona non ha ancora attivato la cifratura".into()),
            }
        }
        if list.len() < 2 && to != EVERYONE {
            return Err("nessuno ha ancora attivato la cifratura qui".into());
        }
        let plain = video::team::json(body);
        let seen =
            Seen { about: body.target().map(String::from), file: body.file().map(String::from), letter: body.letter() };
        seal(keys, &context(&self.me, to, id), &list, plain.as_bytes(), seen).map(Body::Sealed)
    }

    /// Restituisce il messaggio aperto; quelli in chiaro restano come sono.
    pub fn unwrap(&self, said: &Said) -> std::result::Result<Body, Mystery> {
        let Body::Sealed(s) = &said.body else { return Ok(said.body.clone()) };
        let keys = self.keys.as_ref().ok_or(Mystery::NoKey)?;
        let from = &said.from.tag;
        let context = context(from, &said.to, &said.id);
        let mark = format!("{context}\n{}\n{}", s.sign, s.key);
        if let Some(b) = self.opened.borrow().get(&mark) {
            return Ok(b.clone());
        }
        let own = if *from == self.me { self.public() } else { None };
        // Anche con le chiavi di prima: servono per rileggere il passato.
        let known = self.known.get(from).into_iter().flatten().rev().cloned();
        let mut last = "non conosco la chiave di chi scrive".to_string();
        for k in own.into_iter().chain(known) {
            match open(keys, &self.me, &context, &k, s) {
                Ok(b) => {
                    let text = String::from_utf8(b).map_err(|_| Mystery::Broken("messaggio rovinato".into()))?;
                    let body: Body = video::team::parse(&text).map_err(Mystery::Broken)?;
                    // Quello che il server vede deve corrispondere a quello che c'è dentro.
                    let same = body.target() == s.about.as_deref()
                        && body.file() == s.file.as_deref()
                        && body.letter() == s.letter;
                    let odd = matches!(body, Body::Sealed(_) | Body::Seen { .. });
                    if !same || odd {
                        return Err(Mystery::Broken("messaggio non valido".into()));
                    }
                    let mut all = self.opened.borrow_mut();
                    if all.len() > 50_000 {
                        all.clear();
                    }
                    all.insert(mark, body.clone());
                    return Ok(body);
                }
                Err(e) => last = e,
            }
        }
        Err(Mystery::Broken(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use video::chat::{Card, Contact, Group};

    fn office(all: &[&Ring]) -> Office {
        let card = |r: &&Ring| Card { tag: r.me.clone(), key: r.public().unwrap_or_default(), ..Card::default() };
        Office { cards: all.iter().map(card).collect(), ..Office::default() }
    }

    fn person(tag: &str) -> Ring {
        let mut r = Ring::new(tag);
        assert!(r.unlock(&crate::new_code()));
        r
    }

    fn said(from: &str, to: &str, id: &str, body: Body) -> Said {
        Said { id: id.into(), from: Contact { tag: from.into(), name: String::new() }, to: to.into(), at: 0, body }
    }

    #[test]
    fn conversazione_in_due() {
        let (mut a, mut b) = (person("a"), person("b"));
        let o = office(&[&a, &b]);
        assert!(a.learn(&o) && b.learn(&o) && !a.learn(&o));
        let w = a.wrap(&o, "b", "1", &Body::text("ciao Bruno")).unwrap();
        // Con uno spazio: "ciao" da solo può uscire per caso tra le lettere cifrate.
        assert!(!video::team::json(&w).contains("ciao Bruno"));
        let s = said("a", "b", "1", w);
        assert_eq!(b.unwrap(&s), Ok(Body::text("ciao Bruno")));
        assert_eq!(a.unwrap(&s), Ok(Body::text("ciao Bruno")), "chi scrive si rilegge");
        assert_eq!(a.digits("b"), b.digits("a"));
        // Il server non può farlo passare per un altro messaggio o un altro mittente.
        assert!(b.unwrap(&Said { id: "2".into(), ..s.clone() }).is_err());
        let react = a.wrap(&o, "b", "3", &Body::React { to: "1".into(), emoji: "👍".into() }).unwrap();
        assert_eq!(react.target(), Some("1"));
        b.lock();
        assert_eq!(b.unwrap(&s), Err(Mystery::NoKey));
    }

    #[test]
    fn una_chiave_cambiata_si_vede() {
        let (mut a, b) = (person("a"), person("b"));
        a.learn(&office(&[&a, &b]));
        let old = b.wrap(&office(&[&b]), EVERYONE, "1", &Body::text("prima")).unwrap();
        let mut false_b = person("b");
        let o = office(&[&a, &false_b]);
        assert!(a.learn(&o) && a.changed("b"));
        assert!(a.wrap(&o, "b", "2", &Body::text("x")).unwrap_err().contains("cambiata"));
        false_b.learn(&o);
        let new = false_b.wrap(&o, "a", "3", &Body::text("sono io")).unwrap();
        assert!(a.unwrap(&said("b", "a", "3", new.clone())).is_err(), "prima di approvarla non vale");
        let read = a.digits("b").unwrap();
        // Mentre si confrontano le cifre il server ne mette un'altra.
        let thief = person("b");
        a.learn(&office(&[&a, &thief]));
        assert!(!a.trust("b", &read) && a.changed("b"));
        a.learn(&o);
        assert!(a.trust("b", &read) && !a.changed("b"));
        assert_eq!(a.unwrap(&said("b", "a", "3", new)), Ok(Body::text("sono io")));
        // Il messaggio di prima non era per Anna, ma la firma vecchia vale ancora.
        assert!(matches!(a.unwrap(&said("b", EVERYONE, "1", old)), Err(Mystery::Broken(_))));
    }

    #[test]
    fn non_si_torna_in_chiaro_da_soli() {
        let mut a = person("a");
        let mut o = Office { sealed: vec!["b".into()], ..Office::default() };
        a.learn(&o);
        o.sealed.clear();
        assert!(a.must(&o, "b"), "il server non può spegnerla");
        assert!(a.relax(&o, "b") && !a.must(&o, "b"));
        o.mine = Wishes { seal_all: true, ..Wishes::default() };
        assert!(a.must(&o, "b") && !a.relax(&o, "b") && !a.must(&o, EVERYONE));
        assert!(a.wrap(&o, "b", "1", &Body::text("x")).unwrap_err().contains("non ha ancora"));
        // Scelto qui: il server che dice il contrario non conta, chi usa il computer sì.
        let mut o = Office::default();
        assert!(a.choose(&mut o, |w| w.seal.push("c".into())).seal == ["c"]);
        a.choose(&mut o, |w| w.seal_all = true);
        o = Office::default();
        assert!(a.must(&o, "b") && a.must(&o, "c") && a.choose(&mut o, |w| w.mute.push("b".into())).seal_all);
        assert!(!a.choose(&mut o, |w| w.seal_all = false).seal_all && !a.must(&o, "b") && a.must(&o, "c"));
    }

    #[test]
    fn chi_si_aggiunge_a_una_room_cifrata_si_vede() {
        let mut a = person("a");
        let id = format!("g{}", "0".repeat(32));
        let mut o = Office { sealed: vec![id.clone()], ..Office::default() };
        let mut see = |a: &mut Ring, all: &[&str]| {
            let members = all.iter().map(|m| m.to_string()).collect();
            o.groups = vec![Group { id: id.clone(), members, ..Group::default() }];
            a.learn(&o);
            a.fresh(&id)
        };
        assert!(see(&mut a, &["a", "b"]).is_empty());
        assert_eq!(see(&mut a, &["a", "b", "x"]), ["x"]);
        assert_eq!(see(&mut a, &["a", "b", "x"]), ["x"], "resta finché non lo si è visto");
        a.noted(&format!("g{}", "0".repeat(32)));
        assert!(see(&mut a, &["a", "b", "x"]).is_empty());
        see(&mut a, &["a", "b", "x", "y"]);
        assert!(see(&mut a, &["a", "b"]).is_empty(), "è già uscito");
    }
}
