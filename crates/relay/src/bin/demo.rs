//! Caster finto, per provare senza uno schermo:
//! `cargo run -p relay --features native --bin demo -- <indirizzo> <stanza> <pin> <codec> <typing|scroll|video>`

use futures_util::{SinkExt, StreamExt};
use relay::client::connect;
use relay::tokio_tungstenite::tungstenite::Message;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use video::proto::{pack, Msg, Role, Shape, ShapeKind};
use video::synth::{frame, Scene};
use video::{encoder, Codec, Params};

#[tokio::main]
async fn main() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize, d: &str| a.get(i).cloned().unwrap_or(d.into());
    let codec = Codec::ALL.into_iter().find(|c| format!("{c:?}").eq_ignore_ascii_case(&arg(3, "tiles")));
    let params = Params { codec: codec.ok_or("codec sconosciuto")?, ..Params::default() };
    let scene = match arg(4, "scroll").as_str() {
        "typing" => Scene::Typing,
        "video" => Scene::Video,
        _ => Scene::Scroll,
    };
    let key = std::env::var("PUBLISH_KEY").unwrap_or_default();
    let mut ws = connect(&arg(0, "127.0.0.1"), Role::Publisher, &arg(1, "schermo"), &arg(2, ""), &key).await?;
    let mut enc = encoder(&params)?;
    println!("In onda: {}", enc.describe());
    let shapes = vec![
        Shape {
            kind: ShapeKind::Arrow,
            from: [0.3, 0.3],
            to: [0.5, 0.5],
            color: [255, 60, 60, 255],
            text: String::new(),
        },
        Shape {
            kind: ShapeKind::Text,
            from: [0.3, 0.27],
            to: [0.3, 0.27],
            color: [255, 60, 60, 255],
            text: "Guarda qui".into(),
        },
    ];
    ws.send(Message::text(Msg::Shapes { shapes }.json())).await.map_err(|e| e.to_string())?;
    let frames: Vec<_> = (0..90).map(|i| frame(scene, 1280, 720, i)).collect();
    let mut tick = tokio::time::interval(Duration::from_millis(1000 / params.fps as u64));
    let (mut n, mut seq, mut want) = (0, 0, true);
    loop {
        tokio::select! {
            m = ws.next() => match m {
                Some(Ok(Message::Text(t))) => want |= matches!(Msg::parse(&t), Ok(Msg::NeedKey)),
                Some(Ok(_)) => {}
                _ => return Err("connessione chiusa".into()),
            },
            _ = tick.tick() => {
                for e in enc.encode(&frames[n % frames.len()], want)? {
                    want &= !e.key;
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
                    ws.send(Message::binary(pack(codec.unwrap(), seq, now, &e))).await.map_err(|e| e.to_string())?;
                    seq += 1;
                }
                n += 1;
            }
        }
    }
}
