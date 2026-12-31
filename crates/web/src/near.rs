//! Il collegamento diretto da un browser: WebRTC, solo canali dati. Dall'altra parte c'è un browser o `src/rtc.rs`.

use crate::dom::window;
use crate::dom::*;
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use video::proto::{Msg, Nat, MAX_MESSAGE};
use video::team::rtc::*;
use video::team::{json, parse};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

/// Senza dischi veri, più di così la pagina non lo regge.
const MAX_FILE: u64 = 512 << 20;
/// Dopo questo tempo si resta sul server.
const TRY: i32 = 12_000;
const SILENCE: f64 = 4000.0;

pub enum News {
    /// Da far avere all'altro attraverso il server.
    Say(Msg),
    Open,
    Small(Vec<u8>),
    Picture(Vec<u8>),
    Frame(Vec<u8>),
    File(Parcel, Blob),
    /// Non è riuscito, o è caduto.
    Closed,
}

struct Arriving {
    n: u32,
    head: Option<Parcel>,
    /// Quello che non è ancora in un pezzo del file.
    rest: Vec<u8>,
    parts: js_sys::Array,
    got: u64,
    told: u64,
}

#[derive(Default)]
struct State {
    /// Candidati miei da mandare, e suoi arrivati troppo presto.
    mine: Vec<String>,
    early: Vec<String>,
    ready: bool,
    open: usize,
    ended: bool,
    heard: f64,
    rtt: f64,
    frame: Vec<u8>,
    file: Option<Arriving>,
    /// Dei file che mando: numero, quanto ne ha avuto, com'è finita.
    sent: (u32, u64, Option<bool>),
}

struct Wire {
    pc: RtcPeerConnection,
    chans: Vec<RtcDataChannel>,
    token: String,
    lead: bool,
    /// Se un file non lo si può tenere.
    files: bool,
    tell: Box<dyn Fn(News)>,
    st: RefCell<State>,
    keep: RefCell<Vec<Callback<JsValue>>>,
}

/// Lasciarlo andare lo chiude.
pub struct Near(Rc<Wire>);

impl Drop for Near {
    fn drop(&mut self) {
        self.0.st.borrow_mut().ended = true;
        self.0.pc.set_onicecandidate(None);
        self.0.pc.set_onconnectionstatechange(None);
        for c in &self.0.chans {
            c.set_onopen(None);
            c.set_onmessage(None);
            c.set_onclose(None);
        }
        self.0.pc.close();
    }
}

fn hook(w: &Weak<Wire>, mut f: impl FnMut(&Rc<Wire>, JsValue) + 'static) -> Callback<JsValue> {
    let w = w.clone();
    Closure::new(move |e| {
        if let Some(w) = w.upgrade() {
            f(&w, e)
        }
    })
}

