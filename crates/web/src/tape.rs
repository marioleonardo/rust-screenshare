//! Registra sul proprio computer quello che si vede e si sente, avvisando tutti.

use crate::dom::window;
use crate::dom::*;
use crate::{chat, look, team, voice};
use std::cell::RefCell;
use video::look::Icon;
use video::team::Ask;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

struct Tape {
    rec: MediaRecorder,
    /// Dove si è detto che si registra.
    told: Vec<u32>,
    screen: bool,
    since: f64,
    _keep: (Callback<BlobEvent>, Closure<dyn FnMut()>),
}

thread_local! {
    static TAPE: RefCell<Option<Tape>> = const { RefCell::new(None) };
}

/// I browser non scrivono tutti lo stesso formato.
const SCREEN: [(&str, &str); 2] = [("video/webm", "webm"), ("video/mp4", "mp4")];
const VOICES: [(&str, &str); 2] = [("audio/webm", "webm"), ("audio/mp4", "m4a")];

pub fn offered() -> bool {
    js_sys::Reflect::has(&window(), &"MediaRecorder".into()).unwrap_or(false) && voice::supported()
}

pub fn on() -> bool {
    TAPE.with_borrow(|t| t.is_some())
}

pub fn setup() {
    crate::dom::on("rec", "click", || flip(true));
    crate::dom::on("crec", "click", || flip(false));
    let ask = Closure::<dyn FnMut(web_sys::Event)>::new(|e: web_sys::Event| {
        if on() {
            e.prevent_default();
        }
    });
    let _ = window().add_event_listener_with_callback("beforeunload", ask.as_ref().unchecked_ref());
    ask.forget();
}

/// Con lo schermo aperto si registra anche quello, da qualunque pulsante.
fn flip(screen: bool) {
    if on() {
        return stop();
    }
    let screen = screen || !get::<HtmlElement>("stage").hidden();
    if let Err(e) = start(screen) {
        voice::untape();
        let e = format!("Non si riesce a registrare: {}", explain(&e));
        text("message", &e);
        text("notice", &e);
        show("notice", true);
        later(6000, || {
            show("notice", false);
            text("message", "");
        });
    }
}

fn start(screen: bool) -> Result<(), JsValue> {
    let stream = MediaStream::new()?;
    for t in voice::tape()?.get_audio_tracks() {
        stream.add_track(t.unchecked_ref());
    }
    if screen {
        let seen = get::<HtmlCanvasElement>("screen").capture_stream()?;
        for t in seen.get_video_tracks() {
            stream.add_track(t.unchecked_ref());
        }
    }
    let kinds = if screen { SCREEN } else { VOICES };
    let (kind, tail) =
        *kinds.iter().find(|k| MediaRecorder::is_type_supported(k.0)).ok_or("formato non disponibile")?;
    let o = MediaRecorderOptions::new();
    o.set_mime_type(kind);
    o.set_video_bits_per_second(4_000_000);
    o.set_audio_bits_per_second(96_000);
    let rec = MediaRecorder::new_with_media_stream_and_media_recorder_options(&stream, &o)?;
    let parts = js_sys::Array::new();
    let all = parts.clone();
    let part = Closure::<dyn FnMut(BlobEvent)>::new(move |e: BlobEvent| {
        if let Some(b) = e.data().filter(|b| b.size() > 0.0) {
            all.push(&b);
        }
    });
    let done = Closure::<dyn FnMut()>::new(move || {
        let bag = BlobPropertyBag::new();
        bag.set_type(kind);
        if let Ok(b) = Blob::new_with_blob_sequence_and_options(&parts, &bag) {
            chat::save_as(&b, &format!("Rustrovo {}.{tail}", stamp()));
        }
        // Non mentre il browser sta ancora chiamando questa funzione.
        later(0, finish);
    });
    rec.set_ondataavailable(Some(part.as_ref().unchecked_ref()));
    rec.set_onstop(Some(done.as_ref().unchecked_ref()));
    rec.start_with_time_slice(1000)?;
    TAPE.set(Some(Tape { rec, told: Vec::new(), screen, since: now(), _keep: (part, done) }));
    if screen {
        crate::viewer::again();
    }
    check();
    clock();
    Ok(())
}

fn stamp() -> String {
    let d = js_sys::Date::new_0();
    let n = [d.get_full_year(), d.get_month() + 1, d.get_date(), d.get_hours(), d.get_minutes()];
    format!("{}-{:02}-{:02} {:02}.{:02}", n[0], n[1], n[2], n[3], n[4])
}

/// Ferma e salva.
pub fn stop() {
    let live = TAPE.with_borrow(|t| t.as_ref().map(|t| t.rec.clone()));
    // Il file si salva quando il browser ha finito di scriverlo.
    if let Some(rec) = live.filter(|r| r.state() != RecordingState::Inactive) {
        let _ = rec.stop();
    }
}

fn finish() {
    let told = TAPE.take().map_or(Vec::new(), |t| t.told);
    told.into_iter().for_each(|share| team::ask(Ask::Recording { share, on: false }));
    voice::untape();
    buttons();
}

/// Si è entrati o usciti da qualche parte: chi c'è deve sapere che si registra.
pub fn check() {
    let places = team::places();
    let new = TAPE.with_borrow_mut(|t| {
        let t = t.as_mut()?;
        if places.is_empty() || t.screen && get::<HtmlElement>("stage").hidden() {
            return Some(Err(()));
        }
        let new: Vec<u32> = places.iter().copied().filter(|p| !t.told.contains(p)).collect();
        t.told = places;
        Some(Ok(new))
    });
    match new {
        Some(Ok(new)) => new.into_iter().for_each(|share| team::ask(Ask::Recording { share, on: true })),
        Some(Err(())) => stop(),
        None => {}
    }
    buttons();
}

/// Dopo una caduta gli altri non lo sanno più.
pub fn again() {
    TAPE.with_borrow_mut(|t| t.iter_mut().for_each(|t| t.told.clear()));
    check();
}

fn buttons() {
    let since = TAPE.with_borrow(|t| t.as_ref().map(|t| (now() - t.since) as u64 / 1000));
    let name = since.map_or("Registra".into(), |s| format!("Ferma {}:{:02}", s / 60, s % 60));
    text("rec", &name);
    let icon = if since.is_some() { Icon::Stop } else { Icon::Record };
    look::named("crec", icon, &name);
    pressed("rec", since.is_some());
    pressed("crec", since.is_some());
}

fn clock() {
    if on() {
        buttons();
        later(1000, clock);
    }
}
