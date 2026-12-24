//! Codec "Riquadri", pensato per lo schermo di un computer.
//!
//! L'immagine è divisa in quadrati 64x64 e viaggiano solo quelli cambiati. Lo scorrimento diventa
//! una copia. Testo e grafica sono senza perdita; le foto passano in JPEG e, appena stanno ferme,
//! vengono rimandate senza perdita poche alla volta.

use crate::mjpeg::{compress, decompress};
use crate::{check_size, Decoder, Encoded, Encoder, Frame, Params, Result};
use jpeg_encoder::ColorType;
use std::collections::HashMap;

const T: usize = 64;
const ATLAS_COLS: usize = 8;
const REFINE_PER_FRAME: usize = 2;

const KEY: u8 = 1;
const DEFLATE: u8 = 2;

const SOLID: u8 = 0;
const PALETTE: u8 = 1;
const RAW: u8 = 2;
const PHOTO: u8 = 3;

#[derive(Clone, Copy)]
struct Grid {
    w: usize,
    h: usize,
}

impl Grid {
    fn cols(self) -> usize {
        self.w.div_ceil(T)
    }
    fn count(self) -> usize {
        self.cols() * self.h.div_ceil(T)
    }
    /// x, y, larghezza e altezza del riquadro, più corto ai bordi.
    fn rect(self, i: usize) -> (usize, usize, usize, usize) {
        let (x, y) = (i % self.cols() * T, i / self.cols() * T);
        (x, y, T.min(self.w - x), T.min(self.h - y))
    }
}

fn row(buf: &[u8], stride: usize, x: usize, y: usize, w: usize) -> &[u8] {
    &buf[(y * stride + x) * 4..][..w * 4]
}

#[derive(Debug, PartialEq, Clone, Copy)]
struct Scroll {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    dy: isize,
}

fn hash_row(r: &[u8]) -> u64 {
    r.as_chunks::<4>().0.iter().fold(0xcbf2_9ce4_8422_2325, |h, p| {
        (h ^ u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(23)
    })
}

/// Cerca uno spostamento verticale nella zona cambiata.
fn find_scroll(old: &[u8], new: &[u8], g: Grid) -> Option<Scroll> {
    let changed = |y: &usize| row(old, g.w, 0, *y, g.w) != row(new, g.w, 0, *y, g.w);
    let y0 = (0..g.h).find(changed)?;
    let y1 = (y0..g.h).rev().find(changed)? + 1;
    if y1 - y0 < T {
        return None;
    }
    let (mut x0, mut x1) = (g.w, 0);
    for y in y0..y1 {
        let (a, b) = (row(old, g.w, 0, y, g.w), row(new, g.w, 0, y, g.w));
        let differs = |x: &usize| a[x * 4..x * 4 + 4] != b[x * 4..x * 4 + 4];
        x0 = (0..x0).find(differs).unwrap_or(x0);
        x1 = (x1..g.w).rev().find(differs).map_or(x1, |x| x + 1);
    }
    if x1 < x0 + T {
        return None;
    }
    let hashes = |buf: &[u8]| -> Vec<u64> { (y0..y1).map(|y| hash_row(row(buf, g.w, x0, y, x1 - x0))).collect() };
    let (ho, hn) = (hashes(old), hashes(new));
    // Solo le righe uniche: quelle vuote si somigliano tutte e ingannerebbero la ricerca.
    let mut seen: HashMap<u64, Option<usize>> = HashMap::new();
    for (i, h) in ho.iter().enumerate() {
        seen.entry(*h).and_modify(|v| *v = None).or_insert(Some(i));
    }
    let mut votes: HashMap<isize, usize> = HashMap::new();
    for (i, h) in hn.iter().enumerate() {
        if let Some(Some(j)) = seen.get(h) {
            *votes.entry(*j as isize - i as isize).or_default() += 1;
        }
    }
    votes.remove(&0);
    let (dy, n) = votes.into_iter().max_by_key(|&(dy, n)| (n, -dy.abs()))?;
    if n < 16 {
        return None;
    }
    let (mut best, mut start) = ((0, 0), None);
    for i in 0..=hn.len() {
        let j = i as isize + dy;
        let same = i < hn.len() && j >= 0 && (j as usize) < ho.len() && hn[i] == ho[j as usize];
        match (same, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                if i - s > best.1 - best.0 {
                    best = (s, i);
                }
                start = None;
            }
            _ => {}
        }
    }
    let h = best.1 - best.0;
    (h >= 32).then_some(Scroll { x: x0, y: y0 + best.0, w: x1 - x0, h, dy })
}

