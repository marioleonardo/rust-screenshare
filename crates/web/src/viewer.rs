use crate::dom::*;
use crate::home::set_link;
use crate::near::{Near, News};
use crate::voice;
use std::cell::RefCell;
use video::proto::{unpack, unpack_sound, Msg, Paths, Role, Shape, ShapeKind, State, VideoHeader, VERSION};
use video::{decoder, Codec, Decoder, Frame};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{Clamped, JsCast};
use web_sys::{
    CanvasRenderingContext2d, EncodedVideoChunk, EncodedVideoChunkInit, EncodedVideoChunkType, HtmlCanvasElement,
    ImageData, VideoDecoder, VideoDecoderConfig, VideoDecoderInit, VideoFrame,
};

struct Viewer {
    socket: Option<Socket>,
    room: String,
    pin: String,
    joined: bool,
    waiting_key: bool,
    rust: Option<(Codec, Box<dyn Decoder>)>,
    browser: Option<H264>,
    frame: Frame,
    meter: Meter,
    /// Si sente l'audio del computer di chi trasmette. Lo decide chi guarda.
    sound: bool,
    /// Il collegamento diretto con chi trasmette, se si è in due.
    near: Option<(String, Near)>,
    paths: Paths,
}

thread_local! {
    static VIEWER: RefCell<Option<Viewer>> = const { RefCell::new(None) };
}

pub fn context(id: &str) -> CanvasRenderingContext2d {
    get::<HtmlCanvasElement>(id).get_context("2d").unwrap().unwrap().unchecked_into()
}

/// `link`: si può condividere. Gli schermi del team no, il loro indirizzo resta nascosto.
pub fn start(room: &str, pin: &str, link: bool) {
    stage(false);
    show("copy", link);
    show("sound", false);
    text("sound", "Attiva audio");
    pressed("sound", false);
    if link {
        set_link(room, pin);
    }
    draw_shapes(&[]);
    text("stats", "");
    text("message", "Collegamento…");
    VIEWER.set(Some(Viewer {
        socket: None,
        room: room.into(),
        pin: pin.into(),
        joined: false,
        waiting_key: true,
        rust: None,
        browser: None,
        frame: Frame::default(),
        meter: Meter::default(),
        sound: false,
        near: None,
        paths: Paths::default(),
    }));
    connect();
}

pub fn stop() {
    voice::hush(voice::COMPUTER);
    show("sound", false);
    VIEWER.set(None);
}

/// Il pulsante compare quando arriva il primo suono.
pub fn toggle_sound() {
    let on = VIEWER.with_borrow_mut(|v| {
        v.as_mut().is_some_and(|v| {
            v.sound = !v.sound;
            v.sound
        })
    });
    if on {
        voice::wake();
    } else {
        voice::hush(voice::COMPUTER);
    }
    text("sound", if on { "Audio attivo" } else { "Attiva audio" });
    pressed("sound", on);
}

fn connect() {
    VIEWER.with_borrow_mut(|v| {
        if let Some(v) = v {
            v.joined = false;
            v.waiting_key = true;
            (v.near, v.paths) = (None, Paths::default());
            v.socket = Some(Socket::open(
                Msg::Hello {
                    version: VERSION,
                    role: Role::Viewer,
                    room: v.room.clone(),
                    pin: v.pin.clone(),
                    key: String::new(),
                    owner: String::new(),
                    web: true,
                },
                event,
            ));
        }
    });
}

/// Dal collegamento diretto.
fn news(token: &str, n: News) {
    match n {
        News::Say(m) => VIEWER.with_borrow(|v| {
            if let Some(s) = v.as_ref().and_then(|v| v.socket.as_ref()) {
                s.send(&m);
            }
        }),
        News::Frame(b) => VIEWER.with_borrow_mut(|v| {
            if let Some(v) = v.as_mut().filter(|v| v.near.as_ref().is_some_and(|n| n.0 == token)) {
                v.receive(true, &b);
            }
        }),
        News::Closed => {
            let token = token.to_string();
            later(0, move || {
                VIEWER.with_borrow_mut(|v| {
                    let Some(v) = v else { return };
                    if v.near.take_if(|n| n.0 == token).is_some() {
                        if let Some(s) = &v.socket {
                            s.send(&Msg::NeedKey);
                        }
                    }
                })
            });
        }
        _ => {}
    }
}

