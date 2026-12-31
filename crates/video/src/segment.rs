//! Trova la persona nell'immagine della webcam, per sfocare il resto.
//!
//! È MediaPipe Selfie Segmentation (Google, licenza Apache 2.0), con i calcoli scritti qui:
//! una libreria generica peserebbe 18 MB nella pagina.

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 144;

/// Quanti numeri ci sono nel file dei pesi.
const WEIGHTS: usize = 106_401;

/// Righe, colonne e canali, con i canali vicini.
struct Map {
    h: usize,
    w: usize,
    c: usize,
    d: Vec<f32>,
}

impl Map {
    fn new(h: usize, w: usize, c: usize) -> Map {
        Map { h, w, c, d: vec![0.0; h * w * c] }
    }

    fn each(mut self, f: impl Fn(f32) -> f32) -> Map {
        self.d.iter_mut().for_each(|v| *v = f(*v));
        self
    }

    fn relu(self) -> Map {
        self.each(|v| v.max(0.0))
    }

    fn swish(self) -> Map {
        self.each(|v| v * (v / 6.0 + 0.5).clamp(0.0, 1.0))
    }

    fn sigmoid(self) -> Map {
        self.each(|v| 1.0 / (1.0 + (-v).exp()))
    }

    fn plus(mut self, o: &Map) -> Map {
        self.d.iter_mut().zip(&o.d).for_each(|(a, b)| *a += b);
        self
    }

    /// Ogni canale per il suo peso.
    fn scaled(&self, by: &Map) -> Map {
        let mut o = Map { d: self.d.clone(), ..*self };
        o.d.chunks_exact_mut(self.c).for_each(|p| p.iter_mut().zip(&by.d).for_each(|(a, b)| *a *= b));
        o
    }

    fn mean(&self) -> Map {
        let mut o = Map::new(1, 1, self.c);
        self.d.chunks_exact(self.c).for_each(|p| add(&mut o.d, p, 1.0));
        let n = (self.h * self.w) as f32;
        o.each(|v| v / n)
    }

    /// Il doppio, sfumando.
    fn double(&self) -> Map {
        let mut o = Map::new(self.h * 2, self.w * 2, self.c);
        let near = |i: usize, n: usize| {
            let at = (i as f32 / 2.0 - 0.25).max(0.0);
            let a = at as usize;
            (a, (a + 1).min(n - 1), at - a as f32)
        };
        let across: Vec<_> = (0..o.w).map(|x| near(x, self.w)).collect();
        for (y, line) in o.d.chunks_exact_mut(self.w * 2 * self.c).enumerate() {
            let (y0, y1, dy) = near(y, self.h);
            for (p, &(x0, x1, dx)) in line.chunks_exact_mut(self.c).zip(&across) {
                for (y, ky) in [(y0, 1.0 - dy), (y1, dy)] {
                    for (x, kx) in [(x0, 1.0 - dx), (x1, dx)] {
                        add(p, &self.d[(y * self.w + x) * self.c..][..self.c], ky * kx);
                    }
                }
            }
        }
        o
    }
}

#[inline(always)]
fn add(to: &mut [f32], from: &[f32], k: f32) {
    to.iter_mut().zip(from).for_each(|(a, b)| *a += b * k);
}

