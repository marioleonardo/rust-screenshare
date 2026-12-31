use crate::camera::{self, Mine};
use crate::dom::*;
use crate::home::set_link;
use crate::near::{Near, News};
use crate::viewer::{context, draw_shapes, resize};
use crate::voice;
use std::cell::RefCell;
use video::proto::{pack, pack_sound, Msg, Role, Shape, State, VERSION};
use video::{encoder, Codec, Encoded, Encoder, Frame, Params};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    DisplayMediaStreamConstraints, EncodedVideoChunk, EncodedVideoChunkType, HtmlCanvasElement, HtmlVideoElement,
    LatencyMode, MediaStream, MediaStreamTrack, VideoEncoder, VideoEncoderConfig, VideoEncoderEncodeOptions,
    VideoEncoderInit, VideoFrame, Worker,
};

/// Oltre questi byte in attesa di partire si saltano frame, invece di accumulare ritardo.
const MAX_QUEUED: u32 = 1_500_000;

/// Da che parte va il video. Si cambia solo su un'immagine completa.
#[derive(Clone, Copy, PartialEq)]
enum Path {
    Server,
    ToDirect,
    Direct,
    ToServer,
}

struct Caster {
    socket: Option<Socket>,
    hello: Msg,
    params: Params,
    stream: MediaStream,
    video: HtmlVideoElement,
    canvas: HtmlCanvasElement,
    rust: Option<Box<dyn Encoder>>,
    browser: Option<H264>,
    live: bool,
    /// Vero dopo il primo ingresso: da lì in poi un rifiuto è passeggero.
    joined: bool,
    state: State,
    want_key: bool,
    seq: u32,
    viewers: usize,
    meter: Meter,
    shapes: Vec<Shape>,
    /// La webcam nell'angolo.
    face: Option<Mine>,
    /// L'audio del computer, se chi trasmette l'ha condiviso insieme allo schermo.
    sound: bool,
    sent: u32,
    path: Path,
    near: Option<(String, Near)>,
    _clock: Clock,
    _ended: Closure<dyn FnMut()>,
}

impl Drop for Caster {
    fn drop(&mut self) {
        voice::unshare();
        for t in self.stream.get_tracks() {
            t.unchecked_into::<MediaStreamTrack>().stop();
        }
        if let Some(s) = &self.socket {
            s.send(&Msg::Status { state: State::Ended });
        }
    }
}

thread_local! {
    static CASTER: RefCell<Option<Caster>> = const { RefCell::new(None) };
}

pub fn on() -> bool {
    CASTER.with_borrow(|c| c.is_some())
}

/// Cambia i disegni e li manda a tutti.
pub fn draw(f: impl FnOnce(&mut Vec<Shape>)) {
    let all = CASTER.with_borrow_mut(|c| {
        let c = c.as_mut()?;
        f(&mut c.shapes);
        let extra = c.shapes.len().saturating_sub(200);
        c.shapes.drain(..extra);
        c.sketch();
        Some(c.shapes.clone())
    });
    if let Some(all) = all {
        draw_shapes(&all);
    }
}

/// Fa sentire o no l'audio del computer.
pub fn toggle_sound() {
    CASTER.with_borrow_mut(|c| {
        if let Some(c) = c {
            c.sound = !c.sound;
            text("sound", if c.sound { "Audio del computer" } else { "Audio spento" });
            pressed("sound", c.sound);
        }
    });
}

/// Un pacchetto con l'audio del computer.
fn sound(opus: Vec<u8>) {
    CASTER.with(|c| {
        let Ok(mut c) = c.try_borrow_mut() else { return };
        let Some(c) = c.as_mut().filter(|c| c.live && c.sound && c.state == State::Live) else { return };
        if c.queued() < MAX_QUEUED {
            c.sent = c.sent.wrapping_add(1);
            c.out(&pack_sound(c.sent, &opus));
        }
    });
}

/// La webcam nell'angolo dello schermo. Va chiamata solo su un gesto della persona.
pub fn toggle_face() {
    let was = CASTER.with_borrow_mut(|c| c.as_mut().is_some_and(|c| c.face.take().is_some()));
    if was {
        return pressed("face", false);
    }
    spawn_local(async {
        match camera::open().await {
            // Se intanto si è smesso, la webcam si spegne qui.
            Ok(m) => CASTER.with_borrow_mut(|c| {
                if let Some(c) = c {
                    c.face = Some(m);
                    pressed("face", true);
                }
            }),
            Err(e) => {
                text("message", &format!("La webcam non si accende: {e}"));
                later(5000, || text("message", ""));
            }
        }
    });
}

