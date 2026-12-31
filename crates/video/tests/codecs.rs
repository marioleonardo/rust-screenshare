use rand::{rngs::StdRng, Rng, SeedableRng};
use video::proto::{pack, unpack, Msg, Role, Shape, ShapeKind, HEADER};
use video::synth::{frame, Scene};
use video::*;

fn params(codec: Codec) -> Params {
    Params { codec, max_height: 0, ..Params::default() }
}

/// Codec disponibili qui: FFmpeg può mancare.
fn codecs() -> Vec<Codec> {
    Codec::ALL.into_iter().filter(|c| *c != Codec::Ffmpeg || !ffmpeg_encoders().is_empty()).collect()
}

#[test]
fn ogni_codec_ricostruisce_ogni_scena() {
    for codec in codecs() {
        for scene in Scene::ALL {
            let mut enc = encoder(&params(codec)).unwrap();
            let mut dec = decoder(codec).unwrap();
            let frames: Vec<_> = (0..12).map(|i| frame(scene, 640, 360, i)).collect();
            let mut out = Frame::default();
            let mut shown = 0;
            for f in &frames {
                for e in enc.encode(f, false).unwrap() {
                    assert!(shown > 0 || e.key, "{codec:?}: il primo pacchetto deve essere completo");
                    shown += dec.decode(&e.data, e.width, e.height, &mut out).unwrap() as usize;
                }
            }
            assert!(shown > 0, "{codec:?} {scene:?}: nessuna immagine");
            // I codec esterni possono essere indietro di un frame.
            let best = frames.iter().map(|f| psnr(f, &out)).fold(0.0, f64::max);
            assert!(best > 25.0, "{codec:?} {scene:?}: {best:.1} dB");
        }
    }
}

#[test]
fn riquadri_senza_perdita_su_testo_e_scorrimento() {
    for compact in [true, false] {
        for scene in [Scene::Typing, Scene::Scroll] {
            let mut enc = encoder(&Params { compact, ..params(Codec::Tiles) }).unwrap();
            let mut dec = decoder(Codec::Tiles).unwrap();
            let mut out = Frame::default();
            for i in 0..40 {
                // Misure non multiple di 64, per provare i bordi.
                let f = frame(scene, 700, 402, i);
                for e in enc.encode(&f, false).unwrap() {
                    dec.decode(&e.data, e.width, e.height, &mut out).unwrap();
                }
                assert!(out == f, "{scene:?} frame {i}");
            }
        }
    }
}

#[test]
fn riquadri_scorrimento_nei_due_versi_costa_poco() {
    let mut enc = encoder(&params(Codec::Tiles)).unwrap();
    let mut dec = decoder(Codec::Tiles).unwrap();
    let mut out = Frame::default();
    let mut full = 0;
    for (n, i) in [20, 24, 28, 22, 10, 11, 9].into_iter().enumerate() {
        let f = frame(Scene::Scroll, 1280, 720, i);
        let e = enc.encode(&f, false).unwrap().remove(0);
        dec.decode(&e.data, e.width, e.height, &mut out).unwrap();
        assert!(out == f, "frame {i}");
        if n == 0 {
            full = e.data.len();
        } else {
            assert!(e.data.len() * 4 < full, "scorrere costa {} contro {full}", e.data.len());
        }
    }
}

#[test]
fn riquadri_le_foto_ferme_diventano_perfette() {
    let p = Params { fps: 10, ..params(Codec::Tiles) };
    let mut enc = encoder(&p).unwrap();
    let mut dec = decoder(Codec::Tiles).unwrap();
    let mut out = Frame::default();
    let f = frame(Scene::Video, 640, 360, 3);
    for i in 0..60 {
        for e in enc.encode(&f, false).unwrap() {
            dec.decode(&e.data, e.width, e.height, &mut out).unwrap();
        }
        if i == 0 {
            assert!(out != f && !enc.can_skip_identical());
        }
    }
    assert!(out == f);
    assert!(enc.can_skip_identical());
    assert!(enc.encode(&f, false).unwrap().is_empty());
}

#[test]
fn riquadri_foto_che_scorre_torna_perfetta() {
    let p = Params { fps: 4, ..params(Codec::Tiles) };
    let mut enc = encoder(&p).unwrap();
    let mut dec = decoder(Codec::Tiles).unwrap();
    let mut out = Frame::default();
    let tall = frame(Scene::Video, 640, 720, 1);
    let mut last = Frame::default();
    for i in 0..90u32 {
        last = tall.crop(0, i.min(9) * 14, 640, 400);
        for e in enc.encode(&last, false).unwrap() {
            dec.decode(&e.data, e.width, e.height, &mut out).unwrap();
        }
    }
    assert!(out == last);
}

