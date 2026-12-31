//! Room con persone di un'altra azienda. La room è di chi l'ha creata: il suo server dice all'altro chi
//! c'è, e l'altro ne tiene una copia. I messaggi passano da un server all'altro, le due cronologie no.

use super::fed::{Exit, Fed, Found, Item};
use super::*;
use video::ally::{Bond, Outside};

/// Quante room di un'altra azienda si tengono.
const MAX_COPIES: usize = 200;
/// Uscite da raccontare a ogni azienda: oltre, si perdono le più vecchie.
const MAX_OUT: usize = 1000;

/// Una nostra room, come la vede l'altra azienda.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shared {
    id: String,
    name: String,
    by: String,
    /// Le nostre persone, e le loro.
    ours: Vec<Found>,
    yours: Vec<String>,
    /// L'ultima uscita di cui abbiamo saputo: chi c'è adesso ci è stato messo dopo.
    heard: u64,
    /// Da noi qualcuno la vuole cifrata.
    seal: bool,
}

/// Cosa risponde chi ne ha la copia.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Seats {
    id: String,
    ours: Vec<Found>,
    /// Chi è uscito, o non può stare in una room con altre aziende.
    out: Vec<String>,
    /// Quando è uscito l'ultimo.
    last: u64,
    seal: bool,
}

/// Una persona di qui uscita da una room di un'altra azienda, finché l'altra non lo sa.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Left {
    pub(super) host: String,
    room: String,
    tag: String,
    at: u64,
}

impl Circle {
    /// L'altra azienda che è in questa room.
    pub(super) fn partner<'a>(&'a self, fed: &'a Fed) -> Option<&'a str> {
        if self.org != fed.org {
            return None;
        }
        let far = || self.group.members.iter().find_map(|m| fed.far(m)).map(|f| f.host.as_str());
        self.host.as_deref().or_else(far)
    }

    fn drop(&mut self, tag: &str) {
        self.group.members.retain(|m| m != tag);
        self.since.remove(tag);
    }
}

impl Fed {
    pub(super) fn leave(&mut self, host: &str, room: &str, tag: &str) {
        self.left.retain(|l| l.host != host || l.room != room || l.tag != tag);
        if self.left.iter().filter(|l| l.host == host).count() >= MAX_OUT {
            let first = self.left.iter().position(|l| l.host == host);
            first.into_iter().for_each(|n| drop(self.left.remove(n)));
        }
        {
            let at = self.left.iter().map(|l| l.at + 1).max().unwrap_or(0).max(now());
            self.left.push(Left { host: host.into(), room: room.into(), tag: tag.into(), at });
        }
    }
}

impl Inner {
    /// Sono nella stessa room.
    pub(super) fn mates(&self, org: &str, a: &str, b: &str) -> bool {
        let both = |g: &Group| !g.members.is_empty() && g.has(a) && g.has(b);
        self.circles.iter().any(|c| c.org == org && both(&c.group))
    }

    /// Una persona di fuori che non si può chiamare: né accettata, né nella stessa room.
    pub(super) fn apart(&self, org: &str, me: &str, to: &str) -> bool {
        let fed = &self.fed;
        fed.far(to).is_some()
            && (fed.cut(org, me, to)
                || match fed.bond(me, to) {
                    Some(Bond::Open) => false,
                    Some(Bond::Blocked) => true,
                    _ => !self.mates(org, me, to),
                })
    }

    /// Quello che `me` conosce solo perché è in una room con lui.
    pub(super) fn neighbours(&self, org: &str, me: &str) -> Vec<Outside> {
        let mine = self.circles.iter().filter(|c| c.org == org && c.partner(&self.fed).is_some());
        let mine = mine.filter(|c| c.group.has(me));
        let all: BTreeSet<&String> = mine.flat_map(|c| &c.group.members).collect();
        all.into_iter().filter(|t| self.fed.bond(me, t).is_none()).filter_map(|t| self.fed.neighbour(t)).collect()
    }

