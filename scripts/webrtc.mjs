// Lo stesso schermo finto dentro al WebRTC di Chromium, quello che usano le riunioni nel browser.
// Uso: NODE_PATH=$(npm root -g) node scripts/webrtc.mjs   (serve playwright)
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";

const { chromium } = createRequire(import.meta.url)("playwright");
const [W, H, FPS, WARM, LONG] = [1280, 720, 30, 6, 8];
const SIZE = W * H * 4, COUNT = FPS * (WARM + LONG);
const run = (...a) => execFileSync("cargo", a, { maxBuffer: 2 ** 31, stdio: ["ignore", "pipe", "inherit"] });
run("build", "--release", "--locked", "-q", "-p", "video", "--example", "scene");
const target = JSON.parse(run("metadata", "--format-version=1", "--no-deps")).target_directory;
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "webrtc-"));
let film;
const server = http.createServer((q, r) => {
  const n = +q.url.slice(3);
  if (!q.url.startsWith("/f/")) return r.setHeader("content-type", "text/html"), r.end("<canvas id=a></canvas><video id=v muted></video>");
  const b = Buffer.alloc(SIZE);
  fs.readSync(film, b, 0, SIZE, n * SIZE);
  r.end(b);
}).listen(0, "127.0.0.1");
await new Promise((ok) => server.on("listening", ok));
const browser = await chromium.launch({ args: ["--disable-background-timer-throttling", "--disable-features=WebRtcHideLocalIpsWithMdns"] });

async function measure({ W, H, FPS, WARM, LONG, COUNT, codec }) {
  const BITS = 12, CELL = 16;
  const load = async (n) => new Uint8ClampedArray(await (await fetch(`/f/${n}`)).arrayBuffer());
  const a = document.getElementById("a"), v = document.getElementById("v");
  [a.width, a.height] = [W, H];
  const c = a.getContext("2d");
  const track = a.captureStream(FPS).getVideoTracks()[0];
  track.contentHint = "detail";
  const [p, q] = [new RTCPeerConnection(), new RTCPeerConnection()];
  p.onicecandidate = (e) => e.candidate && q.addIceCandidate(e.candidate);
  q.onicecandidate = (e) => e.candidate && p.addIceCandidate(e.candidate);
  q.ontrack = (e) => { v.srcObject = new MediaStream([e.track]); v.play(); };
  const t = p.addTransceiver(track, { direction: "sendonly", sendEncodings: [{ maxBitrate: 6e6 }] });
  const all = RTCRtpSender.getCapabilities("video").codecs;
  const mine = all.filter((x) => x.mimeType === `video/${codec}`);
  if (!mine.length) return null;
  t.setCodecPreferences(mine);
  await p.setLocalDescription();
  await q.setRemoteDescription(p.localDescription);
  await q.setLocalDescription();
  await p.setRemoteDescription(q.localDescription);

  const b = document.createElement("canvas");
  [b.width, b.height] = [W, H];
  const d = b.getContext("2d", { willReadFrequently: true });
  const drawn = [], got = [], late = [];
  let on = false, last = -1, small = 0;
  const seen = () => {
    v.requestVideoFrameCallback(seen);
    if (!on) return;
    small += v.videoWidth < W;
    d.drawImage(v, 0, 0, W, H);
    const bar = d.getImageData(0, 0, BITS * CELL, CELL).data;
    let n = 0;
    for (let i = 0; i < BITS; i++) n |= (bar[(8 * BITS * CELL + i * CELL + 8) * 4] > 128) << i;
    if (n === last || drawn[n] === undefined) return;
    last = n;
    late.push(performance.now() - drawn[n]);
    if (late.length % 12 === 1) got.push([n, d.getImageData(0, 0, W, H).data]);
  };
  v.requestVideoFrameCallback(seen);
  const stats = async () => {
    let s, e;
    for (const r of (await p.getStats()).values()) if (r.type === "outbound-rtp") s = r;
    e = s.codecId && (await p.getStats()).get(s.codecId);
    return { bytes: s.bytesSent, time: s.totalEncodeTime, frames: s.framesEncoded, name: s.encoderImplementation, mime: e?.mimeType };
  };
  let from;
  const start = performance.now();
  // Un paio di immagini pronte in anticipo, così il ritmo non dipende dalla lettura.
  const ahead = [];
  for (let n = 0; n < COUNT; n++) {
    while (ahead.length < 4 && n + ahead.length < COUNT) ahead.push(load(n + ahead.length));
    const px = await ahead.shift();
    const wait = start + (n * 1000) / FPS - performance.now();
    if (wait > 0) await new Promise((ok) => setTimeout(ok, wait));
    if (n === WARM * FPS) (from = await stats()), (on = true);
    c.putImageData(new ImageData(px, W, H), 0, 0);
    for (let i = 0; i < BITS; i++) {
      c.fillStyle = (n >> i) & 1 ? "#fff" : "#000";
      c.fillRect(i * CELL, 0, CELL, CELL);
    }
    drawn[n] = performance.now();
  }
  const to = await stats(), secs = (performance.now() - start) / 1000 - WARM;
  on = false;
  const db = [];
  for (const [n, px] of got) {
    const src = await load(n);
    let e = 0, k = 0;
    for (let i = W * 32 * 4; i < px.length; i += 4) for (let j = 0; j < 3; j++, k++) e += (px[i + j] - src[i + j]) ** 2;
    db.push(Math.min(99, 10 * Math.log10((255 * 255 * k) / Math.max(e, 1e-9))));
  }
  p.close(), q.close(), late.sort((x, y) => x - y);
  return {
    mbps: ((to.bytes - from.bytes) * 8) / secs / 1e6, ms: ((to.time - from.time) * 1000) / (to.frames - from.frames),
    fps: late.length / secs, db: db.reduce((x, y) => x + y, 0) / db.length, late: late[late.length >> 1], small, name: to.name, mime: to.mime,
  };
}

console.log("| Scena | WebRTC | Mbps | Codifica ms | Immagini al secondo | PSNR dB | Ritardo ms | |\n|---|---|---|---|---|---|---|---|");
try {
  for (const scene of ["typing", "scroll", "video"]) {
    const file = path.join(dir, scene), out = fs.openSync(file, "w");
    execFileSync(path.join(target, "release/examples/scene"), [scene, W, H, COUNT].map(String), { stdio: ["ignore", out, "inherit"] });
    fs.closeSync(out);
    film = fs.openSync(file, "r");
    for (const codec of ["VP8", "VP9", "H264", "AV1"]) {
      const page = await browser.newPage();
      await page.goto(`http://127.0.0.1:${server.address().port}/`);
      const r = await page.evaluate(measure, { W, H, FPS, WARM, LONG, COUNT, codec });
      await page.close();
      const f = (x) => x.toFixed(1);
      console.log(r ? `| ${scene} | ${codec} | ${r.mbps.toFixed(2)} | ${f(r.ms)} | ${f(r.fps)} | ${f(r.db)} | ${f(r.late)} | ${r.mime} ${r.name}${r.small ? ", rimpicciolito" : ""} |` : `| ${scene} | ${codec} | non c'è | | | | | |`);
    }
    fs.closeSync(film), fs.rmSync(file);
  }
} finally {
  await browser.close(), server.close(), fs.rmSync(dir, { recursive: true });
}