pub fn stop() {
    drop(CASTER.take());
}

/// I timer della pagina rallentano quando è in secondo piano; quelli di un worker no.
struct Clock {
    worker: Worker,
    _keep: Closure<dyn FnMut()>,
}

impl Clock {
    fn new(fps: u32) -> Result<Self, JsValue> {
        let code = format!("setInterval(()=>postMessage(0),{})", 1000 / fps);
        let blob = web_sys::Blob::new_with_str_sequence(&js_sys::Array::of1(&code.into()))?;
        let url = web_sys::Url::create_object_url_with_blob(&blob)?;
        let worker = Worker::new(&url)?;
        let tick = Closure::<dyn FnMut()>::new(|| {
            CASTER.with_borrow_mut(|c| {
                if let Some(c) = c {
                    if let Err(e) = c.tick() {
                        text("message", &e);
                    }
                }
            });
        });
        worker.set_onmessage(Some(tick.as_ref().unchecked_ref()));
        Ok(Self { worker, _keep: tick })
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.worker.terminate();
    }
}

/// Perché da qui non si può trasmettere, se non si può.
pub fn blocked() -> Option<&'static str> {
    let media = window().is_secure_context().then(|| window().navigator().media_devices().ok()).flatten();
    let Some(media) = media else {
        return Some("Per trasmettere dal browser serve una pagina HTTPS (oppure localhost).");
    };
    let can = js_sys::Reflect::get(&media, &"getDisplayMedia".into()).is_ok_and(|f| f.is_function());
    (!can).then_some("Questo browser non può condividere lo schermo: succede sui telefoni. Qui puoi guardare; per trasmettere usa un computer.")
}

pub fn start(room: String, pin: String, key: String, params: Params, link: bool) {
    if let Some(why) = blocked() {
        return home(why);
    }
    let Ok(media) = window().navigator().media_devices() else { return };
    spawn_local(async move {
        let ask = DisplayMediaStreamConstraints::new();
        ask.set_video(&JsValue::TRUE);
        // Se condividere anche l'audio lo chiede il browser. Com'è, e senza le voci della chiamata.
        let audio = js_sys::Object::new();
        for (k, on) in [
            ("echoCancellation", false),
            ("noiseSuppression", false),
            ("autoGainControl", false),
            ("restrictOwnAudio", true),
        ] {
            let _ = js_sys::Reflect::set(&audio, &k.into(), &on.into());
        }
        ask.set_audio(&audio);
        let picked = match media.get_display_media_with_constraints(&ask) {
            Ok(p) => JsFuture::from(p).await,
            Err(e) => Err(e),
        };
        let stream: MediaStream = match picked {
            Ok(s) => s.unchecked_into(),
            Err(e) => return home(&format!("Schermo non condiviso: {}", explain(&e))),
        };
        if let Err(e) = begin(stream, room, pin, key, params, link).await {
            stop();
            home(&e);
        }
    });
}

