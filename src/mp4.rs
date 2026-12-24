//! MP4 a frammenti per H.264: se l'app si chiude di colpo, il file resta leggibile.

use std::io::{Result, Write};

pub struct Mp4<W: Write> {
    w: W,
    size: (u32, u32),
    started: bool,
    fragment: u32,
    /// Il tempo del primo campione vale zero.
    zero: u64,
    samples: Vec<Sample>,
}

struct Sample {
    data: Vec<u8>,
    key: bool,
    at: u64,
}

/// Durata di un frammento, in millisecondi.
const FRAGMENT: u64 = 1000;

fn full(b: &mut Vec<u8>, name: &[u8; 4], version: u8, flags: u32, f: impl FnOnce(&mut Vec<u8>)) {
    atom(b, name, |b| {
        u32be(b, (version as u32) << 24 | flags);
        f(b);
    });
}

fn atom(b: &mut Vec<u8>, name: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    let at = b.len();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(name);
    f(b);
    let n = (b.len() - at) as u32;
    b[at..at + 4].copy_from_slice(&n.to_be_bytes());
}

fn u16be(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_be_bytes());
}

fn u32be(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_be_bytes());
}

/// Divide un flusso Annex B nelle sue unità.
fn nals(d: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i..i + 3] == [0, 0, 1] {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([d.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&s, e)| {
            let n = &d[s + 3..e];
            &n[..n.iter().rposition(|&x| x != 0).map_or(0, |p| p + 1)]
        })
        .filter(|n| !n.is_empty())
        .collect()
}

impl<W: Write> Mp4<W> {
    pub fn new(w: W, width: u32, height: u32) -> Self {
        Self { w, size: (width, height), started: false, fragment: 0, zero: 0, samples: Vec::new() }
    }

    /// Aggiunge un frame Annex B; `at` in millisecondi.
    pub fn add(&mut self, annexb: &[u8], key: bool, at: u64) -> Result<()> {
        let units = nals(annexb);
        if !self.started {
            let find = |t: u8| units.iter().find(|n| n[0] & 31 == t && n.len() > 3).copied();
            let (Some(sps), Some(pps)) = (find(7), find(8)) else { return Ok(()) };
            self.header(sps, pps)?;
            (self.started, self.zero) = (true, at);
        }
        let mut data = Vec::with_capacity(annexb.len() + 16);
        for n in units.iter().filter(|n| !matches!(n[0] & 31, 7..=9)) {
            u32be(&mut data, n.len() as u32);
            data.extend_from_slice(n);
        }
        if data.is_empty() {
            return Ok(());
        }
        // Tempi sempre crescenti, anche se due frame arrivano nello stesso millisecondo.
        let at = (at - self.zero).max(self.samples.last().map_or(0, |s| s.at + 1));
        if self.samples.first().is_some_and(|s| at - s.at >= FRAGMENT) {
            self.flush(at)?;
        }
        self.samples.push(Sample { data, key, at });
        Ok(())
    }

    pub fn finish(mut self, end: u64) -> Result<()> {
        let last = self.samples.last().map_or(0, |s| s.at + 1);
        self.flush(end.saturating_sub(self.zero).max(last))?;
        self.w.flush()
    }

    fn flush(&mut self, end: u64) -> Result<()> {
        let Some(first) = self.samples.first() else { return Ok(()) };
        self.fragment += 1;
        let mut b = Vec::new();
        let mut offset_at = 0;
        atom(&mut b, b"moof", |b| {
            full(b, b"mfhd", 0, 0, |b| u32be(b, self.fragment));
            atom(b, b"traf", |b| {
                full(b, b"tfhd", 0, 0x20000, |b| u32be(b, 1));
                full(b, b"tfdt", 1, 0, |b| b.extend_from_slice(&first.at.to_be_bytes()));
                // offset, durata, misura e tipo per ogni campione
                full(b, b"trun", 0, 0x701, |b| {
                    u32be(b, self.samples.len() as u32);
                    offset_at = b.len();
                    u32be(b, 0);
                    let ends = self.samples.iter().skip(1).map(|s| s.at).chain([end]);
                    for (s, e) in self.samples.iter().zip(ends) {
                        u32be(b, (e - s.at) as u32);
                        u32be(b, s.data.len() as u32);
                        u32be(b, if s.key { 0x0200_0000 } else { 0x0101_0000 });
                    }
                });
            });
        });
        let offset = b.len() as u32 + 8;
        b[offset_at..offset_at + 4].copy_from_slice(&offset.to_be_bytes());
        atom(&mut b, b"mdat", |b| self.samples.iter().for_each(|s| b.extend_from_slice(&s.data)));
        self.samples.clear();
        self.w.write_all(&b)
    }

