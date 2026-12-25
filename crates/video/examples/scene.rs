//! Scrive i fotogrammi di una scena, RGBA uno dopo l'altro: `scene typing 1280 720 390`

use std::io::Write;
use video::synth::{frame, Scene};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let scene = match a[0].as_str() {
        "typing" => Scene::Typing,
        "scroll" => Scene::Scroll,
        _ => Scene::Video,
    };
    let n = |i: usize| a[i].parse::<u32>().unwrap();
    let mut out = std::io::stdout().lock();
    (0..n(3)).for_each(|i| out.write_all(&frame(scene, n(1), n(2), i).rgba).unwrap());
}