#[test]
fn rumore_e_misure_minime() {
    let mut rng = StdRng::seed_from_u64(7);
    for (w, h) in [(2, 2), (64, 64), (66, 2), (2, 130), (130, 66)] {
        for quality in [60, 100] {
            let mut enc = encoder(&Params { quality, ..params(Codec::Tiles) }).unwrap();
            let mut dec = decoder(Codec::Tiles).unwrap();
            let mut f = Frame::new(w, h);
            f.rgba.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[..3].copy_from_slice(&rng.random::<[u8; 3]>()));
            let mut out = Frame::default();
            let e = enc.encode(&f, false).unwrap().remove(0);
            dec.decode(&e.data, w, h, &mut out).unwrap();
            assert_eq!((out.width, out.height), (w, h));
            if quality == 100 {
                assert!(out == f);
            }
        }
    }
}

#[test]
fn immagine_completa_a_richiesta_e_cambio_misura() {
    for codec in codecs().into_iter().filter(|c| *c != Codec::Ffmpeg) {
        let mut enc = encoder(&params(codec)).unwrap();
        for i in 0..3 {
            enc.encode(&frame(Scene::Typing, 640, 360, i), false).unwrap();
        }
        // Chi entra ora deve poter partire da qui.
        let mut dec = decoder(codec).unwrap();
        let mut out = Frame::default();
        let e = enc.encode(&frame(Scene::Typing, 640, 360, 3), true).unwrap().remove(0);
        assert!(e.key, "{codec:?}");
        assert!(dec.decode(&e.data, 640, 360, &mut out).unwrap());
        let e = enc.encode(&frame(Scene::Typing, 320, 180, 3), false).unwrap().remove(0);
        assert!(e.key, "{codec:?} dopo il cambio misura");
        assert!(dec.decode(&e.data, 320, 180, &mut out).unwrap());
        assert_eq!((out.width, out.height), (320, 180));
    }
}

#[test]
fn delta_senza_partenza_e_rifiutato() {
    let mut enc = encoder(&params(Codec::Tiles)).unwrap();
    enc.encode(&frame(Scene::Typing, 320, 180, 0), false).unwrap();
    let e = enc.encode(&frame(Scene::Typing, 320, 180, 9), false).unwrap().remove(0);
    assert!(!e.key);
    let mut out = Frame::new(320, 180);
    assert!(decoder(Codec::Tiles).unwrap().decode(&e.data, 320, 180, &mut out).is_err());
}

#[test]
fn h264_rispetta_il_bitrate_e_batte_il_classico() {
    let frames: Vec<_> = (0..45).map(|i| frame(Scene::Video, 640, 360, i)).collect();
    let size = |p: &Params| -> usize {
        let mut enc = encoder(p).unwrap();
        frames.iter().flat_map(|f| enc.encode(f, false).unwrap()).map(|e| e.data.len()).sum()
    };
    let low = size(&Params { bitrate_kbps: 400, ..params(Codec::H264) });
    let kbps = low * 8 * 30 / 45 / 1000;
    assert!(kbps < 800, "{kbps} kbps invece di 400");
    assert!(size(&params(Codec::H264Classic)) > low * 5);
}

/// Dati rovinati o inventati: errore sì, panic o memoria fuori controllo no.
#[test]
fn dati_ostili_non_fanno_cadere_i_decoder() {
    let mut rng = StdRng::seed_from_u64(42);
    for codec in [Codec::Tiles, Codec::Mjpeg, Codec::H264] {
        let mut enc = encoder(&params(codec)).unwrap();
        let good: Vec<_> =
            [0, 5, 9].iter().flat_map(|i| enc.encode(&frame(Scene::Video, 192, 128, *i), false).unwrap()).collect();
        for round in 0..600 {
            let mut dec = decoder(codec).unwrap();
            let mut out = Frame::default();
            for e in &good {
                let mut d = e.data.clone();
                match round % 3 {
                    0 => (0..3).for_each(|_| {
                        let i = rng.random_range(0..d.len());
                        d[i] = rng.random();
                    }),
                    1 => d.truncate(rng.random_range(0..d.len())),
                    _ => d = (0..rng.random_range(0..300)).map(|_| rng.random()).collect(),
                }
                let _ = dec.decode(&d, 192, 128, &mut out);
                let _ = dec.decode(&d, rng.random_range(0..70_000), 130, &mut out);
            }
        }
    }
}

