//! Voce e audio condiviso nel browser: Opus con i codec del browser, eco e rumore tolti dal browser stesso.

use crate::dom::window;
use crate::dom::*;
use std::cell::RefCell;
use std::collections::HashMap;
use video::team::{RATE, SAMPLES};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::*;

/// Oltre questo ritardo accumulato si salta, invece di restare indietro.
const MAX_LATE: f64 = 0.25;

/// L'audio del computer di chi trasmette, tra le voci delle persone.
pub const COMPUTER: u32 = u32::MAX;

struct Speaker {
    dec: AudioDecoder,
    _keep: (Callback<AudioData>, Callback<JsValue>),
}

struct Mic {
    stream: MediaStream,
    source: MediaStreamAudioSourceNode,
    node: AudioWorkletNode,
    enc: AudioEncoder,
    _keep: (Callback<EncodedAudioChunk>, Callback<JsValue>, Callback<MessageEvent>),
}

impl Drop for Mic {
    fn drop(&mut self) {
        // Spegne anche la spia del browser.
        for t in self.stream.get_tracks() {
            t.unchecked_into::<MediaStreamTrack>().stop();
        }
        if let Ok(p) = self.node.port() {
            p.set_onmessage(None);
            let _ = p.post_message(&JsValue::NULL);
        }
        let _ = self.node.disconnect();
        let _ = self.enc.close();
    }
}

#[derive(Default)]
struct Audio {
    ctx: Option<AudioContext>,
    speakers: HashMap<u32, Speaker>,
    next: HashMap<u32, f64>,
    /// Quando si è sentito ognuno l'ultima volta.
    heard: HashMap<u32, f64>,
    mic: Option<Mic>,
    /// Il messaggio vocale che si sta registrando.
    memo: Option<Mic>,
    /// L'audio del computer che si sta trasmettendo.
    share: Option<Mic>,
    /// Quello che si sta registrando: le voci degli altri e la mia.
    tape: Option<MediaStreamAudioDestinationNode>,
    packets: Vec<Vec<u8>>,
    /// Cambia a ogni apertura o chiusura: un permesso arrivato tardi non apre nulla.
    turn: u32,
}

thread_local! {
    static AUDIO: RefCell<Audio> = RefCell::default();
}

fn context(a: &mut Audio) -> Result<AudioContext, JsValue> {
    if a.ctx.is_none() {
        let o = AudioContextOptions::new();
        o.set_sample_rate(RATE as f32);
        a.ctx = Some(AudioContext::new_with_context_options(&o)?);
    }
    let c = a.ctx.clone().unwrap();
    let _ = c.resume();
    Ok(c)
}

pub fn supported() -> bool {
    ["AudioDecoder", "AudioEncoder"].iter().all(|k| js_sys::Reflect::has(&window(), &(*k).into()).unwrap_or(false))
}

/// Comincia un messaggio vocale. Va chiamata solo su un gesto della persona.
pub fn record(done: impl FnOnce(Result<(), String>) + 'static) {
    AUDIO.with_borrow_mut(|a| (a.memo, a.packets) = (None, Vec::new()));
    let take = |p| {
        let _ = AUDIO.with(|a| a.try_borrow_mut().map(|mut a| a.packets.push(p)));
    };
    spawn_local(async move {
        let r = open(take, false).await;
        done(r.map(|m| AUDIO.with_borrow_mut(|a| a.memo = Some(m))).map_err(|e| explain(&e)));
    });
}

/// Quello registrato finora; il microfono si chiude.
pub fn recorded() -> Vec<Vec<u8>> {
    let memo = AUDIO.with_borrow_mut(|a| a.memo.take());
    drop(memo);
    AUDIO.with_borrow_mut(|a| std::mem::take(&mut a.packets))
}

/// Va chiamata su un gesto della persona, o il browser resta muto.
pub fn wake() {
    let _ = AUDIO.with_borrow_mut(context);
}

/// Smette di suonare uno solo.
pub fn hush(by: u32) {
    AUDIO.with_borrow_mut(|a| {
        a.next.remove(&by);
        if let Some(s) = a.speakers.remove(&by) {
            let _ = s.dec.close();
        }
    });
}

/// Si sente adesso.
pub fn talking(by: u32) -> bool {
    AUDIO.with_borrow(|a| a.heard.get(&by).is_some_and(|t| now() - t < 400.0))
}

pub fn play(by: u32, seq: u32, opus: &[u8]) {
    AUDIO.with_borrow_mut(|a| {
        a.heard.insert(by, now());
        if context(a).is_err() {
            return;
        }
        if a.speakers.get(&by).is_none_or(|s| s.dec.state() == CodecState::Closed) {
            let Ok(s) = speaker(by) else { return };
            a.speakers.insert(by, s);
        }
        let data = js_sys::Uint8Array::from(opus);
        let init = EncodedAudioChunkInit::new_with_u8_array(
            &data,
            (seq % 100_000) as i32 * 20_000,
            EncodedAudioChunkType::Key,
        );
        if let Ok(c) = EncodedAudioChunk::new(&init) {
            let _ = a.speakers[&by].dec.decode(&c);
        }
    });
}