impl Near {
    /// `stun` come li dice il server: `:porta` o `host:porta`. `lead` chi fa la proposta.
    pub fn start(
        lead: bool,
        token: String,
        stun: &[String],
        files: bool,
        tell: impl Fn(News) + 'static,
    ) -> Result<Near, JsValue> {
        let host = window().location().hostname()?;
        let urls = js_sys::Array::new();
        for s in stun.iter().take(4) {
            let full = if s.starts_with(':') { format!("{host}{s}") } else { s.clone() };
            urls.push(&format!("stun:{full}").into());
        }
        let cfg = RtcConfiguration::new();
        if urls.length() > 0 {
            let server = RtcIceServer::new();
            server.set_urls(&urls);
            cfg.set_ice_servers(&js_sys::Array::of1(&server));
        }
        let pc = RtcPeerConnection::new_with_configuration(&cfg)?;
        let chan = |id: u16| {
            let o = RtcDataChannelInit::new();
            o.set_negotiated(true);
            o.set_id(id);
            o.set_ordered(id >= SCREEN);
            match id {
                SMALL => o.set_max_retransmits(0),
                PICTURE => o.set_max_packet_life_time(PICTURE_LIFE),
                _ => {}
            }
            let c = pc.create_data_channel_with_data_channel_dict(&id.to_string(), &o);
            c.set_binary_type(RtcDataChannelType::Arraybuffer);
            c
        };
        let chans: Vec<_> = [SMALL, PICTURE, SCREEN, FILE].map(chan).into();
        let st = RefCell::new(State { heard: now(), ..State::default() });
        let w = Rc::new(Wire { pc, chans, token, lead, files, tell: Box::new(tell), st, keep: RefCell::default() });
        let weak = Rc::downgrade(&w);
        let mut keep = Vec::new();
        for (i, c) in w.chans.iter().enumerate() {
            let open = hook(&weak, |w, _| w.opened());
            let message = hook(&weak, move |w, e| w.message(i as u16, e.unchecked_into::<MessageEvent>().data()));
            let close = hook(&weak, |w, _| w.end());
            c.set_onopen(Some(open.as_ref().unchecked_ref()));
            c.set_onmessage(Some(message.as_ref().unchecked_ref()));
            c.set_onclose(Some(close.as_ref().unchecked_ref()));
            keep.extend([open, message, close]);
        }
        let found = hook(&weak, |w, e| {
            let c = e.unchecked_into::<RtcPeerConnectionIceEvent>().candidate();
            let Some(c) = c.map(|c| c.candidate()).filter(|c| c.contains("udp") || c.contains("UDP")) else { return };
            let first = w.st.borrow().mine.is_empty();
            w.st.borrow_mut().mine.push(c);
            if first {
                // Insieme: il server ne lascia passare pochi per volta.
                let w = Rc::downgrade(w);
                later(80, move || {
                    if let Some(w) = w.upgrade() {
                        w.flush();
                    }
                });
            }
        });
        w.pc.set_onicecandidate(Some(found.as_ref().unchecked_ref()));
        let changed = hook(&weak, |w, _| {
            use RtcPeerConnectionState::*;
            if matches!(w.pc.connection_state(), Failed | Closed) {
                w.end();
            }
        });
        w.pc.set_onconnectionstatechange(Some(changed.as_ref().unchecked_ref()));
        keep.extend([found, changed]);
        *w.keep.borrow_mut() = keep;

        if lead {
            let w = w.clone();
            spawn_local(async move {
                let offer = async {
                    let o: RtcSessionDescriptionInit = JsFuture::from(w.pc.create_offer()).await?.unchecked_into();
                    JsFuture::from(w.pc.set_local_description(&o)).await?;
                    o.get_sdp().ok_or(JsValue::NULL)
                };
                match offer.await {
                    Ok(sdp) => w.say(sdp, Vec::new()),
                    Err(_) => w.end(),
                }
            });
        }
        let w2 = weak.clone();
        later(TRY, move || {
            if let Some(w) = w2.upgrade().filter(|w| w.st.borrow().open < w.chans.len()) {
                w.end();
            }
        });
        Ok(Near(w))
    }

    /// Quello che dice l'altro attraverso il server.
    pub fn hear(&self, m: Msg) {
        let w = self.0.clone();
        let Msg::Peer { token, addrs, sdp, .. } = m else { return };
        if token != w.token {
            return;
        }
        w.st.borrow_mut().early.extend(addrs.into_iter().take(24));
        spawn_local(async move {
            if !sdp.is_empty() && w.answer(sdp).await.is_err() {
                return w.end();
            }
            if w.st.borrow().ready {
                let all = std::mem::take(&mut w.st.borrow_mut().early);
                for c in all {
                    let i = RtcIceCandidateInit::new(c.trim_start_matches("a="));
                    i.set_sdp_m_line_index(Some(0));
                    let _ = JsFuture::from(w.pc.add_ice_candidate_with_opt_rtc_ice_candidate_init(Some(&i))).await;
                }
            }
        });
    }

    pub fn open(&self) -> bool {
        self.0.is_open()
    }

    /// Quanto ci mette ad andare e tornare, in millisecondi.
    pub fn rtt(&self) -> f64 {
        self.0.st.borrow().rtt
    }

    pub fn small(&self, b: &[u8]) -> bool {
        self.0.put(SMALL, b)
    }

    /// Se la rete è lenta si salta.
    pub fn picture(&self, b: &[u8]) -> bool {
        self.0.chans[PICTURE as usize].buffered_amount() < 100_000 && self.0.put(PICTURE, b)
    }

    /// Un fotogramma dello schermo.
    pub fn frame(&self, b: &[u8]) -> bool {
        let all = [&(b.len() as u32).to_le_bytes()[..], b].concat();
        all.chunks(PIECE).all(|p| self.0.put(SCREEN, p))
    }

    /// Quanto aspetta ancora di partire.
    pub fn queued(&self) -> u32 {
        self.0.chans[SCREEN as usize].buffered_amount()
    }