#[test]
fn protocollo_andata_e_ritorno() {
    let e = Encoded { key: true, width: 1920, height: 1080, data: vec![1, 2, 3] };
    for codec in Codec::ALL {
        let b = pack(codec, 77, 1_700_000_000_123, &e);
        let (h, data) = unpack(&b).unwrap();
        assert_eq!((h.codec, h.key, h.seq, h.time_ms), (codec, true, 77, 1_700_000_000_123));
        assert_eq!((h.width, h.height, data), (1920, 1080, &[1, 2, 3][..]));
        for n in 0..HEADER {
            assert!(unpack(&b[..n]).is_err());
        }
    }
    let msgs = [
        Msg::Hello {
            version: 1,
            role: Role::Viewer,
            room: "aula".into(),
            pin: "1234".into(),
            key: String::new(),
            owner: String::new(),
            web: false,
        },
        Msg::NeedKey,
        Msg::Shapes {
            shapes: vec![Shape {
                kind: ShapeKind::Text,
                from: [0.1, 0.2],
                to: [0.1, 0.2],
                color: [255, 0, 0, 255],
                text: "è qui".into(),
            }],
        },
    ];
    for m in msgs {
        assert_eq!(Msg::parse(&m.json()).unwrap(), m);
    }
    assert!(Msg::parse("{\"t\":\"boh\"}").is_err());
}

#[test]
fn ritaglio_e_riduzione_sempre_validi() {
    let f = frame(Scene::Typing, 641, 359, 0);
    for (x, y, w, h) in [(0, 0, 641, 359), (9999, 9999, 10, 10), (640, 358, 500, 500), (3, 5, 0, 0), (10, 10, 101, 51)]
    {
        let c = f.crop(x, y, w, h);
        c.check().unwrap();
        assert!(c.width.is_multiple_of(2) && c.height.is_multiple_of(2));
    }
    assert_eq!(&f.crop(10, 20, 4, 4).rgba[..4], &f.rgba[(20 * 641 + 10) * 4..][..4]);
    let s = frame(Scene::Typing, 1920, 1080, 0).fit_height(720);
    assert_eq!((s.width, s.height), (1280, 720));
    s.check().unwrap();
    assert_eq!(f.clone().fit_height(0).width, 641);
}

#[test]
fn parametri_assurdi_vengono_corretti() {
    let p = Params { fps: 0, bitrate_kbps: 0, quality: 0, keyframe_secs: 0, max_height: 1, ..Params::default() }.sane();
    assert!(p.fps >= 1 && p.bitrate_kbps >= 100 && p.quality >= 1 && p.keyframe_secs >= 1 && p.max_height >= 144);
    for codec in codecs() {
        let p = Params { codec, fps: 0, bitrate_kbps: 0, quality: 0, ..Params::default() };
        encoder(&p).unwrap().encode(&frame(Scene::Typing, 320, 180, 0), false).unwrap();
    }
    let p: Params = serde_json::from_str("{\"codec\":\"mjpeg\",\"campo_nuovo\":1}").unwrap();
    assert_eq!(p.codec, Codec::Mjpeg);
}

#[test]
fn immagine_minuscola_allargata_col_nero() {
    let f = Frame { width: 2, height: 2, rgba: vec![9; 16] }.at_least(4, 3);
    assert_eq!((f.width, f.height, f.rgba.len()), (4, 3, 48));
    assert_eq!((f.rgba[0], f.rgba[7], &f.rgba[8..11], f.rgba[16 + 4]), (9, 9, &[0, 0, 0][..], 9));
    f.check().unwrap();
}

#[test]
fn h264_riparte_subito_quando_cambia_misura() {
    let mut enc = encoder(&Params { codec: Codec::H264, ..Params::default() }).unwrap();
    let mut worst = 0;
    for (w, h) in [(1280, 720), (640, 360), (160, 64), (1280, 720), (160, 64), (1920, 1080)] {
        // Quanti fotogrammi prima che ne parta uno completo della misura nuova.
        let late = (0..200u32).position(|i| {
            let f = Frame { width: w, height: h, rgba: (0..w * h * 4).map(|p| (p * 7 + i * 13) as u8).collect() };
            enc.encode(&f, i == 0).unwrap().iter().any(|e| e.key && e.width == w)
        });
        worst = worst.max(late.unwrap_or(200));
    }
    assert!(worst <= 2, "{worst} fotogrammi persi");
}