    fn found(&self, org: &str, tag: &str) -> Option<Found> {
        let h = self.homes.iter().find(|h| h.org == org && h.tag == tag)?;
        let who = Contact { tag: h.tag.clone(), name: h.name.clone() };
        Some(Found { who, key: h.key.clone(), handle: h.handle.clone() })
    }

    /// Quello che `host` deve sapere delle room in comune, per numero di room.
    pub(super) fn common(&self, host: &str) -> HashMap<String, Item> {
        let fed = &self.fed;
        let mut all = HashMap::new();
        let mut ids = Vec::new();
        for c in self.circles.iter().filter(|c| c.partner(fed) == Some(host)) {
            let (yours, here): (Vec<_>, Vec<_>) = c.group.members.iter().cloned().partition(|m| fed.far(m).is_some());
            let id = c.group.id.clone();
            let readers = self.homes.iter().filter(|h| h.org == c.org && here.contains(&h.tag));
            let seal = Self::wanted(self.rules.seal, Wishes::seals, &id, &id, &readers.collect::<Vec<_>>());
            let ours = here.iter().filter_map(|t| self.found(&c.org, t)).collect();
            let item = if c.host.is_some() {
                Item::Seats { seats: Seats { id: id.clone(), ours, out: Vec::new(), last: 0, seal } }
            } else {
                ids.push(id.clone());
                let (name, by) = (c.group.name.clone(), c.group.by.clone());
                Item::Room { room: Shared { id: id.clone(), name, by, ours, yours, heard: c.heard, seal } }
            };
            all.insert(id, item);
        }
        for l in fed.left.iter().filter(|l| l.host == host) {
            let (ours, out) = (Vec::new(), Vec::new());
            let none = || Item::Seats { seats: Seats { id: l.room.clone(), ours, out, last: 0, seal: false } };
            if let Item::Seats { seats } = all.entry(l.room.clone()).or_insert_with(none) {
                seats.out.push(l.tag.clone());
                seats.last = seats.last.max(l.at);
            }
        }
        ids.sort();
        all.insert(String::new(), Item::Rooms { ids });
        all
    }

    /// L'altra azienda sa chi è uscito.
    pub(super) fn parted(&mut self, host: &str, s: &Seats) {
        let before = self.fed.left.len();
        self.fed.left.retain(|l| l.host != host || l.room != s.id || l.at > s.last);
        self.dirty |= self.fed.left.len() != before;
    }

    /// Una room di `host`, com'è adesso.
    pub(super) fn room_in(&mut self, host: &str, r: Shared) {
        let org = self.fed.org.clone();
        let at = self.circles.iter().position(|c| c.group.id == r.id);
        let name = clean(&r.name, 60);
        // Il numero non può essere quello di una room di qui, o di un'altra azienda.
        let taken = at.is_some_and(|n| self.circles[n].host.as_deref() != Some(host));
        if !is_group(&r.id) || taken || name.is_empty() || r.ours.len() + r.yours.len() > MAX_MEMBERS {
            return;
        }
        let copies = self.circles.iter().filter(|c| c.host.as_deref() == Some(host)).count();
        let on = self.fed.allow.rooms && (at.is_some() || copies < MAX_COPIES);
        let mut members: Vec<String> = Vec::new();
        if on {
            members.extend(r.ours.into_iter().filter_map(|f| self.fed.meet(host, f, &self.homes)));
        }
        self.fed.left.retain(|l| l.host != host || l.room != r.id || l.at > r.heard);
        let led = members.contains(&r.by);
        let mut inside = 0;
        for t in r.yours.into_iter().filter(|t| fed::plain_tag(t)) {
            let was = at.is_some_and(|n| self.circles[n].group.members.contains(&t));
            let bond = self.fed.bond(&t, &r.by);
            // La prima volta ci mette solo chi si è accettato.
            let known = if was { bond != Some(Bond::Blocked) } else { matches!(bond, Some(Bond::Open | Bond::Asked)) };
            let here = self.homes.iter().any(|h| h.org == org && h.tag == t) && self.fed.may(&org, &t);
            let gone = self.fed.left.iter().any(|l| l.host == host && l.room == r.id && l.tag == t);
            if on && led && known && here && !gone {
                members.push(t);
                inside += 1;
            } else {
                self.fed.leave(host, &r.id, &t);
                self.dirty = true;
            }
        }
        members.sort();
        members.dedup();
        let old = at.map(|n| self.circles.remove(n));
        if inside > 0 {
            let since = |m: &String| old.as_ref().and_then(|o| o.since.get(m).copied()).unwrap_or_else(now);
            let since = members.iter().map(|m| (m.clone(), since(m))).collect();
            let group = Group { id: r.id, name, by: r.by, members, ..Group::default() };
            let new = Circle { org, group, since, host: Some(host.into()), seal: r.seal, heard: 0 };
            self.dirty |= old.as_ref() != Some(&new);
            self.circles.push(new);
        } else {
            self.dirty |= old.is_some();
        }
        if old.is_some() || inside == 0 {
            self.evict();
        }
    }

