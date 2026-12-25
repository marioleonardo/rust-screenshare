#![cfg(target_arch = "wasm32")]
//! Versione web: guarda e trasmette dal browser, con gli stessi moduli dell'app desktop.

mod caster;
mod chat;
mod dom;
mod home;
mod team;
mod viewer;
mod voice;

use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
pub fn start() {
    home::setup();
    team::setup();
}