fn apply_scroll(buf: &mut [u8], stride: usize, s: Scroll) {
    let mut one = |y: usize| {
        let from = (((y as isize + s.dy) as usize) * stride + s.x) * 4;
        buf.copy_within(from..from + s.w * 4, (y * stride + s.x) * 4);
    };
    // Ordine scelto per non sovrascrivere righe ancora da leggere.
    if s.dy > 0 {
        (s.y..s.y + s.h).for_each(&mut one);
    } else {
        (s.y..s.y + s.h).rev().for_each(&mut one);
    }
}

pub struct TilesEncoder {
    params: Params,
    seen: Frame,
    /// Per riquadro: 0 = perfetto, altrimenti frame trascorsi (+1) da quando è andato in JPEG.
    lossy: Vec<u32>,
}

impl TilesEncoder {
    pub fn new(params: Params) -> Self {
        Self { params, seen: Frame::default(), lossy: vec![] }
    }
}

fn bits_for(colors: usize) -> usize {
    match colors {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    }
}

/// Scrive il riquadro in `out` e ne restituisce il tipo; con troppi colori non scrive nulla (PHOTO).
fn write_tile(f: &[u8], stride: usize, r: (usize, usize, usize, usize), out: &mut Vec<u8>) -> u8 {
    let (x, y, w, h) = r;
    let mut table = [u32::MAX; 1024];
    let mut slots = [0u8; 1024];
    let mut colors: Vec<u32> = Vec::with_capacity(256);
    let mut index = [0u8; T * T];
    let mut last = (u32::MAX, 0u8);
    for j in 0..h {
        for (i, p) in row(f, stride, x, y + j, w).as_chunks::<4>().0.iter().enumerate() {
            let c = u32::from_le_bytes([p[0], p[1], p[2], 0]);
            if c != last.0 {
                let mut k = (c.wrapping_mul(0x9E37_79B1) >> 22) as usize;
                while table[k] != c {
                    if table[k] == u32::MAX {
                        if colors.len() == 256 {
                            return PHOTO;
                        }
                        table[k] = c;
                        slots[k] = colors.len() as u8;
                        colors.push(c);
                        break;
                    }
                    k = (k + 1) % 1024;
                }
                last = (c, slots[k]);
            }
            index[j * w + i] = last.1;
        }
    }
    if colors.len() == 1 {
        out.extend_from_slice(&colors[0].to_le_bytes()[..3]);
        return SOLID;
    }
    out.push((colors.len() - 1) as u8);
    for c in &colors {
        out.extend_from_slice(&c.to_le_bytes()[..3]);
    }
    let bits = bits_for(colors.len());
    for line in index[..w * h].chunks_exact(w) {
        for group in line.chunks(8 / bits) {
            out.push(group.iter().enumerate().fold(0, |b, (i, v)| b | v << (i * bits)));
        }
    }
    PALETTE
}

fn write_raw(f: &[u8], stride: usize, (x, y, w, h): (usize, usize, usize, usize), out: &mut Vec<u8>) {
    for c in 0..3 {
        for j in 0..h {
            let mut left = 0u8;
            for p in row(f, stride, x, y + j, w).as_chunks::<4>().0 {
                out.push(p[c].wrapping_sub(left));
                left = p[c];
            }
        }
    }
}