    /// Le room di `host` che ci sono ancora.
    pub(super) fn rooms_in(&mut self, host: &str, ids: &[String]) {
        let ids: HashSet<&String> = ids.iter().collect();
        let before = self.circles.len();
        self.circles.retain(|c| c.host.as_deref() != Some(host) || ids.contains(&c.group.id));
        if self.circles.len() != before {
            self.dirty = true;
            self.evict();
        }
    }

    /// Le persone di `host` in una nostra room.
    pub(super) fn seats_in(&mut self, host: &str, s: Seats) {
        let ours = |c: &Circle| c.group.id == s.id && c.host.is_none() && c.partner(&self.fed) == Some(host);
        let Some(at) = self.circles.iter().position(ours) else { return };
        for f in s.ours.into_iter().take(MAX_MEMBERS) {
            if self.circles[at].group.members.contains(&f.who.tag) {
                self.fed.meet(host, f, &self.homes);
            }
        }
        let c = &mut self.circles[at];
        let before = c.clone();
        for t in s.out.iter().filter(|t| self.fed.far(t).is_some_and(|f| f.host == host)) {
            c.drop(t);
        }
        c.heard = c.heard.max(s.last);
        c.seal = s.seal && c.partner(&self.fed).is_some();
        if *c != before {
            self.dirty = true;
            self.evict();
        }
    }

    /// Toglie dalle room in comune chi non ci può più stare.
    pub(super) fn mend(&mut self) {
        let mut circles = std::mem::take(&mut self.circles);
        let mut fed = std::mem::take(&mut self.fed);
        for c in &mut circles {
            let Some(host) = c.partner(&fed).map(String::from) else { continue };
            let before = c.clone();
            let on = fed.allow.rooms && fed.ally(&host).is_some_and(|a| a.both);
            let by = c.group.by.clone();
            let led = on && (c.host.is_some() || fed.may(&c.org, &by));
            for t in before.group.members.iter().filter(|t| **t != by) {
                let far = fed.far(t).is_some();
                let fine = match (far, c.host.is_some()) {
                    (true, true) => true,
                    (true, false) => led && fed.bond(&by, t) != Some(Bond::Blocked),
                    (false, true) => led && fed.may(&c.org, t) && fed.bond(t, &by) != Some(Bond::Blocked),
                    // Senza più nessuno di fuori la room torna solo nostra.
                    (false, false) => !led || fed.may(&c.org, t),
                };
                if !fine {
                    c.drop(t);
                    if c.host.is_some() {
                        fed.leave(&host, &c.group.id, t);
                    }
                }
            }
            c.seal &= c.partner(&fed).is_some();
            self.dirty |= *c != before;
        }
        // La copia serve finché c'è dentro qualcuno di qui.
        let before = circles.len();
        circles.retain(|c| c.host.is_none() || c.group.members.iter().any(|m| fed.far(m).is_none()));
        self.dirty |= circles.len() != before;
        let hosts: HashSet<String> = fed.hosts().collect();
        fed.left.retain(|l| hosts.contains(&l.host));
        fed.prune(circles.iter().flat_map(|c| &c.group.members));
        (self.circles, self.fed) = (circles, fed);
    }