    /// Finisce quando l'altro l'ha preso.
    pub fn file(&self, p: Parcel, f: Blob) -> impl std::future::Future<Output = Result<(), String>> {
        let w = self.0.clone();
        async move {
            // Uno alla volta.
            while w.st.borrow().sent.2.is_none() && w.st.borrow().sent.0 != 0 {
                rest(200).await;
                w.alive()?;
            }
            let n = {
                let mut s = w.st.borrow_mut();
                s.sent = (s.sent.0 + 1, 0, None);
                s.sent.0
            };
            let r = w.send_file(n, &p, &f).await;
            let mut s = w.st.borrow_mut();
            s.sent.2.get_or_insert(false);
            r
        }
    }
}

async fn rest(ms: i32) {
    let p = js_sys::Promise::new(&mut |ok, _| {
        let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(&ok, ms);
    });
    let _ = JsFuture::from(p).await;
}

impl Wire {
    fn is_open(&self) -> bool {
        let s = self.st.borrow();
        !s.ended && s.open == self.chans.len()
    }

    fn alive(&self) -> Result<(), String> {
        self.is_open().then_some(()).ok_or("il collegamento è caduto".into())
    }

    fn put(&self, chan: u16, b: &[u8]) -> bool {
        self.is_open() && self.chans[chan as usize].send_with_u8_array(b).is_ok()
    }

    fn write(&self, t: String) {
        let _ = self.chans[FILE as usize].send_with_str(&t);
    }

    fn say(&self, sdp: String, addrs: Vec<String>) {
        let token = self.token.clone();
        (self.tell)(News::Say(Msg::Peer { token, addrs, cert: String::new(), nat: Nat::Unknown, sdp }));
    }

    fn flush(&self) {
        let all = std::mem::take(&mut self.st.borrow_mut().mine);
        // Prima deve partire la proposta o la risposta, che è già pronta quando arrivano i candidati.
        all.chunks(8).for_each(|c| self.say(String::new(), c.to_vec()));
    }

    async fn answer(&self, sdp: String) -> Result<(), JsValue> {
        let kind = if self.lead { RtcSdpType::Answer } else { RtcSdpType::Offer };
        let d = RtcSessionDescriptionInit::new(kind);
        d.set_sdp(&sdp);
        JsFuture::from(self.pc.set_remote_description(&d)).await?;
        if !self.lead {
            let a: RtcSessionDescriptionInit = JsFuture::from(self.pc.create_answer()).await?.unchecked_into();
            JsFuture::from(self.pc.set_local_description(&a)).await?;
            self.say(a.get_sdp().unwrap_or_default(), Vec::new());
        }
        self.st.borrow_mut().ready = true;
        Ok(())
    }

    fn opened(self: &Rc<Self>) {
        let all = {
            let mut s = self.st.borrow_mut();
            (s.open, s.heard) = (s.open + 1, now());
            s.open == self.chans.len()
        };
        if all {
            (self.tell)(News::Open);
            beat(Rc::downgrade(self));
        }
    }

    fn end(&self) {
        if !std::mem::replace(&mut self.st.borrow_mut().ended, true) {
            (self.tell)(News::Closed);
        }
    }

    fn message(self: &Rc<Self>, chan: u16, data: JsValue) {
        self.st.borrow_mut().heard = now();
        if let Some(t) = data.as_string() {
            return self.word(&t);
        }
        let b = js_sys::Uint8Array::new(&data).to_vec();
        match chan {
            SMALL => match (b.first(), b.len()) {
                (Some(&PING_ASK), 5) => drop(self.put(SMALL, &[&[PING_ANSWER], &b[1..]].concat())),
                (Some(&PING_ANSWER), 5) => {
                    let sent = u32::from_le_bytes(b[1..5].try_into().unwrap());
                    self.st.borrow_mut().rtt = stamp().wrapping_sub(sent) as f64 / 1000.0;
                }
                _ => (self.tell)(News::Small(b)),
            },
            PICTURE => (self.tell)(News::Picture(b)),
            SCREEN => {
                self.st.borrow_mut().frame.extend_from_slice(&b);
                while let Some(f) = self.framed() {
                    (self.tell)(News::Frame(f));
                }
            }
            _ => self.piece(&b),
        }
    }

    /// Un fotogramma, se è arrivato tutto.
    fn framed(&self) -> Option<Vec<u8>> {
        let mut s = self.st.borrow_mut();
        let len = u32::from_le_bytes(*s.frame.first_chunk()?) as usize;
        if len > MAX_MESSAGE {
            drop(s);
            self.end();
            return None;
        }
        (s.frame.len() >= 4 + len).then(|| {
            let rest = s.frame.split_off(4 + len);
            std::mem::replace(&mut s.frame, rest).split_off(4)
        })
    }