impl Encoder for TilesEncoder {
    fn encode(&mut self, f: &Frame, force_key: bool) -> Result<Vec<Encoded>> {
        f.check()?;
        let g = Grid { w: f.width as usize, h: f.height as usize };
        // Niente immagini complete periodiche: riporterebbero le foto in JPEG. Le chiede chi entra.
        let key = force_key || (self.seen.width, self.seen.height) != (f.width, f.height);
        let mut body = Vec::new();
        let scroll = if key { None } else { find_scroll(&self.seen.rgba, &f.rgba, g) };
        if key {
            self.lossy = vec![0; g.count()];
        }
        match scroll {
            Some(s) => {
                apply_scroll(&mut self.seen.rgba, g.w, s);
                body.push(1);
                for v in [s.x, s.y, s.w, s.h] {
                    body.extend_from_slice(&(v as u16).to_le_bytes());
                }
                body.extend_from_slice(&(s.dy as i16).to_le_bytes());
                // La copia può aver spostato pezzi in JPEG: li ricontrolla tutti.
                if self.lossy.iter().any(|&l| l > 0) {
                    for (i, l) in self.lossy.iter_mut().enumerate() {
                        let (x, y, w, h) = g.rect(i);
                        if x < s.x + s.w && x + w > s.x && y < s.y + s.h && y + h > s.y {
                            *l = 1;
                        }
                    }
                }
            }
            None => body.push(0),
        }

        let mut tiles: Vec<(usize, u8)> = Vec::new();
        let mut pixels = Vec::new();
        let mut photos = Vec::new();
        let mut refined = 0;
        let settle = (self.params.fps / 2).max(1);
        for i in 0..g.count() {
            let r = g.rect(i);
            let (x, y, w, h) = r;
            let same = !key && (y..y + h).all(|j| row(&self.seen.rgba, g.w, x, j, w) == row(&f.rgba, g.w, x, j, w));
            if same {
                if self.lossy[i] == 0 {
                    continue;
                }
                self.lossy[i] = self.lossy[i].saturating_add(1);
                if self.lossy[i] <= settle || refined == REFINE_PER_FRAME {
                    continue;
                }
                refined += 1;
            }
            let mut kind = write_tile(&f.rgba, g.w, r, &mut pixels);
            self.lossy[i] = 0;
            if kind == PHOTO {
                if same || self.params.quality == 100 {
                    kind = RAW;
                    write_raw(&f.rgba, g.w, r, &mut pixels);
                } else {
                    photos.push(i);
                    self.lossy[i] = 1;
                }
            }
            tiles.push((i, kind));
        }
        if tiles.is_empty() && scroll.is_none() {
            return Ok(vec![]);
        }
        self.seen.clone_from(f);

        body.extend_from_slice(&(tiles.len() as u16).to_le_bytes());
        for (i, kind) in tiles {
            body.extend_from_slice(&(i as u16).to_le_bytes());
            body.push(kind);
        }
        body.append(&mut pixels);
        let packed = if self.params.compact {
            miniz_oxide::deflate::compress_to_vec(&body, 1)
        } else {
            lz4_flex::block::compress(&body)
        };
        let flags = if key { KEY } else { 0 } | if self.params.compact { DEFLATE } else { 0 };
        let mut data = Vec::with_capacity(packed.len() + 9);
        data.push(flags);
        data.extend_from_slice(&(body.len() as u32).to_le_bytes());
        data.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        data.extend_from_slice(&packed);
        if !photos.is_empty() {
            data.append(&mut self.atlas(f, g, &photos)?);
        }
        Ok(vec![Encoded { key, width: f.width, height: f.height, data }])
    }

    fn can_skip_identical(&self) -> bool {
        self.lossy.iter().all(|&l| l == 0)
    }

    fn describe(&self) -> String {
        format!(
            "Riquadri, qualità foto {}, {}",
            self.params.quality,
            if self.params.compact { "Deflate" } else { "LZ4" }
        )
    }
}

fn atlas_size(n: usize) -> (usize, usize) {
    (n.min(ATLAS_COLS) * T, n.div_ceil(ATLAS_COLS) * T)
}

impl TilesEncoder {
    /// Un solo JPEG per tutte le foto: l'intestazione si paga una volta.
    fn atlas(&self, f: &Frame, g: Grid, photos: &[usize]) -> Result<Vec<u8>> {
        let (aw, ah) = atlas_size(photos.len());
        let mut px = vec![0u8; aw * ah * 4];
        for (n, &i) in photos.iter().enumerate() {
            let (x, y, w, h) = g.rect(i);
            let (ax, ay) = (n % ATLAS_COLS * T, n / ATLAS_COLS * T);
            for j in 0..T {
                // Ai bordi ripete l'ultima riga, così il JPEG non inventa contorni.
                let src = row(&f.rgba, g.w, x, y + j.min(h - 1), w);
                let dst = &mut px[((ay + j) * aw + ax) * 4..][..T * 4];
                dst[..w * 4].copy_from_slice(src);
                for k in w..T {
                    dst.copy_within((w - 1) * 4..w * 4, k * 4);
                }
            }
        }
        compress(&px, aw, ah, self.params.quality, ColorType::Rgba)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or("pacchetto troncato")?;
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<usize> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]) as usize)
    }
    fn u32(&mut self) -> Result<usize> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
}

#[derive(Default)]
pub struct TilesDecoder {
    ready: bool,
}

impl Decoder for TilesDecoder {
    fn decode(&mut self, data: &[u8], width: u32, height: u32, out: &mut Frame) -> Result<bool> {
        let done = self.apply(data, width, height, out);
        // Dopo un errore l'immagine può essere a metà: si riparte da una completa.
        self.ready = done.is_ok();
        done.map(|_| true)
    }
}

