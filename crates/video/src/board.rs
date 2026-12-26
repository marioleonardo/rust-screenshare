//! La lavagna di una chiamata: tratti e scritte, uguali per tutti.

use serde::{Deserialize, Serialize};
use std::fmt::Write;

/// Le posizioni vanno da 0 a `WIDE` in orizzontale e a `TALL` in verticale.
pub const WIDE: u16 = 16000;
pub const TALL: u16 = 9000;
/// Oltre questi punti la lavagna è piena.
pub const MAX_POINTS: usize = 40_000;
pub const MAX_STROKE: usize = 2000;
pub const COLORS: [(&str, [u8; 3]); 6] = [
    ("Nero", [0x20, 0x20, 0x28]),
    ("Rosso", [0xd1, 0x34, 0x38]),
    ("Blu", [0x1f, 0x5f, 0xd0]),
    ("Verde", [0x10, 0x7c, 0x41]),
    ("Arancione", [0xd8, 0x6a, 0x00]),
    ("Evidenziatore", [0xff, 0xe0, 0x4a]),
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    /// Lo mette il server, con chi l'ha fatto.
    #[serde(default)]
    pub n: u32,
    #[serde(default)]
    pub by: u32,
    pub color: u8,
    pub points: Vec<[u16; 2]>,
    /// Una scritta, che comincia nel primo punto.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

impl Stroke {
    pub fn valid(&self) -> bool {
        (1..=MAX_STROKE).contains(&self.points.len())
            && (self.color as usize) < COLORS.len()
            && self.points.iter().all(|p| p[0] <= WIDE && p[1] <= TALL)
            && self.text.chars().count() <= 200
            && !self.text.chars().any(char::is_control)
    }

    /// L'evidenziatore è largo e lascia vedere sotto.
    pub fn width(&self) -> u16 {
        if self.color == 5 {
            260
        } else {
            45
        }
    }

    /// Quanto copre, da 0 a 255.
    pub fn alpha(&self) -> u8 {
        if self.color == 5 {
            130
        } else {
            255
        }
    }

    /// Aggiunge un punto, se è abbastanza lontano dall'ultimo da servire a qualcosa.
    pub fn extend(&mut self, p: [u16; 2]) {
        let far = |q: &[u16; 2]| q[0].abs_diff(p[0]) as u32 + q[1].abs_diff(p[1]) as u32 > 25;
        if self.points.last().is_none_or(far) && self.points.len() < MAX_STROKE {
            self.points.push(p);
        }
    }
}

pub const LETTERS: u16 = 380;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Op {
    /// Tutta la lavagna, per chi arriva.
    All {
        strokes: Vec<Stroke>,
    },
    Add {
        stroke: Stroke,
    },
    /// Chi la chiede toglie il suo ultimo tratto; chi la riceve sa quale.
    Undo {
        #[serde(default)]
        n: u32,
    },
    Clear,
}

#[derive(Clone, Debug, Default)]
pub struct Board {
    pub strokes: Vec<Stroke>,
    next: u32,
}

impl Board {
    pub fn apply(&mut self, op: Op) {
        match op {
            Op::All { strokes } => self.strokes = strokes,
            Op::Add { stroke } => self.strokes.push(stroke),
            Op::Undo { n } => self.strokes.retain(|s| s.n != n),
            Op::Clear => self.strokes.clear(),
        }
    }

    /// Sul server: controlla, firma e applica. Restituisce quello che va detto a tutti.
    pub fn accept(&mut self, op: Op, by: u32) -> Result<Option<Op>, String> {
        let op = match op {
            Op::Add { mut stroke } => {
                if !stroke.valid() {
                    return Ok(None);
                }
                let used: usize = self.strokes.iter().map(|s| s.points.len() + 10).sum();
                if used + stroke.points.len() > MAX_POINTS {
                    return Err("la lavagna è piena: cancellala per continuare".into());
                }
                self.next += 1;
                (stroke.n, stroke.by) = (self.next, by);
                Op::Add { stroke }
            }
            Op::Undo { .. } => match self.strokes.iter().rfind(|s| s.by == by) {
                Some(s) => Op::Undo { n: s.n },
                None => return Ok(None),
            },
            Op::Clear => Op::Clear,
            Op::All { .. } => return Ok(None),
        };
        self.apply(op.clone());
        Ok(Some(op))
    }

    /// Da salvare, e aprire con qualsiasi browser.
    pub fn svg(&self) -> String {
        let mut s = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDE} {TALL}\"><rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>\n"
        );
        for k in &self.strokes {
            let [r, g, b] = COLORS[k.color as usize % COLORS.len()].1;
            let color = format!("#{r:02x}{g:02x}{b:02x}");
            if k.text.is_empty() {
                let mut points = String::new();
                k.points.iter().for_each(|p| _ = write!(points, "{},{} ", p[0], p[1]));
                // Un punto solo, senza lunghezza, non si vedrebbe.
                k.points
                    .iter()
                    .take((k.points.len() == 1) as usize)
                    .for_each(|p| _ = write!(points, "{},{}", p[0] + 1, p[1]));
                let _ = writeln!(
                    s,
                    "<polyline points=\"{points}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"{}\" stroke-opacity=\"{:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                    k.width(),
                    k.alpha() as f32 / 255.0
                );
            } else {
                let text = k.text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                let (x, y) = (k.points[0][0], k.points[0][1] as u32 + LETTERS as u32);
                let _ = writeln!(
                    s,
                    "<text x=\"{x}\" y=\"{y}\" font-family=\"sans-serif\" font-size=\"{LETTERS}\" fill=\"{color}\">{text}</text>"
                );
            }
        }
        s + "</svg>\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ognuno_toglie_solo_il_suo() {
        let mut b = Board::default();
        let s =
            |text: &str| Op::Add { stroke: Stroke { points: vec![[1, 2]], text: text.into(), ..Stroke::default() } };
        b.accept(s("uno"), 1).unwrap();
        b.accept(s("<due>"), 2).unwrap();
        assert_eq!(b.accept(Op::Undo { n: 2 }, 1).unwrap(), Some(Op::Undo { n: 1 }));
        assert!(b.accept(Op::Undo { n: 0 }, 1).unwrap().is_none());
        assert!(b.svg().contains("&lt;due&gt;") && !b.svg().contains("uno"));
        let long = Stroke { points: vec![[0, 0]; MAX_STROKE], ..Stroke::default() };
        let mut n = 0;
        while b.accept(Op::Add { stroke: long.clone() }, 1).is_ok() {
            n += 1;
        }
        // Chi arriva la riceve in un messaggio solo.
        assert!(n > 10 && crate::team::json(&Op::All { strokes: b.strokes }).len() < 1 << 20);
        let out = Stroke { points: vec![[WIDE + 1, 0]], ..Stroke::default() };
        assert!(Board::default().accept(Op::Add { stroke: out }, 1).unwrap().is_none());
    }
}