    fn word(&self, t: &str) {
        let mut w = t.split(' ');
        let (what, n) = (w.next().unwrap_or(""), w.next().and_then(|n| n.parse().ok()).unwrap_or(0));
        let mut s = self.st.borrow_mut();
        match what {
            START => {
                let parts = js_sys::Array::new();
                s.file = Some(Arriving { n, head: None, rest: Vec::new(), parts, got: 0, told: 0 });
            }
            MORE if s.sent.0 == n => s.sent.1 = w.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            YES | NO if s.sent.0 == n => s.sent.2 = Some(what == YES),
            _ => {}
        }
    }

    fn piece(&self, b: &[u8]) {
        let mut s = self.st.borrow_mut();
        let Some(f) = &mut s.file else { return };
        let n = f.n;
        f.rest.extend_from_slice(b);
        if f.head.is_none() {
            let Some(len) = f.rest.first_chunk::<4>().map(|l| u32::from_le_bytes(*l) as usize) else { return };
            if len <= 4096 && f.rest.len() < 4 + len {
                return;
            }
            let head = f.rest.get(4..4 + len).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| parse(h).ok());
            let Some(p) = head.filter(|p: &Parcel| self.files && p.size <= MAX_FILE) else {
                s.file = None;
                return self.write(format!("{NO} {n}"));
            };
            f.rest.drain(..4 + len);
            f.head = Some(p);
        }
        let size = f.head.as_ref().unwrap().size;
        let all = f.got + f.rest.len() as u64;
        // A pezzi grandi, che il browser può mettere sul disco.
        if f.rest.len() >= 4 << 20 || all >= size {
            let data = js_sys::Uint8Array::from(&f.rest[..]);
            if let Ok(b) = Blob::new_with_u8_array_sequence(&js_sys::Array::of1(&data)) {
                f.parts.push(&b);
            }
            (f.got, f.rest) = (all, Vec::new());
        }
        if all > size {
            s.file = None;
            return self.write(format!("{NO} {n}"));
        }
        if all - f.told > AHEAD / 4 {
            f.told = all;
            self.write(format!("{MORE} {n} {all}"));
        }
        if all == size {
            let f = s.file.take().unwrap();
            drop(s);
            if let (Some(p), Ok(b)) = (f.head, Blob::new_with_blob_sequence(&f.parts)) {
                (self.tell)(News::File(p, b));
                self.write(format!("{YES} {n}"));
            }
        }
    }

    async fn send_file(&self, n: u32, p: &Parcel, f: &Blob) -> Result<(), String> {
        let c = &self.chans[FILE as usize];
        let head = json(p);
        self.alive()?;
        self.write(format!("{START} {n}"));
        self.put(FILE, &[&(head.len() as u32).to_le_bytes()[..], head.as_bytes()].concat());
        let mut at = 0u64;
        while at < p.size {
            let to = (at + (1 << 20)).min(p.size);
            let part = f.slice_with_f64_and_f64(at as f64, to as f64).map_err(|e| explain(&e))?;
            let part = crate::chat::bytes(&part).await?;
            for piece in part.chunks(PIECE) {
                loop {
                    self.alive()?;
                    let (_, got, end) = self.st.borrow().sent;
                    if end.is_some() {
                        return Err("non l'ha voluto".into());
                    }
                    // Poco in attesa, così voce e webcam passano in mezzo.
                    if c.buffered_amount() < 256 * 1024 && at < got + AHEAD {
                        break;
                    }
                    rest(5).await;
                }
                if !self.put(FILE, piece) {
                    return Err("il collegamento è caduto".into());
                }
                at += piece.len() as u64;
            }
        }
        loop {
            self.alive()?;
            match self.st.borrow().sent.2 {
                Some(true) => return Ok(()),
                Some(false) => return Err("non l'ha voluto".into()),
                None => {}
            }
            rest(20).await;
        }
    }
}

/// Microsecondi, quanto basta per misurare un giro.
fn stamp() -> u32 {
    (now() * 1000.0) as u64 as u32
}

fn beat(w: Weak<Wire>) {
    let Some(wire) = w.upgrade().filter(|w| !w.st.borrow().ended) else { return };
    if now() - wire.st.borrow().heard > SILENCE {
        return wire.end();
    }
    wire.put(SMALL, &[&[PING_ASK], &stamp().to_le_bytes()[..]].concat());
    later(500, move || beat(w));
}
