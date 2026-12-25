//! Encoder hardware tramite il programma `ffmpeg`: niente librerie da collegare, stesso codice sui tre sistemi.

use crate::{Encoded, Encoder, Frame, Params, Result};
use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::OnceLock;
use std::time::Duration;

#[cfg(target_os = "macos")]
const CANDIDATES: &[&str] = &["h264_videotoolbox", "libx264"];
#[cfg(windows)]
const CANDIDATES: &[&str] = &["h264_nvenc", "h264_amf", "h264_qsv", "h264_mf", "libx264"];
#[cfg(all(unix, not(target_os = "macos")))]
const CANDIDATES: &[&str] = &["h264_nvenc", "h264_vaapi", "h264_qsv", "libx264"];

fn command() -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // niente finestra di console
    }
    c
}

fn output_args(c: &mut Command, encoder: &str, p: &Params) {
    let own: &[&str] = match encoder {
        "h264_nvenc" => &["-pix_fmt", "yuv420p", "-preset", "p4", "-tune", "ull", "-zerolatency", "1", "-rc", "cbr"],
        "h264_amf" => &["-pix_fmt", "nv12", "-usage", "ultralowlatency", "-rc", "cbr"],
        "h264_qsv" => &["-pix_fmt", "nv12", "-preset", "veryfast", "-async_depth", "1"],
        "h264_mf" => &["-pix_fmt", "nv12", "-hw_encoding", "1", "-scenario", "display_remoting"],
        "h264_vaapi" => &["-vf", "format=nv12,hwupload", "-async_depth", "1"],
        "h264_videotoolbox" => &["-pix_fmt", "yuv420p", "-realtime", "1"],
        _ => &["-pix_fmt", "yuv420p", "-preset", "veryfast", "-tune", "zerolatency"],
    };
    let kbps = |n: u32| format!("{n}k");
    c.args(["-an", "-c:v", encoder]).args(own);
    c.args(["-b:v", &kbps(p.bitrate_kbps), "-maxrate", &kbps(p.bitrate_kbps), "-bufsize", &kbps(p.bitrate_kbps / 2)]);
    // Qui non si può chiedere un'immagine completa a comando: una ogni 2 secondi al massimo.
    c.args(["-g", &(p.keyframe_secs.min(2) * p.fps).to_string(), "-bf", "0"]);
    if p.threads > 0 {
        c.args(["-threads", &p.threads.to_string()]);
    }
}

fn device_args(c: &mut Command, encoder: &str) {
    if encoder == "h264_vaapi" {
        c.args(["-vaapi_device", "/dev/dri/renderD128"]);
    }
}

