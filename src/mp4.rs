//! MP4 a frammenti per H.264 e Opus: se l'app si chiude di colpo, il file resta leggibile.

use std::io::{Result, Write};

pub struct Mp4<W: Write> {
    w: W,
    video: Option<(u32, u32)>,
    sound: bool,
    started: bool,
    fragment: u32,
    samples: Vec<Sample>,
    packets: Vec<Vec<u8>>,
    /// Campioni audio già scritti.
    played: u64,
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

/// Campioni audio per pacchetto Opus da 20 ms.
const PACKET: u32 = 960;

impl<W: Write> Mp4<W> {
    /// Un file con il video, l'audio, o entrambi.
    pub fn new(w: W, video: Option<(u32, u32)>, sound: bool) -> Self {
        Self { w, video, sound, started: false, fragment: 0, samples: Vec::new(), packets: Vec::new(), played: 0 }
    }

    /// Aggiunge un frame Annex B; `at` in millisecondi dall'inizio.
    pub fn add(&mut self, annexb: &[u8], key: bool, at: u64) -> Result<()> {
        let units = nals(annexb);
        let mut at = at;
        if !self.started {
            let find = |t: u8| units.iter().find(|n| n[0] & 31 == t && n.len() > 3).copied();
            let (Some(sps), Some(pps)) = (find(7), find(8)) else { return Ok(()) };
            self.header(Some((sps, pps)))?;
            at = 0;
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
        let at = at.max(self.samples.last().map_or(0, |s| s.at + 1));
        if self.samples.first().is_some_and(|s| at - s.at >= FRAGMENT) {
            self.flush(at)?;
        }
        self.samples.push(Sample { data, key, at });
        Ok(())
    }

    /// Aggiunge 20 ms di Opus stereo, subito dopo i precedenti.
    pub fn add_sound(&mut self, opus: Vec<u8>) -> Result<()> {
        if !self.started && self.video.is_none() {
            self.header(None)?;
        }
        self.packets.push(opus);
        // Con un'immagine ferma i frammenti li chiude l'audio.
        if self.video.is_none() && self.packets.len() >= 50 {
            self.flush(0)?;
        }
        Ok(())
    }

    pub fn finish(mut self, end: u64) -> Result<()> {
        let last = self.samples.last().map_or(0, |s| s.at + 1);
        self.flush(end.max(last))?;
        self.w.flush()
    }

    fn flush(&mut self, end: u64) -> Result<()> {
        if !self.started || self.samples.is_empty() && self.packets.is_empty() {
            return Ok(());
        }
        self.fragment += 1;
        let mut b = Vec::new();
        let mut offsets = Vec::new();
        atom(&mut b, b"moof", |b| {
            full(b, b"mfhd", 0, 0, |b| u32be(b, self.fragment));
            let mut track = |b: &mut Vec<u8>, id: u32, from: u64, all: &mut dyn Iterator<Item = [u32; 3]>| {
                atom(b, b"traf", |b| {
                    full(b, b"tfhd", 0, 0x20000, |b| u32be(b, id));
                    full(b, b"tfdt", 1, 0, |b| b.extend_from_slice(&from.to_be_bytes()));
                    // offset, durata, misura e tipo per ogni campione
                    full(b, b"trun", 0, 0x701, |b| {
                        let count = b.len();
                        u32be(b, 0);
                        offsets.push(b.len());
                        u32be(b, 0);
                        let mut n = 0u32;
                        for s in all {
                            s.into_iter().for_each(|v| u32be(b, v));
                            n += 1;
                        }
                        b[count..count + 4].copy_from_slice(&n.to_be_bytes());
                    });
                });
            };
            if let Some(first) = self.samples.first() {
                let ends = self.samples.iter().skip(1).map(|s| s.at).chain([end]);
                let kind = |key| if key { 0x0200_0000 } else { 0x0101_0000 };
                let mut all =
                    self.samples.iter().zip(ends).map(|(s, e)| [(e - s.at) as u32, s.data.len() as u32, kind(s.key)]);
                track(b, 1, first.at, &mut all);
            }
            if !self.packets.is_empty() {
                let mut all = self.packets.iter().map(|p| [PACKET, p.len() as u32, 0x0200_0000]);
                track(b, 2, self.played, &mut all);
            }
        });
        // Prima tutte le immagini, poi tutto l'audio.
        let mut at = b.len() as u32 + 8;
        let sizes = [self.samples.iter().map(|s| s.data.len()).sum::<usize>(), 0];
        let skip = usize::from(self.samples.is_empty());
        for (o, size) in offsets.into_iter().zip(sizes.into_iter().skip(skip)) {
            b[o..o + 4].copy_from_slice(&at.to_be_bytes());
            at += size as u32;
        }
        atom(&mut b, b"mdat", |b| {
            self.samples.iter().for_each(|s| b.extend_from_slice(&s.data));
            self.packets.iter().for_each(|p| b.extend_from_slice(p));
        });
        self.played += self.packets.len() as u64 * PACKET as u64;
        self.samples.clear();
        self.packets.clear();
        self.w.write_all(&b)
    }

    fn header(&mut self, h264: Option<(&[u8], &[u8])>) -> Result<()> {
        self.started = true;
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
                u32be(b, 3);
            });
            if let (Some((w, h)), Some((sps, pps))) = (self.video, h264) {
                trak(b, 1, 1000, Some((w, h)), |b| avc1(b, w as u16, h as u16, sps, pps));
            }
            if self.sound {
                trak(b, 2, 48_000, None, opus);
            }
            atom(b, b"mvex", |b| {
                for id in self.video.map(|_| 1).into_iter().chain(self.sound.then_some(2)) {
                    full(b, b"trex", 0, 0, |b| [id, 1, 0, 0, 0].into_iter().for_each(|v| u32be(b, v)));
                }
            });
        });
        self.w.write_all(&b)
    }
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