/// I pesi, letti nell'ordine in cui servono.
struct Reader<'a>(&'a [f32]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [f32] {
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }

    /// Mescola i canali di ogni punto.
    fn mix(&mut self, x: &Map, c: usize) -> Map {
        let (w, bias) = (self.take(x.c * c), self.take(c));
        let mut o = Map::new(x.h, x.w, c);
        for (out, p) in o.d.chunks_exact_mut(c).zip(x.d.chunks_exact(x.c)) {
            out.copy_from_slice(bias);
            // A quattro per volta: scrivere il risultato meno spesso vale il doppio della velocità.
            let mut rows = w.chunks_exact(c * 4);
            for (w, v) in rows.by_ref().zip(p.as_chunks::<4>().0) {
                let (a, rest) = w.split_at(c);
                let (b, rest) = rest.split_at(c);
                let (d, e) = rest.split_at(c);
                for (i, o) in out.iter_mut().enumerate() {
                    *o += a[i] * v[0] + b[i] * v[1] + d[i] * v[2] + e[i] * v[3];
                }
            }
        }
        o
    }

    /// Guarda i punti vicini. Con `each` ogni canale per conto suo.
    fn look(&mut self, x: &Map, c: usize, side: usize, step: usize, each: bool) -> Map {
        let size = if each { c } else { x.c * c };
        let (w, bias) = (self.take(side * side * size), self.take(c));
        // Dimezzando, il margine sta quasi tutto dopo.
        let before = (side - step) / 2;
        let mut o = Map::new(x.h / step, x.w / step, c);
        for (n, out) in o.d.chunks_exact_mut(c).enumerate() {
            out.copy_from_slice(bias);
            let (top, left) = (n / (x.w / step) * step, n % (x.w / step) * step);
            for (k, w) in w.chunks_exact(size).enumerate() {
                let (y, x0) = ((top + k / side).wrapping_sub(before), (left + k % side).wrapping_sub(before));
                if y >= x.h || x0 >= x.w {
                    continue;
                }
                let p = &x.d[(y * x.w + x0) * x.c..][..x.c];
                if each {
                    out.iter_mut().zip(p).zip(w).for_each(|((o, p), w)| *o += p * w);
                } else {
                    w.chunks_exact(c).zip(p).for_each(|(w, p)| add(out, w, *p));
                }
            }
        }
        o
    }

    /// Dà più peso ai canali che contano per tutta l'immagine.
    fn attention(&mut self, of: &Map, c: usize) -> Map {
        let m = self.mix(&of.mean(), c).relu();
        self.mix(&m, of.c).sigmoid()
    }

    fn block(&mut self, x: Map, wide: usize, few: usize, step: usize) -> Map {
        let a = self.mix(&x, wide).swish();
        let a = self.look(&a, wide, 5, step, true).swish();
        let a = a.scaled(&self.attention(&a, few));
        let a = self.mix(&a, 32);
        if step == 1 {
            a.plus(&x)
        } else {
            a
        }
    }

    /// Torna più grande, riprendendo i dettagli di prima.
    fn rise(&mut self, x: &Map, old: &Map) -> Map {
        let c = old.c;
        let a = self.mix(&x.double(), c);
        let sum = Map { d: a.d.clone(), ..a }.plus(old);
        let a = a.plus(&old.scaled(&self.attention(&sum, c)));
        let a = self.mix(&a, c).relu();
        self.look(&a, c, 3, 1, true).relu().plus(&a)
    }
}

pub struct Segmenter(Vec<f32>);

impl Segmenter {
    /// `file`: i pesi, a mezza precisione.
    pub fn new(file: &[u8]) -> Option<Segmenter> {
        let half = |b: &[u8; 2]| {
            let h = u16::from_le_bytes(*b) as u32;
            let sign = if h >> 15 == 1 { -1.0 } else { 1.0 };
            let (e, m) = (h >> 10 & 31, (h & 1023) as f32);
            sign * if e == 0 { m / 16_777_216.0 } else { (1.0 + m / 1024.0) * 2f32.powi(e as i32 - 15) }
        };
        (file.len() == WEIGHTS * 2).then(|| Segmenter(file.as_chunks::<2>().0.iter().map(half).collect()))
    }