fn speaker(by: u32) -> Result<Speaker, JsValue> {
    let output = Closure::<dyn FnMut(AudioData)>::new(move |d: AudioData| {
        let _ = AUDIO.with(|a| a.try_borrow_mut().map(|mut a| sound(&mut a, by, &d)));
        d.close();
    });
    let error = Closure::<dyn FnMut(JsValue)>::new(|_| {});
    let dec =
        AudioDecoder::new(&AudioDecoderInit::new(error.as_ref().unchecked_ref(), output.as_ref().unchecked_ref()))?;
    dec.configure(&AudioDecoderConfig::new("opus", if by == COMPUTER { 2 } else { 1 }, RATE))?;
    Ok(Speaker { dec, _keep: (output, error) })
}

fn sound(a: &mut Audio, by: u32, d: &AudioData) -> Result<(), JsValue> {
    let ctx = context(a)?;
    let n = d.number_of_frames();
    let b = ctx.create_buffer(d.number_of_channels(), n, d.sample_rate())?;
    for c in 0..d.number_of_channels() {
        let o = AudioDataCopyToOptions::new(c);
        o.set_format(AudioSampleFormat::F32Planar);
        let raw = js_sys::Float32Array::new_with_length(n);
        d.copy_to_with_buffer_source(&raw, &o)?;
        b.copy_to_channel(&raw.to_vec(), c as i32)?;
    }
    let now = ctx.current_time();
    let next = a.next.entry(by).or_insert(0.0);
    if *next < now {
        *next = now + 0.04;
    } else if *next > now + MAX_LATE {
        return Ok(());
    }
    let s = ctx.create_buffer_source()?;
    s.set_buffer(Some(&b));
    s.connect_with_audio_node(&ctx.destination())?;
    if let Some(t) = &a.tape {
        s.connect_with_audio_node(t)?;
    }
    s.start_with_when(*next)?;
    *next += n as f64 / d.sample_rate() as f64;
    Ok(())
}

/// Non si sente più nessuno, ma il microfono resta com'è.
pub fn deaf() {
    AUDIO.with_borrow_mut(|a| {
        for (_, s) in a.speakers.drain() {
            let _ = s.dec.close();
        }
        a.next.clear();
    });
}

/// L'audio da registrare: quello che si sente, più il proprio microfono.
pub fn tape() -> Result<MediaStream, JsValue> {
    AUDIO.with_borrow_mut(|a| {
        let t = context(a)?.create_media_stream_destination()?;
        if let Some(m) = &a.mic {
            m.source.connect_with_audio_node(&t)?;
        }
        let stream = t.stream();
        a.tape = Some(t);
        Ok(stream)
    })
}

pub fn untape() {
    AUDIO.with_borrow_mut(|a| {
        if let (Some(t), Some(m)) = (a.tape.take(), &a.mic) {
            let _ = m.source.disconnect_with_audio_node(&t);
        }
    });
}

/// Chiude tutto: voci e microfono.
pub fn silence() {
    AUDIO.with_borrow_mut(|a| {
        for s in a.speakers.values() {
            let _ = s.dec.close();
        }
        let (memo, share, packets) = (a.memo.take(), a.share.take(), std::mem::take(&mut a.packets));
        // Un messaggio vocale a metà continua, e anche l'audio che si trasmette o si registra.
        let tape = a.tape.take();
        let busy = memo.is_some() || share.is_some() || tape.is_some();
        let ctx = a.ctx.take().filter(|c| busy || c.close().is_err());
        *a = Audio { turn: a.turn + 1, ctx, memo, share, tape, packets, ..Audio::default() };
    });
}

pub fn mute() {
    AUDIO.with_borrow_mut(|a| {
        a.mic = None;
        a.turn += 1;
    });
}

/// Apre il microfono. Va chiamata solo su un gesto della persona.
pub fn speak(send: impl Fn(Vec<u8>) + 'static, done: impl FnOnce(Result<(), String>) + 'static) {
    let turn = AUDIO.with_borrow_mut(|a| {
        a.turn += 1;
        a.turn
    });
    spawn_local(async move {
        let r = open(send, true).await;
        let kept = AUDIO.with_borrow_mut(|a| match r {
            Ok(m) if a.turn == turn => {
                if let Some(t) = &a.tape {
                    let _ = m.source.connect_with_audio_node(t);
                }
                a.mic = Some(m);
                Some(Ok(()))
            }
            Ok(_) => None,
            Err(e) => Some(Err(explain(&e))),
        });
        if let Some(r) = kept {
            done(r);
        }
    });
}

/// Trasmette l'audio del computer, stereo.
pub fn share(stream: MediaStream, send: impl Fn(Vec<u8>) + 'static) {
    spawn_local(async move {
        let live = stream.clone();
        if let Ok(m) = tap(stream, 2, 96_000, false, send).await {
            // Se intanto si è smesso di trasmettere, si chiude da solo.
            if live.active() {
                AUDIO.with_borrow_mut(|a| a.share = Some(m));
            }
        }
    });
}

