use crate::{caster, dom::*, viewer};
use video::proto::State;
use video::{Codec, Params, Preset};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::HtmlElement;

/// Moduli che il browser sa produrre.
pub const CODECS: [Codec; 3] = [Codec::Tiles, Codec::H264, Codec::Mjpeg];

fn random(n: u32) -> u32 {
    (js_sys::Math::random() * n as f64) as u32
}

pub fn setup() {
    options("preset", Preset::ALL.iter().map(|p| p.label()));
    options("codec", CODECS.iter().map(|c| c.label()));
    set_params(&Preset::Text.params());
    set_value("croom", &format!("stanza-{}", random(9000) + 1000));
    set_value("cpin", &format!("{:06}", random(1_000_000)));

    if let Some(why) = caster::blocked() {
        text("noshare", why);
        show("noshare", true);
        for id in ["start", "tshare"] {
            get::<HtmlElement>(id).set_attribute("disabled", "").ok();
        }
    }

    on("preset", "change", || set_params(&Preset::ALL[selected("preset")].params()));
    on("codec", "change", fields);
    on("join", "submit", || viewer::start(&value("room"), &value("pin"), true));
    on("share", "submit", || {
        let p = read();
        caster::start(value("croom"), value("cpin"), value("key"), p, true);
    });
    on("leave", "click", || {
        viewer::stop();
        caster::stop();
        let _ = window().location().set_hash("");
        home("");
    });
    on("full", "click", || {
        let d = document();
        if d.fullscreen_element().is_some() {
            d.exit_fullscreen();
        } else {
            let _ = get::<HtmlElement>("stage").request_fullscreen();
        }
    });
    on("zoom", "click", || {
        let on = get::<HtmlElement>("stage").class_list().toggle("real").unwrap_or(false);
        pressed("zoom", on);
    });
    on("copy", "click", copy_link);
    on("sound", "click", || if caster::on() { caster::toggle_sound() } else { viewer::toggle_sound() });
    on("face", "click", caster::toggle_face);
    on("pause", "click", || caster::toggle(State::Paused));
    on("blank", "click", || caster::toggle(State::Blank));

    // Link condiviso: #stanza=…&pin=… (il # non arriva al server né ai suoi log).
    let hash = window().location().hash().unwrap_or_default();
    let q = |k: &str| {
        hash.trim_start_matches('#').split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=').map(String::from))
    };
    crate::look::go(video::look::Tab::Watch);
    if let Some(room) = q("stanza") {
        let pin = q("pin").and_then(|p| js_sys::decode_uri_component(&p).ok()?.as_string()).unwrap_or_default();
        set_value("room", &room);
        set_value("pin", &pin);
        viewer::start(&room, &pin, true);
    }
}

pub fn set_link(room: &str, pin: &str) {
    let pin = String::from(js_sys::encode_uri_component(pin));
    let _ = window().location().set_hash(&format!("stanza={room}&pin={pin}"));
}

fn copy_link() {
    let Ok(url) = window().location().href() else { return };
    // Negli indirizzi senza HTTPS gli appunti non ci sono.
    if !window().is_secure_context() {
        let _ = window().prompt_with_message_and_default("Copia il link:", &url);
        return;
    }
    spawn_local(async move {
        let ok = JsFuture::from(window().navigator().clipboard().write_text(&url)).await.is_ok();
        text("copy", if ok { "Copiato" } else { "Non riuscito" });
        later(1500, || text("copy", "Copia link"));
    });
}

fn set_params(p: &Params) {
    select("codec", CODECS.iter().position(|c| *c == p.codec).unwrap_or(0));
    set_value("fps", &p.fps.to_string());
    set_value("bitrate", &p.bitrate_kbps.to_string());
    set_value("quality", &p.quality.to_string());
    set_value("height", &p.max_height.to_string());
    fields();
}

fn fields() {
    let c = CODECS[selected("codec")];
    text("hint", c.hint());
    show("lbitrate", c.uses_bitrate());
    show("lquality", c.uses_quality());
}

pub fn read() -> Params {
    let base = Preset::ALL[selected("preset")].params();
    let num = |id: &str, d: u32| value(id).parse().unwrap_or(d);
    Params {
        codec: CODECS[selected("codec")],
        fps: num("fps", base.fps),
        bitrate_kbps: num("bitrate", base.bitrate_kbps),
        quality: num("quality", base.quality as u32).min(100) as u8,
        max_height: num("height", base.max_height),
        ..base
    }
    .sane()
}
