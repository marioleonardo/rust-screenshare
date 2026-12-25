//! Il minimo di STUN (RFC 8489): "da che indirizzo mi vedi?".

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

pub fn request(id: [u8; 12]) -> Vec<u8> {
    let mut b = vec![0, 1, 0, 0];
    b.extend_from_slice(&COOKIE);
    b.extend_from_slice(&id);
    b
}

/// La risposta non è mai molto più grande della domanda: non serve ad amplificare attacchi.
pub fn reply(b: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
    if b.len() < 20 || b[..2] != [0, 1] || b[4..8] != COOKIE {
        return None;
    }
    let ip = from.ip().to_canonical();
    let (family, mut addr) = match ip {
        IpAddr::V4(a) => (1, a.octets().to_vec()),
        IpAddr::V6(a) => (2, a.octets().to_vec()),
    };
    addr.iter_mut().zip(&b[4..20]).for_each(|(a, k)| *a ^= k);
    let port = from.port() ^ 0x2112;
    let mut out = vec![1, 1, 0, addr.len() as u8 + 8];
    out.extend_from_slice(&b[4..20]);
    out.extend_from_slice(&[0, 0x20, 0, addr.len() as u8 + 4, 0, family]);
    out.extend_from_slice(&port.to_be_bytes());
    out.extend_from_slice(&addr);
    Some(out)
}

pub fn answer(b: &[u8], id: [u8; 12]) -> Option<SocketAddr> {
    if b.len() < 20 || b[..2] != [1, 1] || b[4..8] != COOKIE || b[8..20] != id {
        return None;
    }
    let mut rest = &b[20..];
    while rest.len() >= 4 {
        let len = u16::from_be_bytes([rest[2], rest[3]]) as usize;
        let v = rest.get(4..4 + len)?;
        if rest[..2] == [0, 0x20] && len >= 8 {
            let port = u16::from_be_bytes([v[2], v[3]]) ^ 0x2112;
            let raw: Vec<u8> = v[4..].iter().zip(&b[4..20]).map(|(a, k)| a ^ k).collect();
            let ip: IpAddr = match raw.len() {
                4 => Ipv4Addr::from(<[u8; 4]>::try_from(raw).ok()?).into(),
                16 => Ipv6Addr::from(<[u8; 16]>::try_from(raw).ok()?).into(),
                _ => return None,
            };
            return Some((ip, port).into());
        }
        rest = rest.get(4 + len.next_multiple_of(4)..)?;
    }
    None
}

#[test]
fn andata_e_ritorno() {
    for a in ["203.0.113.7:4567", "[2001:db8::9]:80"] {
        let a: SocketAddr = a.parse().unwrap();
        let r = reply(&request([7; 12]), a).unwrap();
        assert_eq!(answer(&r, [7; 12]), Some(a));
        assert_eq!(answer(&r, [8; 12]), None);
        for n in 0..r.len() {
            answer(&r[..n], [7; 12]);
        }
    }
    assert!(reply(b"ciao", "1.2.3.4:5".parse().unwrap()).is_none());
}