fn trak(b: &mut Vec<u8>, id: u32, scale: u32, size: Option<(u32, u32)>, entry: impl FnOnce(&mut Vec<u8>)) {
    atom(b, b"trak", |b| {
        full(b, b"tkhd", 0, 3, |b| {
            [0, 0, id, 0, 0, 0, 0, 0].into_iter().for_each(|v| u32be(b, v));
            u32be(b, if size.is_some() { 0 } else { 0x0100_0000 });
            MATRIX.into_iter().for_each(|v| u32be(b, v));
            let (w, h) = size.unwrap_or_default();
            u32be(b, w << 16);
            u32be(b, h << 16);
        });
        atom(b, b"mdia", |b| {
            full(b, b"mdhd", 0, 0, |b| [0, 0, scale, 0, 0x55c4_0000].into_iter().for_each(|v| u32be(b, v)));
            let kind = if size.is_some() { b"vide" } else { b"soun" };
            full(b, b"hdlr", 0, 0, |b| {
                b.extend_from_slice(&[0; 4]);
                b.extend_from_slice(kind);
                b.extend_from_slice(&[0; 13]);
            });
            atom(b, b"minf", |b| {
                match size {
                    Some(_) => full(b, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8])),
                    None => full(b, b"smhd", 0, 0, |b| u32be(b, 0)),
                }
                atom(b, b"dinf", |b| {
                    full(b, b"dref", 0, 0, |b| {
                        u32be(b, 1);
                        full(b, b"url ", 0, 1, |_| {});
                    });
                });
                atom(b, b"stbl", |b| {
                    full(b, b"stsd", 0, 0, |b| {
                        u32be(b, 1);
                        entry(b);
                    });
                    full(b, b"stts", 0, 0, |b| u32be(b, 0));
                    full(b, b"stsc", 0, 0, |b| u32be(b, 0));
                    full(b, b"stsz", 0, 0, |b| b.extend_from_slice(&[0; 8]));
                    full(b, b"stco", 0, 0, |b| u32be(b, 0));
                });
            });
        });
    });
}

fn opus(b: &mut Vec<u8>) {
    atom(b, b"Opus", |b| {
        b.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        b.extend_from_slice(&[0; 8]);
        u16be(b, 2);
        u16be(b, 16);
        u32be(b, 0);
        u32be(b, 48_000 << 16);
        atom(b, b"dOps", |b| {
            b.extend_from_slice(&[0, 2]);
            u16be(b, 312);
            u32be(b, 48_000);
            b.extend_from_slice(&[0, 0, 0]);
        });
    });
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