async fn begin(
    stream: MediaStream,
    room: String,
    pin: String,
    key: String,
    params: Params,
    link: bool,
) -> Result<(), String> {
    let js = |e: JsValue| explain(&e);
    let video: HtmlVideoElement = document().create_element("video").map_err(js)?.unchecked_into();
    video.set_muted(true);
    video.set_src_object(Some(&stream));
    JsFuture::from(video.play().map_err(js)?).await.map_err(js)?;
    let canvas: HtmlCanvasElement = document().create_element("canvas").map_err(js)?.unchecked_into();
    // "Interrompi condivisione" del browser chiude anche qui.
    let ended = Closure::<dyn FnMut()>::new(|| {
        later(0, || {
            stop();
            home("Condivisione terminata.");
        })
    });
    if let Some(t) = stream.get_video_tracks().get(0).dyn_ref::<MediaStreamTrack>() {
        t.set_onended(Some(ended.as_ref().unchecked_ref()));
    }
    let rust = if params.codec == Codec::H264 { None } else { Some(encoder(&params)?) };
    stage(true);
    draw_shapes(&[]);
    show("copy", link);
    if link {
        set_link(&room, &pin);
    }
    crate::draw::tools(true, true);
    show("face", true);
    pressed("face", false);
    let heard = stream.get_audio_tracks().length() > 0 && voice::supported();
    show("sound", heard);
    text("sound", "Audio del computer");
    pressed("sound", heard);
    if heard {
        voice::share(stream.clone(), sound);
    }
    text("stats", "");
    text("message", "Collegamento…");
    let clock = Clock::new(params.fps).map_err(js)?;
    let owner = window().crypto().map_err(js)?.random_uuid();
    let hello = Msg::Hello { version: VERSION, role: Role::Publisher, room, pin, key, owner, web: true };
    CASTER.set(Some(Caster {
        socket: None,
        hello,
        params,
        stream,
        video,
        canvas,
        rust,
        browser: None,
        live: false,
        joined: false,
        state: State::Live,
        want_key: true,
        seq: 0,
        viewers: 0,
        meter: Meter::default(),
        shapes: Vec::new(),
        face: None,
        sound: heard,
        sent: 0,
        path: Path::Server,
        near: None,
        _clock: clock,
        _ended: ended,
    }));
    connect();
    Ok(())
}

fn connect() {
    CASTER.with_borrow_mut(|c| {
        if let Some(c) = c {
            c.socket = Some(Socket::open(c.hello.clone(), event));
        }
    });
}

/// Dal collegamento diretto.
fn news(token: &str, n: News) {
    let token = token.to_string();
    later(0, move || {
        CASTER.with_borrow_mut(|c| {
            let Some(c) = c.as_mut().filter(|c| c.near.as_ref().is_some_and(|n| n.0 == token)) else { return };
            match n {
                News::Say(m) => c.tell(&m),
                News::Open => (c.path, c.want_key) = (Path::ToDirect, true),
                News::Closed => {
                    // Se non era riuscito si riprova più tardi.
                    let wait = if c.path == Path::Direct { 5_000 } else { 30_000 };
                    c.apart();
                    later(wait, || {
                        CASTER.with_borrow(|c| {
                            if let Some(c) = c.as_ref().filter(|c| c.near.is_none() && c.viewers == 1) {
                                c.tell(&Msg::Again);
                            }
                        })
                    });
                }
                _ => {}
            }
        })
    });
}

fn event(e: Event) {
    let fatal = CASTER.with_borrow_mut(|c| {
        let c = c.as_mut()?;
        match e {
            Event::Msg(Msg::Welcome) => {
                (c.live, c.joined, c.want_key) = (true, true, true);
                c.announce();
                c.sketch();
            }
            Event::Msg(Msg::NeedKey) => c.want_key = true,
            Event::Msg(Msg::Viewers { count }) => {
                c.viewers = count;
                if count != 1 {
                    c.apart();
                }
            }
            // Solo se l'ha deciso chi gestisce la room.
            Event::Msg(Msg::Meet { token, stun, must: true, web: true }) => {
                c.apart();
                let t = token.clone();
                c.near = Near::start(true, token.clone(), &stun, false, move |n| news(&t, n)).ok().map(|n| (token, n));
            }
            Event::Msg(m @ Msg::Peer { .. }) => {
                if let Some((_, n)) = &c.near {
                    n.hear(m);
                }
            }
            Event::Msg(Msg::Error { message }) if !c.joined => return Some(message),
            Event::Closed => {
                c.live = false;
                c.apart();
                text("message", "Connessione persa, riprovo…");
                later(2000, connect);
            }
            _ => {}
        }
        None
    });
    if let Some(m) = fatal {
        later(0, move || {
            stop();
            home(&format!("Impossibile trasmettere: {m}."));
        });
    }
}

/// Pausa e oscura: premere di nuovo lo stesso tasto riprende.
pub fn toggle(state: State) {
    CASTER.with_borrow_mut(|c| {
        if let Some(c) = c {
            let next = if c.state == state { State::Live } else { state };
            if c.state == State::Blank && next == State::Paused {
                c.black();
            }
            c.state = next;
            c.want_key |= c.state == State::Live;
            c.announce();
        }
    });
}

fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let nh = if max == 0 { h } else { h.min(max) };
    ((w as u64 * nh as u64 / h as u64) as u32 & !1, nh & !1)
}