pub fn unshare() {
    drop(AUDIO.with_borrow_mut(|a| a.share.take()));
}

/// Con `gate` nelle pause non parte nulla.
async fn open(send: impl Fn(Vec<u8>) + 'static, gate: bool) -> Result<Mic, JsValue> {
    let ask = MediaStreamConstraints::new();
    let audio = js_sys::Object::new();
    let s = crate::setup::sound();
    for (k, on) in [("echoCancellation", s.echo), ("noiseSuppression", s.noise), ("autoGainControl", s.gain)] {
        js_sys::Reflect::set(&audio, &k.into(), &on.into())?;
    }
    crate::setup::choose(&audio, &crate::setup::gear().mic);
    ask.set_audio(&audio);
    let media = window().navigator().media_devices()?;
    let stream: MediaStream = JsFuture::from(media.get_user_media_with_constraints(&ask)?).await?.unchecked_into();
    tap(stream, 1, 24_000, gate, send).await
}

async fn tap(
    stream: MediaStream,
    channels: u32,
    bitrate: u32,
    gate: bool,
    send: impl Fn(Vec<u8>) + 'static,
) -> Result<Mic, JsValue> {
    let ctx = AUDIO.with_borrow_mut(context)?;
    let block = SAMPLES * channels as usize;
    // I campioni escono dal thread audio a blocchi di 20 ms.
    let code = format!(
        "registerProcessor('mic',class extends AudioWorkletProcessor{{constructor(){{super();this.b=new Float32Array({block});this.n=0;this.port.onmessage=()=>this.end=1}}process(i){{const c=i[0];if(c[0])for(let s=0;s<c[0].length;s++){{for(let k=0;k<{channels};k++)this.b[this.n++]=c[Math.min(k,c.length-1)][s];if(this.n=={block}){{this.port.postMessage(this.b);this.b=new Float32Array({block});this.n=0}}}}return !this.end}}}})"
    );
    let bag = BlobPropertyBag::new();
    bag.set_type("text/javascript");
    let blob = Blob::new_with_str_sequence_and_options(&js_sys::Array::of1(&code.into()), &bag)?;
    let url = Url::create_object_url_with_blob(&blob)?;
    JsFuture::from(ctx.audio_worklet()?.add_module(&url)?).await?;
    let _ = Url::revoke_object_url(&url);

    let output = Closure::<dyn FnMut(EncodedAudioChunk)>::new(move |c: EncodedAudioChunk| {
        let mut b = vec![0; c.byte_length() as usize];
        if c.copy_to_with_u8_slice(&mut b).is_ok() {
            send(b);
        }
    });
    let error = Closure::<dyn FnMut(JsValue)>::new(|_| {});
    let enc =
        AudioEncoder::new(&AudioEncoderInit::new(error.as_ref().unchecked_ref(), output.as_ref().unchecked_ref()))?;
    let cfg = AudioEncoderConfig::new("opus", channels, RATE);
    cfg.set_bitrate(bitrate);
    enc.configure(&cfg)?;

    let e = enc.clone();
    let (mut at, mut hang, mut floor) = (0i32, 0u32, 0.001f32);
    let take = Closure::<dyn FnMut(MessageEvent)>::new(move |m: MessageEvent| {
        let mut f = js_sys::Float32Array::new(&m.data()).to_vec();
        at = at.wrapping_add(20_000);
        // Come nell'app: se si tace non parte nulla.
        let level = (f.iter().map(|v| v * v).sum::<f32>() / f.len().max(1) as f32).sqrt();
        floor = if level < floor { level } else { floor * 1.005 + 1e-7 }.clamp(1e-5, 0.02);
        hang = if level > (floor * 3.0).max(0.003) { 15 } else { hang.saturating_sub(1) };
        // L'audio del computer si ferma solo col silenzio vero: una nota lunga non è rumore.
        if gate && hang == 0 || channels == 2 && level == 0.0 {
            return;
        }
        let bytes: Vec<u8> = f.drain(..).flat_map(f32::to_le_bytes).collect();
        let data = js_sys::Uint8Array::from(&bytes[..]);
        let init =
            AudioDataInit::new_with_u8_array(&data, AudioSampleFormat::F32, channels, SAMPLES as u32, RATE as f32, at);
        if let Ok(d) = AudioData::new(&init) {
            let _ = e.encode(&d);
            d.close();
        }
    });
    let node = AudioWorkletNode::new(&ctx, "mic")?;
    node.port()?.set_onmessage(Some(take.as_ref().unchecked_ref()));
    let source = ctx.create_media_stream_source(&stream)?;
    source.connect_with_audio_node(&node)?;
    // Il nodo non emette suono, ma senza uscita alcuni browser non lo fanno girare.
    node.connect_with_audio_node(&ctx.destination())?;
    Ok(Mic { stream, source, node, enc, _keep: (output, error, take) })
}
