//! Schermate finte e ripetibili, per test, benchmark e prove senza schermo.

use crate::Frame;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scene {
    /// Qualcuno che scrive codice: cambia pochissimo.
    Typing,
    /// Pagina di testo che scorre.
    Scroll,
    /// Un filmato in un riquadro, il resto fermo.
    Video,
}

impl Scene {
    pub const ALL: [Scene; 3] = [Scene::Typing, Scene::Scroll, Scene::Video];
}

fn mix(mut n: u32) -> u32 {
    n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
    n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
    n ^ (n >> 15)
}

fn fill(f: &mut Frame, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
    for j in y..(y + h).min(f.height) {
        for i in x..(x + w).min(f.width) {
            let at = (j as usize * f.width as usize + i as usize) * 4;
            f.rgba[at..at + 3].copy_from_slice(&c);
        }
    }
}

const INK: [[u8; 3]; 4] = [[212, 212, 212], [86, 156, 214], [206, 145, 120], [106, 153, 85]];

/// Un "carattere" 7x12 con bordi sfumati, diverso per ogni seme.
fn glyph(f: &mut Frame, x: u32, y: u32, seed: u32, ink: [u8; 3], bg: [u8; 3]) {
    for j in 0..12 {
        for i in 0..7 {
            let level = [0u32, 0, 0, 90, 170, 255][(mix(seed.wrapping_mul(97) + j * 7 + i) % 6) as usize];
            if level > 0 && x + i < f.width && y + j < f.height {
                let c = std::array::from_fn(|k| ((ink[k] as u32 * level + bg[k] as u32 * (255 - level)) / 255) as u8);
                fill(f, x + i, y + j, 1, 1, c);
            }
        }
    }
}

fn text_line(f: &mut Frame, x: u32, y: u32, line: u32, chars: u32) {
    let indent = mix(line) % 6 * 2;
    for c in indent..chars {
        let s = mix(line * 131 + c);
        if !s.is_multiple_of(6) {
            glyph(f, x + c * 8, y, s % 60, INK[(mix(line * 7 + c / 6) % 4) as usize], [30, 30, 30]);
        }
    }
}

pub fn frame(scene: Scene, w: u32, h: u32, n: u32) -> Frame {
    let mut f = Frame::new(w, h);
    fill(&mut f, 0, 0, w, h, [30, 30, 30]);
    fill(&mut f, 0, 0, w, 32, [60, 60, 60]);
    fill(&mut f, 0, 32, w / 6, h, [37, 37, 38]);
    let left = w / 6 + 16;
    let shift = if scene == Scene::Scroll { n * 6 } else { 0 };
    let chars = |line: u32| 10 + mix(line + 5) % ((w - left) / 8).saturating_sub(14).max(1);
    let mut y = 40 - (shift % 18) as i64;
    let mut line = shift / 18;
    while y < h as i64 {
        if y >= 32 {
            text_line(&mut f, left, y as u32, line, chars(line));
        }
        y += 18;
        line += 1;
    }
    fill(&mut f, 0, 0, w, 32, [60, 60, 60]);
    match scene {
        Scene::Scroll => {}
        Scene::Typing => {
            let y = h / 2;
            fill(&mut f, left, y, w - left, 18, [30, 30, 30]);
            for c in 0..(n / 3) % 80 {
                glyph(&mut f, left + c * 8, y, mix(c) % 60, INK[0], [30, 30, 30]);
            }
            if (n / 15).is_multiple_of(2) {
                fill(&mut f, left + (n / 3) % 80 * 8, y, 2, 14, [255, 255, 255]);
            }
        }
        Scene::Video => {
            let (vw, vh) = (w / 2, h / 2);
            for j in 0..vh {
                for i in 0..vw {
                    let (a, b, t) = (i as f32 / 60.0, j as f32 / 45.0, n as f32 / 12.0);
                    let v = (a + t).sin() + (b - t * 0.7).cos() + ((a + b) * 0.7 + t).sin();
                    let grain = (mix(j * vw + i + n * 7919) % 9) as f32;
                    let c = |p: f32| (128.0 + 38.0 * (v + p).sin() * 2.0 + grain) as u8;
                    let at = ((j + h / 4) as usize * w as usize + (i + w / 3) as usize) * 4;
                    f.rgba[at..at + 3].copy_from_slice(&[c(0.0), c(1.3), c(2.6)]);
                }
            }
        }
    }
    f
}