impl TilesDecoder {
    fn apply(&self, data: &[u8], width: u32, height: u32, out: &mut Frame) -> Result<()> {
        check_size(width, height)?;
        let g = Grid { w: width as usize, h: height as usize };
        let mut r = Reader(data);
        let flags = r.u8()?;
        let raw_len = r.u32()?;
        // Caso peggiore: ogni riquadro con intestazione, tavolozza e pixel.
        if raw_len > g.w * g.h * 3 + g.count() * 1024 + 64 {
            return Err("pacchetto troppo grande".into());
        }
        let packed_len = r.u32()?;
        let packed = r.take(packed_len)?;
        let jpeg = r.0;
        let body = if flags & DEFLATE != 0 {
            miniz_oxide::inflate::decompress_to_vec_with_limit(packed, raw_len).map_err(|e| e.to_string())?
        } else {
            lz4_flex::block::decompress(packed, raw_len).map_err(|e| e.to_string())?
        };
        if flags & KEY != 0 {
            if (out.width, out.height) != (width, height) {
                *out = Frame::new(width, height);
            }
        } else if !self.ready || (out.width, out.height) != (width, height) {
            return Err("manca l'immagine di partenza".into());
        }

        let mut r = Reader(&body);
        if r.u8()? == 1 {
            let (x, y, w, h) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
            let dy = r.u16()? as u16 as i16 as isize;
            let top = y as isize + dy;
            if x + w > g.w || y + h > g.h || top < 0 || top + h as isize > g.h as isize {
                return Err("scorrimento fuori dai bordi".into());
            }
            apply_scroll(&mut out.rgba, g.w, Scroll { x, y, w, h, dy });
        }
        let n = r.u16()?;
        let mut list = Reader(r.take(n * 3)?);
        let mut photos = Vec::new();
        for _ in 0..n {
            let (i, kind) = (list.u16()?, list.u8()?);
            if i >= g.count() {
                return Err("riquadro inesistente".into());
            }
            if kind == PHOTO {
                photos.push(i);
            } else {
                read_tile(&mut r, kind, g.rect(i), g.w, &mut out.rgba)?;
            }
        }
        if !photos.is_empty() {
            if photos.len() > g.count() {
                return Err("troppe foto".into());
            }
            let (aw, ah) = atlas_size(photos.len());
            let px = decompress(jpeg, aw, ah)?;
            for (k, i) in photos.into_iter().enumerate() {
                let (x, y, w, h) = g.rect(i);
                let (ax, ay) = (k % ATLAS_COLS * T, k / ATLAS_COLS * T);
                for j in 0..h {
                    out.rgba[((y + j) * g.w + x) * 4..][..w * 4].copy_from_slice(row(&px, aw, ax, ay + j, w));
                }
            }
        }
        Ok(())
    }
}

fn read_tile(
    r: &mut Reader,
    kind: u8,
    rect: (usize, usize, usize, usize),
    stride: usize,
    out: &mut [u8],
) -> Result<()> {
    let (x, y, w, h) = rect;
    let at = |j: usize| ((y + j) * stride + x) * 4;
    match kind {
        SOLID => {
            let c = r.take(3)?;
            for j in 0..h {
                for p in out[at(j)..][..w * 4].as_chunks_mut::<4>().0 {
                    p[..3].copy_from_slice(c);
                }
            }
        }
        PALETTE => {
            let n = r.u8()? as usize + 1;
            let colors = r.take(n * 3)?;
            let bits = bits_for(n);
            let per = 8 / bits;
            let mask = (255u16 >> (8 - bits)) as u8;
            for j in 0..h {
                let packed = r.take(w.div_ceil(per))?;
                for (i, p) in out[at(j)..][..w * 4].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let c = (packed[i / per] >> (i % per * bits) & mask) as usize;
                    p[..3].copy_from_slice(colors.get(c * 3..c * 3 + 3).ok_or("colore inesistente")?);
                }
            }
        }
        RAW => {
            for c in 0..3 {
                for j in 0..h {
                    let mut left = 0u8;
                    let src = r.take(w)?;
                    for (p, v) in out[at(j)..][..w * 4].as_chunks_mut::<4>().0.iter_mut().zip(src) {
                        left = left.wrapping_add(*v);
                        p[c] = left;
                    }
                }
            }
        }
        _ => return Err("tipo di riquadro sconosciuto".into()),
    }
    Ok(())
}