fn event(e: Event) {
    let leave = VIEWER.with_borrow_mut(|v| {
        let v = v.as_mut()?;
        match e {
            Event::Binary(b) => v.receive(false, &b),
            // Solo se l'ha deciso chi gestisce la room.
            Event::Msg(Msg::Meet { token, stun, must: true, web: true }) => {
                let t = token.clone();
                v.near = Near::start(false, token.clone(), &stun, false, move |n| news(&t, n)).ok().map(|n| (token, n));
            }
            Event::Msg(m @ Msg::Peer { .. }) => {
                if let Some((_, n)) = &v.near {
                    n.hear(m);
                }
            }
            Event::Msg(Msg::Welcome) => {
                v.joined = true;
                text("message", "In attesa dell'immagine…");
            }
            Event::Msg(Msg::Status { state }) => match state {
                State::Live => text("message", if v.waiting_key { "In attesa dell'immagine…" } else { "" }),
                State::Paused => text("message", "In pausa"),
                State::Blank => {
                    // Un'immagine ancora in decodifica non deve comparire sopra il nero.
                    v.browser = None;
                    let c = context("screen");
                    c.set_fill_style_str("#000");
                    c.fill_rect(0.0, 0.0, 16384.0, 16384.0);
                    v.waiting_key = true;
                    text("message", "Schermo oscurato da chi trasmette");
                }
                State::Ended => return Some("La trasmissione è finita.".to_string()),
            },
            Event::Msg(Msg::Shapes { shapes }) => draw_shapes(&shapes),
            Event::Msg(Msg::Error { message }) if !v.joined => {
                return Some(format!("Impossibile entrare: {message}."));
            }
            Event::Msg(_) => {}
            Event::Closed => {
                text("message", "Connessione persa, riprovo…");
                later(2000, connect);
            }
        }
        None
    });
    if let Some(message) = leave {
        // Fuori dal prestito: lasciare il socket richiama il browser.
        later(0, move || {
            stop();
            let _ = window().location().set_hash("");
            home(&message);
        });
    }
}

impl Viewer {
    fn receive(&mut self, direct: bool, b: &[u8]) {
        if let Some((seq, opus)) = unpack_sound(b) {
            self.meter.sound(b.len());
            show("sound", voice::supported());
            if self.sound {
                voice::play(voice::COMPUTER, seq, opus);
            }
            return;
        }
        if !self.paths.take(direct, b) {
            return;
        }
        if let Err(e) = self.video(b) {
            self.waiting_key = true;
            self.browser = None;
            if let Some(fatal) = e.strip_prefix('!') {
                text("message", fatal);
            } else if let Some(s) = &self.socket {
                s.send(&Msg::NeedKey);
            }
        }
        if let Some(s) = self.meter.tick() {
            let near = self.near.as_ref().filter(|n| direct && n.1.open());
            let near = near.map_or(String::new(), |n| format!(" · diretto, {:.0} ms", n.1.rtt()));
            text("stats", &format!("{}×{} · {s}{near}", self.frame.width, self.frame.height));
        }
    }

    /// Un errore che inizia con '!' è definitivo e va mostrato.
    fn video(&mut self, b: &[u8]) -> Result<(), String> {
        let (h, data) = unpack(b)?;
        if self.waiting_key && !h.key {
            return Ok(());
        }
        self.meter.add(b.len());
        if h.codec.is_h264() {
            (self.frame.width, self.frame.height) = (h.width, h.height);
            if self.browser.is_none() {
                self.browser = Some(H264::new(data)?);
            }
            self.browser.as_ref().unwrap().decode(&h, data)?;
        } else {
            if self.rust.as_ref().is_none_or(|(c, _)| *c != h.codec) {
                self.rust = Some((h.codec, decoder(h.codec)?));
                self.frame = Frame::default();
            }
            let (_, d) = self.rust.as_mut().unwrap();
            d.decode(data, h.width, h.height, &mut self.frame)?;
            let img = ImageData::new_with_u8_clamped_array_and_sh(Clamped(&self.frame.rgba), h.width, h.height);
            resize(h.width, h.height);
            let _ = context("screen").put_image_data(&img.map_err(|e| explain(&e))?, 0, 0);
        }
        if self.waiting_key {
            self.waiting_key = false;
            text("message", "");
        }
        Ok(())
    }
}

/// Cambiare misura a un canvas lo svuota: solo se serve.
pub fn resize(w: u32, h: u32) {
    let c: HtmlCanvasElement = get("screen");
    if (c.width(), c.height()) != (w, h) {
        c.set_width(w);
        c.set_height(h);
        let o: HtmlCanvasElement = get("overlay");
        o.set_width(w);
        o.set_height(h);
        redraw(None);
    }
}

thread_local! {
    static SHAPES: RefCell<Vec<Shape>> = const { RefCell::new(Vec::new()) };
}

/// L'immagine di prima, uguale: serve a chi la copia da un'altra parte.
pub fn again() {
    let c = context("screen");
    let _ = c.draw_image_with_html_canvas_element(&c.canvas().unwrap(), 0.0, 0.0);
}

/// I disegni di adesso, più quello che si sta facendo.
pub fn redraw(new: Option<&Shape>) {
    let old = SHAPES.with_borrow(|s| s.clone());
    match new {
        Some(n) => paint(&[&old[..], std::slice::from_ref(n)].concat()),
        None => paint(&old),
    }
}