    /// Da un'immagine RGBA di `WIDTH`×`HEIGHT` a quanto ogni punto è persona, da 0 a 1.
    pub fn run(&self, rgba: &[u8]) -> Vec<f32> {
        let mut r = Reader(&self.0);
        let mut x = Map::new(HEIGHT, WIDTH, 3);
        for (o, p) in x.d.as_chunks_mut::<3>().0.iter_mut().zip(rgba.as_chunks::<4>().0) {
            (0..3).for_each(|i| o[i] = p[i] as f32 / 255.0);
        }
        let first = r.look(&x, 16, 3, 2, false).swish();
        let a = r.mix(&first, 16).relu();
        let a = r.look(&a, 16, 3, 2, true).relu();
        let a = a.scaled(&r.attention(&a, 8));
        let second = r.mix(&a, 16);
        let a = r.mix(&second, 72).relu();
        let a = r.look(&a, 72, 3, 2, true).relu();
        let b = r.mix(&a, 24);
        let a = r.mix(&b, 88).relu();
        let a = r.look(&a, 88, 3, 1, true).relu();
        let third = r.mix(&a, 24).plus(&b);
        let mut a = Map { d: third.d.clone(), ..third };
        for (wide, few, step) in [(96, 24, 2), (128, 32, 1), (128, 32, 1), (96, 24, 1), (96, 24, 1)] {
            a = r.block(a, wide, few, step);
        }
        let b = r.mix(&a, 128).relu();
        let a = b.scaled(&r.mix(&a.mean(), 128).sigmoid());
        let a = r.rise(&a, &third);
        let a = r.rise(&a, &second);
        let a = r.rise(&a, &first);
        let (w, bias) = (r.take(4 * 16), r.take(1)[0]);
        let mut out = vec![0.0; WIDTH * HEIGHT];
        for (n, p) in a.d.as_chunks::<16>().0.iter().enumerate() {
            for (k, w) in w.as_chunks::<16>().0.iter().enumerate() {
                let v = p.iter().zip(w).map(|(a, b)| a * b).sum::<f32>() + bias;
                out[(n / a.w * 2 + k / 2) * WIDTH + n % a.w * 2 + k % 2] = 1.0 / (1.0 + (-v).exp());
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trova_la_persona() {
        let file = include_bytes!("../../web/static/persona.bin");
        assert!(Segmenter::new(&file[1..]).is_none());
        // Una figura disegnata: testa, capelli, collo e spalle davanti a un muro chiaro.
        let round =
            |x: f32, y: f32, cx: f32, cy: f32, a: f32, b: f32| ((x - cx) / a).powi(2) + ((y - cy) / b).powi(2) < 1.0;
        let mut rgba = Vec::new();
        for i in 0..WIDTH * HEIGHT {
            let (x, y) = ((i % WIDTH) as f32, (i / WIDTH) as f32);
            let shade = 1.0 - (x - 128.0).abs() / 300.0;
            let [r, g, b] = if round(x, y, 128.0, 60.0, 21.0, 28.0) && y > 45.0 {
                [225.0, 172.0, 145.0]
            } else if round(x, y, 128.0, 54.0, 25.0, 30.0) {
                [60.0, 40.0, 30.0]
            } else if (118.0..138.0).contains(&x) && (80.0..100.0).contains(&y) {
                [205.0, 150.0, 125.0]
            } else if round(x, y, 128.0, 150.0, 66.0, 55.0) {
                [40.0, 60.0, 110.0]
            } else {
                [205.0, 208.0, 210.0]
            };
            rgba.extend([r * shade, g * shade, b * shade, 255.0].map(|v| v as u8));
        }
        let got = Segmenter::new(file).unwrap().run(&rgba);
        // Gli stessi valori che dà ONNX Runtime col modello originale.
        for (x, y, want) in [(128, 65, 1.0), (20, 20, 0.0), (110, 33, 0.4333), (147, 72, 0.6324), (175, 111, 0.4733)] {
            let v = got[y * WIDTH + x];
            assert!((v - want).abs() < 0.002, "{x},{y}: {v} invece di {want}");
        }
        assert_eq!(got.iter().filter(|v| **v > 0.5).count(), 7506);
    }
}
