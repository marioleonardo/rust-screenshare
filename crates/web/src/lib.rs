#![cfg(target_arch = "wasm32")]
//! Versione web: guarda e trasmette dal browser, con gli stessi moduli dell'app desktop.

mod abroad;
mod blur;
mod board;
mod camera;
mod caster;
mod chat;
mod dom;
mod draw;
mod home;
mod jump;
mod look;
mod near;
mod pair;
mod people;
mod plan;
mod push;
mod rooms;
mod setup;
mod tape;
mod team;
mod together;
mod viewer;
mod voice;

use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
pub fn start() {
    look::setup();
    jump::setup();
    home::setup();
    push::setup();
    draw::setup();
    tape::setup();
    team::setup();
}