    /// Chi si può mettere in una room: persone di qui, e di una sola altra azienda.
    pub(super) fn invited(&self, org: &str, me: &str, g: &Group) -> Result<Vec<String>, String> {
        let old = self.circles.iter().find(|c| c.org == org && c.group.id == g.id);
        let was = |t: &String| old.is_some_and(|c| c.group.members.contains(t));
        let known = |t: &String| {
            self.homes.iter().any(|h| h.org == org && h.tag == *t)
                || self.fed.org == org && self.fed.far(t).is_some() && (was(t) || self.fed.bond(me, t).is_some())
        };
        let members: Vec<String> = g.members.iter().filter(|t| known(t)).cloned().collect();
        let far: Vec<_> = members.iter().filter_map(|t| self.fed.far(t)).collect();
        let Some(first) = far.first() else { return Ok(members) };
        if g.door.is_some() {
            return Err("in una room temporanea chi è di un'altra azienda entra col link".into());
        }
        if !self.fed.allow.rooms {
            return Err("chi amministra non permette room con altre aziende".into());
        }
        if far.iter().any(|f| f.host != first.host) {
            return Err("in una room ci può essere una sola altra azienda".into());
        }
        if let Some(f) = far.iter().find(|f| !was(&f.tag) && self.fed.shy(org, me, &f.tag)) {
            return Err(format!("{} non ha ancora accettato di parlare con te", self.fed.full_name(f)));
        }
        self.fed.agree(self.rules.seal, &first.host)?;
        let here = self.homes.iter().filter(|h| h.org == org && (h.tag == me || members.contains(&h.tag)));
        if let Some(h) = here.into_iter().find(|h| !self.fed.may(org, &h.tag)) {
            return Err(format!("chi amministra non permette a {} di parlare con altre aziende", h.name));
        }
        Ok(members)
    }

    /// Prima di scrivere in una room dove c'è un'altra azienda. None: è solo nostra, o scrive uno di loro.
    pub(super) fn exit_room(&self, org: &str, me: &str, to: &str, body: &Body) -> Result<Option<Exit>, String> {
        let fed = &self.fed;
        let c = self.circle(org, me, to).filter(|_| fed.far(me).is_none());
        let Some(host) = c.and_then(|c| c.partner(fed)) else { return Ok(None) };
        let exit = fed.leaves(host)?;
        fed.agree(self.rules.seal, host)?;
        if !fed.allow.files && body.file().is_some() {
            return Err("non si possono mandare file ad altre aziende".into());
        }
        Ok(Some(exit))
    }

    /// Arriva da `host` un messaggio per una room.
    pub(super) fn arrive_room(&mut self, host: &str, said: &mut Said, key: String, h: String) -> Result<bool, String> {
        let org = self.fed.org.clone();
        let me = said.from.tag.clone();
        let c = self.circle(&org, &me, &said.to).filter(|c| c.partner(&self.fed) == Some(host));
        if c.is_none_or(|c| c.group.members.is_empty()) || self.fed.far(&me).is_none_or(|f| f.host != host) {
            return Err("questa room non c'è più".into());
        }
        if !self.fed.allow.files && said.body.file().is_some() {
            return Err("la sua azienda non accetta file da fuori".into());
        }
        self.fed.meet(host, Found { who: said.from.clone(), key, handle: h }, &self.homes);
        said.from.name = self.fed.far(&me).map(|f| self.fed.full_name(f)).unwrap_or_default();
        said.at = now();
        Ok(true)
    }
}