impl Caster {
    fn tell(&self, m: &Msg) {
        if let Some(s) = self.socket.as_ref().filter(|_| self.live) {
            s.send(m);
        }
    }

    /// Si torna a passare dal server.
    fn apart(&mut self) {
        self.near = None;
        self.path = match self.path {
            Path::Direct | Path::ToServer => Path::ToServer,
            _ => Path::Server,
        };
        self.want_key |= self.path == Path::ToServer;
    }

    fn queued(&self) -> u32 {
        match (&self.near, self.path) {
            (Some((_, n)), Path::Direct) => n.queued(),
            _ => self.socket.as_ref().map_or(0, |s| s.ws.buffered_amount()),
        }
    }

    fn out(&mut self, b: &[u8]) {
        match (&self.near, self.path) {
            // Se cade in questo istante lo dice lui, e si riparte da un'immagine completa.
            (Some((_, n)), Path::Direct) => drop(n.frame(b)),
            _ => {
                if let Some(s) = &self.socket {
                    let _ = s.ws.send_with_u8_array(b);
                }
            }
        }
    }

    /// La pausa rimanda l'ultima immagine: dopo "oscura" deve essere nera.
    fn black(&self) {
        let own = self.canvas.get_context("2d").ok().flatten().map(|c| c.unchecked_into());
        for c in [Some(context("screen")), own].into_iter().flatten() {
            let c: web_sys::CanvasRenderingContext2d = c;
            c.set_fill_style_str("#000");
            c.fill_rect(0.0, 0.0, 16384.0, 16384.0);
        }
    }

    fn sketch(&self) {
        if let Some(s) = self.socket.as_ref().filter(|_| self.live) {
            s.send(&Msg::Shapes { shapes: self.shapes.clone() });
        }
    }

    fn announce(&self) {
        if let Some(s) = self.socket.as_ref().filter(|_| self.live) {
            s.send(&Msg::Status { state: self.state });
        }
        pressed("pause", self.state == State::Paused);
        pressed("blank", self.state == State::Blank);
        text(
            "message",
            match self.state {
                State::Paused => "In pausa: chi guarda vede l'ultima immagine",
                State::Blank => "Oscurato: chi guarda vede nero",
                _ => "",
            },
        );
    }

    fn tick(&mut self) -> Result<(), String> {
        if let Some(s) = self.meter.tick() {
            let people = match self.viewers {
                1 => "1 spettatore".to_string(),
                n => format!("{n} spettatori"),
            };
            let state = if self.live { "In onda" } else { "Scollegato" };
            let near = if self.path == Path::Direct { " · diretto" } else { "" };
            text("stats", &format!("{state} · {people} · {s}{near}"));
        }
        let (vw, vh) = (self.video.video_width(), self.video.video_height());
        let queued = self.queued();
        if !self.live || vw < 2 || vh < 2 || queued > MAX_QUEUED {
            return Ok(());
        }
        let paused = self.state == State::Paused;
        if self.state == State::Blank || paused && !self.want_key {
            return Ok(());
        }
        let (w, h) = fit(vw, vh, self.params.max_height);
        if w < 2 || h < 2 {
            return Ok(());
        }
        if !paused {
            resize(w, h);
        }
        let preview = context("screen");
        let js = |e: JsValue| explain(&e);
        let draw = |c: &web_sys::CanvasRenderingContext2d| {
            // In pausa si rimanda quello che c'è già sul canvas.
            if paused {
                return Ok(());
            }
            c.draw_image_with_html_video_element_and_dw_and_dh(&self.video, 0.0, 0.0, w as f64, h as f64)?;
            self.face.as_ref().map_or(Ok(()), |f| f.corner(c, w as f64, h as f64))
        };
        draw(&preview).map_err(js)?;
        if let Some(enc) = &mut self.rust {
            if (self.canvas.width(), self.canvas.height()) != (w, h) {
                self.canvas.set_width(w);
                self.canvas.set_height(h);
            }
            let opts = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&opts, &"willReadFrequently".into(), &JsValue::TRUE);
            let c: web_sys::CanvasRenderingContext2d =
                self.canvas.get_context_with_context_options("2d", &opts).map_err(js)?.unwrap().unchecked_into();
            draw(&c).map_err(js)?;
            let rgba = c.get_image_data(0, 0, w as i32, h as i32).map_err(js)?.data().0;
            for e in enc.encode(&Frame { width: w, height: h, rgba }, self.want_key)? {
                self.want_key &= !e.key;
                self.send(&e);
            }
            return Ok(());
        }
        if self.browser.as_ref().is_none_or(|b| b.size != (w, h)) {
            self.browser = Some(H264::new(&self.params, w, h)?);
            self.want_key = true;
        }
        let canvas: HtmlCanvasElement = get("screen");
        if self.browser.as_ref().unwrap().encode(&canvas, self.want_key)? {
            self.want_key = false;
        }
        Ok(())
    }

    fn send(&mut self, e: &Encoded) {
        // Il browser comprime in differita: niente deve uscire dopo "oscura".
        if self.state == State::Blank {
            return;
        }
        let b = pack(self.params.codec, self.seq, js_sys::Date::now() as u64, e);
        self.seq = self.seq.wrapping_add(1);
        self.meter.add(b.len());
        self.path = match self.path {
            Path::ToDirect if e.key => Path::Direct,
            Path::ToServer if e.key => Path::Server,
            Path::ToServer => return,
            p => p,
        };
        self.out(&b);
    }
}