pub fn draw_shapes(shapes: &[Shape]) {
    SHAPES.set(shapes.to_vec());
    paint(shapes);
}

fn paint(shapes: &[Shape]) {
    let c = context("overlay");
    let canvas = c.canvas().unwrap();
    let (w, h) = (canvas.width() as f64, canvas.height() as f64);
    c.clear_rect(0.0, 0.0, w, h);
    let thick = (h / 300.0).max(2.0);
    let size = (h / 40.0).max(14.0);
    // Il contorno scuro li tiene leggibili su qualunque sfondo.
    let halo = "rgba(0,0,0,.67)";
    c.set_text_align("center");
    c.set_text_baseline("middle");
    c.set_font(&format!("{size}px sans-serif"));
    for s in shapes {
        let [r, g, b, a] = s.color;
        let color = format!("rgba({r},{g},{b},{})", a as f64 / 255.0);
        let (x1, y1) = (s.from[0] as f64 * w, s.from[1] as f64 * h);
        let (x2, y2) = (s.to[0] as f64 * w, s.to[1] as f64 * h);
        if s.kind == ShapeKind::Text {
            let tw = c.measure_text(&s.text).map_or(0.0, |m| m.width());
            c.set_fill_style_str(halo);
            c.fill_rect(x1 - tw / 2.0 - 4.0, y1 - size * 0.7, tw + 8.0, size * 1.4);
            c.set_fill_style_str(&color);
            let _ = c.fill_text(&s.text, x1, y1);
            continue;
        }
        c.begin_path();
        if s.kind == ShapeKind::Circle {
            let _ = c.arc(x1, y1, (x2 - x1).hypot(y2 - y1), 0.0, std::f64::consts::TAU);
        } else {
            c.move_to(x1, y1);
            c.line_to(x2, y2);
        }
        if s.kind == ShapeKind::Arrow {
            let angle = (y2 - y1).atan2(x2 - x1);
            for turn in [2.6, -2.6] {
                c.move_to(x2, y2);
                c.line_to(x2 + h / 45.0 * (angle + turn).cos(), y2 + h / 45.0 * (angle + turn).sin());
            }
        }
        for (style, width) in [(halo, thick + 3.0), (color.as_str(), thick)] {
            c.set_stroke_style_str(style);
            c.set_line_width(width);
            c.stroke();
        }
    }
}

/// H.264 passa dal decoder del browser, che di solito usa la scheda video.
struct H264 {
    dec: VideoDecoder,
    _keep: (Callback<VideoFrame>, Callback<JsValue>),
}

impl H264 {
    fn new(data: &[u8]) -> Result<Self, String> {
        if !js_sys::Reflect::has(&window(), &"VideoDecoder".into()).unwrap_or(false) {
            return Err("!Per vedere H.264 serve una pagina HTTPS e un browser recente. Chi trasmette può scegliere il modulo Riquadri.".into());
        }
        let output = Closure::<dyn FnMut(VideoFrame)>::new(|f: VideoFrame| {
            resize(f.display_width(), f.display_height());
            let _ = context("screen").draw_image_with_video_frame(&f, 0.0, 0.0);
            f.close();
        });
        let error = Closure::<dyn FnMut(JsValue)>::new(|e: JsValue| {
            text("message", &format!("Il browser non riesce a decodificare H.264: {}", explain(&e)));
        });
        let init = VideoDecoderInit::new(error.as_ref().unchecked_ref(), output.as_ref().unchecked_ref());
        let dec = VideoDecoder::new(&init).map_err(|e| explain(&e))?;
        let cfg = VideoDecoderConfig::new(&codec_string(data).ok_or("intestazione H.264 mancante")?);
        cfg.set_optimize_for_latency(true);
        dec.configure(&cfg).map_err(|e| format!("!{}", explain(&e)))?;
        Ok(Self { dec, _keep: (output, error) })
    }

    fn decode(&self, h: &VideoHeader, data: &[u8]) -> Result<(), String> {
        let kind = if h.key { EncodedVideoChunkType::Key } else { EncodedVideoChunkType::Delta };
        let init = EncodedVideoChunkInit::new_with_u8_array(&js_sys::Uint8Array::from(data), 0, kind);
        init.set_timestamp_f64(h.seq as f64 * 1000.0);
        let chunk = EncodedVideoChunk::new(&init).map_err(|e| explain(&e))?;
        self.dec.decode(&chunk).map_err(|e| explain(&e))
    }
}

impl Drop for H264 {
    fn drop(&mut self) {
        let _ = self.dec.close();
    }
}

/// "avc1.PPCCLL" letto dall'SPS.
fn codec_string(data: &[u8]) -> Option<String> {
    let at = data.windows(4).position(|w| w[..3] == [0, 0, 1] && w[3] & 31 == 7)?;
    let b = data.get(at + 4..at + 7)?;
    Some(format!("avc1.{:02X}{:02X}{:02X}", b[0], b[1], b[2]))
}