    fn header(&mut self, sps: &[u8], pps: &[u8]) -> Result<()> {
        const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
        let (w, h) = self.size;
        let mut b = Vec::new();
        atom(&mut b, b"ftyp", |b| {
            b.extend_from_slice(b"isom\0\0\x02\0isomiso5iso6avc1mp41");
        });
        atom(&mut b, b"moov", |b| {
            full(b, b"mvhd", 0, 0, |b| {
                [0, 0, 1000, 0, 0x10000].into_iter().for_each(|v| u32be(b, v));
                u16be(b, 0x100);
                b.extend_from_slice(&[0; 10]);
                MATRIX.into_iter().for_each(|v| u32be(b, v));
                b.extend_from_slice(&[0; 24]);
                u32be(b, 2);
            });
            atom(b, b"trak", |b| {
                full(b, b"tkhd", 0, 3, |b| {
                    [0, 0, 1, 0, 0, 0, 0, 0, 0].into_iter().for_each(|v| u32be(b, v));
                    MATRIX.into_iter().for_each(|v| u32be(b, v));
                    u32be(b, w << 16);
                    u32be(b, h << 16);
                });
                atom(b, b"mdia", |b| {
                    full(b, b"mdhd", 0, 0, |b| [0, 0, 1000, 0, 0x55c4_0000].into_iter().for_each(|v| u32be(b, v)));
                    full(b, b"hdlr", 0, 0, |b| b.extend_from_slice(b"\0\0\0\0vide\0\0\0\0\0\0\0\0\0\0\0\0\0"));
                    atom(b, b"minf", |b| {
                        full(b, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8]));
                        atom(b, b"dinf", |b| {
                            full(b, b"dref", 0, 0, |b| {
                                u32be(b, 1);
                                full(b, b"url ", 0, 1, |_| {});
                            });
                        });
                        atom(b, b"stbl", |b| {
                            full(b, b"stsd", 0, 0, |b| {
                                u32be(b, 1);
                                avc1(b, w as u16, h as u16, sps, pps);
                            });
                            full(b, b"stts", 0, 0, |b| u32be(b, 0));
                            full(b, b"stsc", 0, 0, |b| u32be(b, 0));
                            full(b, b"stsz", 0, 0, |b| b.extend_from_slice(&[0; 8]));
                            full(b, b"stco", 0, 0, |b| u32be(b, 0));
                        });
                    });
                });
            });
            atom(b, b"mvex", |b| {
                full(b, b"trex", 0, 0, |b| [1, 1, 0, 0, 0].into_iter().for_each(|v| u32be(b, v)));
            });
        });
        self.w.write_all(&b)
    }
}

fn avc1(b: &mut Vec<u8>, w: u16, h: u16, sps: &[u8], pps: &[u8]) {
    atom(b, b"avc1", |b| {
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        b.extend_from_slice(&[0; 16]);
        u16be(b, w);
        u16be(b, h);
        u32be(b, 72 << 16);
        u32be(b, 72 << 16);
        u32be(b, 0);
        u16be(b, 1);
        b.extend_from_slice(&[0; 32]);
        u16be(b, 24);
        u16be(b, 0xffff);
        atom(b, b"avcC", |b| {
            b.extend_from_slice(&[1, sps[1], sps[2], sps[3], 0xff, 0xe1]);
            u16be(b, sps.len() as u16);
            b.extend_from_slice(sps);
            b.push(1);
            u16be(b, pps.len() as u16);
            b.extend_from_slice(pps);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divide_le_unita() {
        let d = [0, 0, 0, 1, 0x67, 1, 2, 3, 0, 0, 1, 0x68, 9, 0, 0, 0, 1, 0x65, 7];
        assert_eq!(nals(&d), [&[0x67, 1, 2, 3][..], &[0x68, 9], &[0x65, 7]]);
        assert!(nals(&[0, 0]).is_empty());
    }
}