fn works(encoder: &str) -> bool {
    let mut c = command();
    device_args(&mut c, encoder);
    c.args(["-f", "lavfi", "-i", "color=size=640x360:rate=30", "-frames:v", "3"]);
    output_args(&mut c, encoder, &Params::default());
    c.args(["-f", "null", "-"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c.status().is_ok_and(|s| s.success())
}

pub fn available() -> &'static [&'static str] {
    static FOUND: OnceLock<Vec<&'static str>> = OnceLock::new();
    FOUND.get_or_init(|| CANDIDATES.iter().copied().filter(|e| works(e)).collect())
}

struct Process {
    child: Child,
    stdin: ChildStdin,
    packets: Receiver<(bool, Vec<u8>)>,
    size: (u32, u32),
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct FfmpegEncoder {
    params: Params,
    encoder: String,
    process: Option<Process>,
}

impl FfmpegEncoder {
    pub fn new(params: Params) -> Result<Self> {
        let found = available();
        let encoder = if params.ffmpeg_encoder.is_empty() {
            found.first().copied()
        } else {
            found.iter().copied().find(|e| *e == params.ffmpeg_encoder)
        };
        let encoder = encoder.ok_or("FFmpeg non trovato, o senza un encoder H.264 utilizzabile")?.to_string();
        Ok(Self { params, encoder, process: None })
    }

    fn start(&self, size: (u32, u32)) -> Result<Process> {
        let mut c = command();
        // -nostdin riguarda solo i comandi da tastiera: i frame arrivano comunque da pipe.
        c.args(["-probesize", "32", "-analyzeduration", "0"]);
        device_args(&mut c, &self.encoder);
        c.args(["-f", "rawvideo", "-pix_fmt", "rgba"]);
        c.args(["-s", &format!("{}x{}", size.0, size.1), "-r", &self.params.fps.to_string(), "-i", "pipe:0"]);
        output_args(&mut c, &self.encoder, &self.params);
        c.args(["-flush_packets", "1", "-flvflags", "no_duration_filesize", "-f", "flv", "pipe:1"]);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = c.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
        let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let (tx, packets) = channel();
        std::thread::spawn(move || {
            let mut flv = Flv { input: BufReader::new(stdout), headers: vec![], nal_len: 4 };
            let _ = flv.skip_header();
            while let Ok(p) = flv.next() {
                if p.1.is_empty() {
                    continue;
                }
                if tx.send(p).is_err() {
                    break;
                }
            }
        });
        Ok(Process { child, stdin, packets, size })
    }
}

impl Encoder for FfmpegEncoder {
    fn encode(&mut self, f: &Frame, _force_key: bool) -> Result<Vec<Encoded>> {
        f.check()?;
        if !f.width.is_multiple_of(2) || !f.height.is_multiple_of(2) {
            return Err("H.264 richiede lati pari".into());
        }
        let size = (f.width, f.height);
        if self.process.as_ref().is_none_or(|p| p.size != size) {
            self.process = Some(self.start(size)?);
        }
        let p = self.process.as_mut().unwrap();
        if let Err(e) = p.stdin.write_all(&f.rgba) {
            self.process = None;
            return Err(format!("ffmpeg si è chiuso: {e}"));
        }
        // Aspetta al massimo un frame; il resto arriva al giro dopo.
        let mut got = vec![];
        let mut wait = Duration::from_millis(1000 / self.params.fps as u64);
        loop {
            match p.packets.recv_timeout(wait) {
                Ok((key, data)) => got.push(Encoded { key, width: f.width, height: f.height, data }),
                Err(RecvTimeoutError::Timeout) => return Ok(got),
                Err(RecvTimeoutError::Disconnected) => {
                    self.process = None;
                    return Err("ffmpeg si è chiuso".into());
                }
            }
            wait = Duration::ZERO;
        }
    }

    fn can_skip_identical(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        format!("FFmpeg {}, {} kbps", self.encoder, self.params.bitrate_kbps)
    }
}

/// Lettore FLV minimo: ogni tag dichiara la sua lunghezza, quindi non serve aspettare il frame dopo.
struct Flv<R> {
    input: R,
    headers: Vec<u8>,
    nal_len: usize,
}

impl<R: Read> Flv<R> {
    fn bytes(&mut self, n: usize) -> std::io::Result<Vec<u8>> {
        let mut b = vec![0; n];
        self.input.read_exact(&mut b)?;
        Ok(b)
    }

    fn skip_header(&mut self) -> std::io::Result<()> {
        self.bytes(13).map(|_| ())
    }

    fn next(&mut self) -> std::io::Result<(bool, Vec<u8>)> {
        let h = self.bytes(11)?;
        let tag = self.bytes(u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize)?;
        self.bytes(4)?;
        if h[0] != 9 || tag.len() < 5 || tag[0] & 15 != 7 {
            return Ok((false, vec![]));
        }
        let key = tag[0] >> 4 == 1;
        match tag[1] {
            0 => self.read_headers(&tag[5..]).ok_or(std::io::ErrorKind::InvalidData)?,
            1 => {
                let mut out = if key { self.headers.clone() } else { vec![] };
                let mut d = &tag[5..];
                while d.len() > self.nal_len {
                    let (len, rest) = d.split_at(self.nal_len);
                    let len = len.iter().fold(0usize, |a, b| a << 8 | *b as usize);
                    let nal = rest.get(..len).ok_or(std::io::ErrorKind::InvalidData)?;
                    out.extend_from_slice(&[0, 0, 0, 1]);
                    out.extend_from_slice(nal);
                    d = &rest[len..];
                }
                return Ok((key, out));
            }
            _ => {}
        }
        Ok((false, vec![]))
    }

    /// SPS e PPS, da rimettere davanti a ogni immagine completa.
    fn read_headers(&mut self, d: &[u8]) -> Option<()> {
        self.nal_len = (*d.get(4)? & 3) as usize + 1;
        self.headers.clear();
        let mut at = 5;
        for mask in [0x1f, 0xff] {
            let n = *d.get(at)? & mask;
            at += 1;
            for _ in 0..n {
                let len = u16::from_be_bytes([*d.get(at)?, *d.get(at + 1)?]) as usize;
                self.headers.extend_from_slice(&[0, 0, 0, 1]);
                self.headers.extend_from_slice(d.get(at + 2..at + 2 + len)?);
                at += 2 + len;
            }
        }
        Some(())
    }
}
