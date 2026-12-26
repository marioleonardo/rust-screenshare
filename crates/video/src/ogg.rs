//! Messaggi vocali: pacchetti Opus da 20 ms dentro un file Ogg, che si apre con qualsiasi lettore.

use crate::team::{MAX_VOICE, RATE, SAMPLES};
use crate::Result;

/// Dieci minuti.
pub const MAX_PACKETS: usize = 30_000;
/// Campioni iniziali da saltare: il codec si sta ancora assestando.
const SKIP: u16 = 312;

fn crc(b: &[u8]) -> u32 {
    b.iter()
        .fold(0, |c, b| (0..8).fold(c ^ (*b as u32) << 24, |c, _| c << 1 ^ if c >> 31 == 1 { 0x04c1_1db7 } else { 0 }))
}

fn page(out: &mut Vec<u8>, kind: u8, at: u64, n: u32, packets: &[&[u8]]) {
    let mut p = b"OggS\0".to_vec();
    p.push(kind);
    p.extend(at.to_le_bytes());
    p.extend(1u32.to_le_bytes());
    p.extend(n.to_le_bytes());
    p.extend([0; 4]);
    let sizes: Vec<u8> =
        packets.iter().flat_map(|d| std::iter::repeat_n(255, d.len() / 255).chain([(d.len() % 255) as u8])).collect();
    p.push(sizes.len() as u8);
    p.extend(sizes);
    packets.iter().for_each(|d| p.extend(*d));
    let sum = crc(&p);
    p[22..26].copy_from_slice(&sum.to_le_bytes());
    out.extend(p);
}

pub fn write(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend(SKIP.to_le_bytes());
    head.extend(RATE.to_le_bytes());
    head.extend([0; 3]);
    let mut tags = b"OpusTags".to_vec();
    tags.extend(8u32.to_le_bytes());
    tags.extend(b"Rustrovo");
    tags.extend([0; 4]);
    let mut out = Vec::new();
    page(&mut out, 2, 0, 0, &[&head]);
    page(&mut out, 0, 0, 1, &[&tags]);
    // Mezzo secondo per pagina: anche coi pacchetti più grandi le misure ci stanno.
    let pages = packets.chunks(25);
    let last = pages.len();
    for (i, c) in pages.enumerate() {
        let at = ((i * 25 + c.len()) * SAMPLES) as u64;
        let c: Vec<&[u8]> = c.iter().map(Vec::as_slice).collect();
        page(&mut out, if i + 1 == last { 4 } else { 0 }, at, i as u32 + 2, &c);
    }
    out
}

/// Solo i file fatti come sopra.
pub fn read(b: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let (mut at, mut open) = (0, Vec::new());
    while at < b.len() {
        let bad = "messaggio vocale rovinato";
        let head = b.get(at..at + 27).filter(|h| h.starts_with(b"OggS\0")).ok_or(bad)?;
        let sizes = b.get(at + 27..at + 27 + head[26] as usize).ok_or(bad)?;
        at += 27 + sizes.len();
        for s in sizes {
            open.extend(b.get(at..at + *s as usize).ok_or(bad)?);
            at += *s as usize;
            if *s < 255 {
                packets.push(std::mem::take(&mut open));
            }
            if open.len() > MAX_VOICE || packets.len() > MAX_PACKETS + 2 {
                return Err("messaggio vocale troppo lungo".into());
            }
        }
    }
    if packets.len() < 3 || !packets[0].starts_with(b"OpusHead") || packets[0].get(9) != Some(&1) {
        return Err("non è un messaggio vocale".into());
    }
    packets.drain(..2);
    Ok(packets)
}

pub fn seconds(packets: usize) -> u32 {
    (packets * SAMPLES).div_ceil(RATE as usize) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn si_rilegge_uguale() {
        let all: Vec<Vec<u8>> = (0..130usize).map(|i| vec![i as u8; [1, 60, 254, 255, 256, 700][i % 6]]).collect();
        let b = write(&all);
        assert_eq!(read(&b).unwrap(), all);
        assert_eq!(seconds(all.len()), 3);
        for cut in [0, 10, 40, b.len() - 3] {
            assert!(read(&b[..cut]).is_err());
        }
        assert!(read(&[b'O'; 500]).is_err());
        // Un valore noto del CRC dei file Ogg.
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
    }
}