struct H264 {
    enc: VideoEncoder,
    size: (u32, u32),
    started: f64,
    _keep: (Callback<EncodedVideoChunk>, Callback<JsValue>),
}

impl H264 {
    fn new(p: &Params, w: u32, h: u32) -> Result<Self, String> {
        if !js_sys::Reflect::has(&window(), &"VideoEncoder".into()).unwrap_or(false) {
            return Err("Questo browser non sa creare H.264: scegli Riquadri.".into());
        }
        let output = Closure::<dyn FnMut(EncodedVideoChunk)>::new(move |c: EncodedVideoChunk| {
            let mut data = vec![0; c.byte_length() as usize];
            if c.copy_to_with_u8_slice(&mut data).is_err() {
                return;
            }
            let e = Encoded { key: c.type_() == EncodedVideoChunkType::Key, width: w, height: h, data };
            CASTER.with(|k| {
                if let Ok(mut k) = k.try_borrow_mut() {
                    if let Some(k) = k.as_mut() {
                        k.send(&e);
                    }
                }
            });
        });
        let error = Closure::<dyn FnMut(JsValue)>::new(|e: JsValue| {
            let m = format!("Il browser non riesce a creare H.264 ({}). Scegli Riquadri.", explain(&e));
            later(0, move || {
                stop();
                home(&m);
            });
        });
        let js = |e: JsValue| explain(&e);
        let init = VideoEncoderInit::new(error.as_ref().unchecked_ref(), output.as_ref().unchecked_ref());
        let enc = VideoEncoder::new(&init).map_err(js)?;
        // Baseline 5.1: il decoder dell'app desktop lo legge sempre.
        let cfg = VideoEncoderConfig::new("avc1.42E033", h, w);
        cfg.set_bitrate(p.bitrate_kbps * 1000);
        cfg.set_framerate(p.fps as f64);
        cfg.set_latency_mode(LatencyMode::Realtime);
        let avc = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&avc, &"format".into(), &"annexb".into());
        let _ = js_sys::Reflect::set(&cfg, &"avc".into(), &avc);
        enc.configure(&cfg).map_err(js)?;
        Ok(Self { enc, size: (w, h), started: now(), _keep: (output, error) })
    }

    /// Falso se l'encoder è indietro e il frame è stato saltato.
    fn encode(&self, canvas: &HtmlCanvasElement, key: bool) -> Result<bool, String> {
        if self.enc.encode_queue_size() > 2 {
            return Ok(false);
        }
        let js = |e: JsValue| explain(&e);
        let init = web_sys::VideoFrameInit::new();
        init.set_timestamp_f64((now() - self.started) * 1000.0);
        let f = VideoFrame::new_with_html_canvas_element_and_video_frame_init(canvas, &init).map_err(js)?;
        let opts = VideoEncoderEncodeOptions::new();
        opts.set_key_frame(key);
        let done = self.enc.encode_with_options(&f, &opts).map_err(js);
        f.close();
        done.map(|_| true)
    }
}

impl Drop for H264 {
    fn drop(&mut self) {
        let _ = self.enc.close();
    }
}
