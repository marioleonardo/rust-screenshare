// Prova la pagina in un browser vero: node crates/web/e2e/e2e.mjs [cartella dei binari] [cartella screenshot]
// Serve playwright e i binari `relay` e `demo` (feature native).
import { writeFile } from "node:fs/promises";
import { existsSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { createRequire } from "node:module";
import { spawn } from "node:child_process";
import assert from "node:assert/strict";
const { chromium } = createRequire(import.meta.url)("playwright");

const bin = process.argv[2] ?? "target/release";
const shots = process.argv[3];
const port = 7900 + Math.floor(Math.random() * 90);
const base = `http://localhost:${port}`;
const children = [];
const run = (name, args = [], env = {}) => {
  const c = spawn(`${bin}/${name}`, args, { env: { ...process.env, ...env }, stdio: "ignore" });
  children.push(c);
  return c;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
// SOLO=parola fa girare solo le prove che la contengono (regola: "una|altra").
const test = async (name, f) => {
  if (!new RegExp(process.env.SOLO ?? "").test(name)) return;
  try {
    const skipped = await f();
    console.log(skipped ? `saltato  ${name}: ${skipped}` : `ok       ${name}`);
  } catch (e) {
    failed++;
    console.log(`FALLITO  ${name}\n${e.stack}`);
  }
};

// Impronta e numero di colori: dice se l'immagine c'è e se cambia.
const look = (page) =>
  page.evaluate(() => {
    const c = document.getElementById("screen");
    const d = new Uint32Array(c.getContext("2d").getImageData(0, 0, c.width, c.height).data.buffer);
    let h = 0;
    const colors = new Set();
    for (let i = 0; i < d.length; i += 7) {
      h = (h * 31 + d[i]) | 0;
      if (colors.size < 50) colors.add(d[i]);
    }
    return { h, colors: colors.size, w: c.width, height: c.height };
  });
const waitPicture = async (page) => {
  for (let i = 0; i < 60; i++) {
    const l = await look(page);
    if (l.colors > 5) return l;
    await sleep(100);
  }
  throw new Error("nessuna immagine: " + (await page.textContent("#message")));
};

run("relay", [], { LISTEN: `127.0.0.1:${port}` });
await sleep(400);
const browser = await chromium.launch();
const errors = [];
// Il browser completo chiede l'icona anche al finto accesso, e in incognito non ha il servizio degli avvisi.
const known = (m) => m.location().url === `http://127.0.0.1:${port + 200}/favicon.ico` || m.text().includes("Push API in incognito");
const complain = (m) => known(m) || errors.push(m.text());
const open = async (url, opts = {}) => {
  const ctx = await browser.newContext(opts);
  const page = await ctx.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => m.type() === "error" && complain(m));
  await page.goto(url);
  return page;
};

for (const codec of ["tiles", "mjpeg", "h264"]) {
  await test(`guarda: ${codec}`, async () => {
    const demo = run("demo", [`localhost:${port}`, codec, "12", codec, "scroll"]);
    await sleep(500);
    const page = await open(`${base}/#stanza=${codec}&pin=12`);
    if (codec === "h264") {
      const ok = await page.evaluate(
        async () => window.VideoDecoder && (await VideoDecoder.isConfigSupported({ codec: "avc1.42C01F" })).supported,
      );
      if (!ok) return demo.kill() && "questo Chromium non ha H.264";
    }
    const a = await waitPicture(page);
    assert.deepEqual([a.w, a.height], [1280, 720]);
    await sleep(400);
    assert.notEqual((await look(page)).h, a.h, "l'immagine non si muove");
    await sleep(1200);
    assert.match(await page.textContent("#stats"), /1280×720 · \d+ fps/);
    if (shots) await page.screenshot({ path: `${shots}/guarda-${codec}.png` });
    demo.kill("SIGKILL");
    await page.waitForFunction(() => document.getElementById("message").textContent === "In pausa");
    await page.close();
  });
}

await test("PIN errato spiegato", async () => {
  const demo = run("demo", [`localhost:${port}`, "chiusa", "12", "tiles", "typing"]);
  await sleep(500);
  const page = await open(base);
  await page.fill("#room", "chiusa");
  await page.fill("#pin", "99");
  await page.click("#join button");
  await page.waitForSelector("#notice:not([hidden])");
  assert.match(await page.textContent("#notice"), /PIN errato/);
  if (shots) await page.screenshot({ path: `${shots}/pin.png` });
  await page.fill("#pin", "12");
  await page.click("#join button");
  await waitPicture(page);
  demo.kill();
});

await test("sul telefono si guarda soltanto, e lo dice", async () => {
  const ctx = await browser.newContext({ viewport: { width: 390, height: 844 } });
  await ctx.addInitScript(() => delete MediaDevices.prototype.getDisplayMedia);
  const page = await ctx.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto(base);
  await page.click("#tab-cast");
  await page.waitForSelector("#noshare:not([hidden])");
  assert.match(await page.textContent("#noshare"), /telefoni/);
  assert.ok(await page.isDisabled("#start"));
  if (shots) await page.screenshot({ path: `${shots}/solo-guardare.png`, fullPage: true });
  await page.click("#tab-watch");
  assert.ok(await page.isEnabled("#join button"));
  await ctx.close();
});

// Senza schermo la cattura vera non parte: la sostituisce un canvas animato, il resto è reale.
const fakeScreen = () => {
  if (!navigator.mediaDevices) return; // about:blank
  navigator.mediaDevices.getDisplayMedia = async () => {
    const c = Object.assign(document.createElement("canvas"), { width: 1000, height: 600 });
    const g = c.getContext("2d");
    let n = 0;
    setInterval(() => {
      const fill = g.createLinearGradient(0, 0, 1000, 600);
      fill.addColorStop(0, "#024");
      fill.addColorStop(1, "#fa0");
      g.fillStyle = fill;
      g.fillRect(0, 0, 1000, 600);
      g.fillStyle = "#fff";
      g.font = "60px monospace";
      g.fillText("frame " + n++, 80, 300);
    }, 40);
    const s = c.captureStream(25);
    if (window.tone) {
      const a = new AudioContext();
      const o = a.createOscillator();
      const d = a.createMediaStreamDestination();
      o.connect(d);
      o.start();
      s.addTrack(d.stream.getAudioTracks()[0]);
    }
    return s;
  };
};
for (const codec of ["Riquadri", "H.264", "MJPEG"]) {
  await test(`trasmetti dal browser: ${codec}`, async () => {
    const ctx = await browser.newContext();
    await ctx.addInitScript(fakeScreen);
    const caster = await ctx.newPage();
    caster.on("pageerror", (e) => errors.push(e.message));
    await caster.goto(base);
    const room = "da-" + codec.replace(".", "");
    await caster.click("#tab-cast");
    await caster.fill("#croom", room);
    await caster.fill("#cpin", "777");
    await caster.click("#share summary");
    await caster.selectOption("#codec", { label: codec });
    await caster.click("#start");
    await caster.waitForFunction(
      () => /In onda/.test(document.getElementById("stats").textContent) || !document.getElementById("notice").hidden,
    );
    const why = await caster.textContent("#notice");
    if (codec === "H.264" && /creare H.264/.test(why)) return "questo Chromium non crea H.264";
    assert.equal(why, "");
    const viewer = await open(`${base}/#stanza=${room}&pin=777`);
    const a = await waitPicture(viewer);
    assert.deepEqual([a.w, a.height], [1000, 600]);
    await sleep(1300);
    assert.notEqual((await look(viewer)).h, a.h);
    await caster.waitForFunction(() => /1 spettatore/.test(document.getElementById("stats").textContent));
    if (shots) await viewer.screenshot({ path: `${shots}/${room}.png` });

    const says = (page, t) => page.waitForFunction((t) => document.getElementById("message").textContent.startsWith(t), t);
    await caster.click("#pause");
    await says(viewer, "In pausa");
    const late = await open(`${base}/#stanza=${room}&pin=777`);
    await waitPicture(late);
    await late.close();
    await caster.click("#blank");
    await says(viewer, "Schermo oscurato");
    await sleep(500);
    assert.equal((await look(viewer)).colors, 1, "dopo Oscura deve restare tutto nero");
    if (shots) await caster.screenshot({ path: `${shots}/oscura.png` });
    await caster.click("#blank");
    await says(viewer, "");
    await waitPicture(viewer);
    await caster.click("#leave");
    await viewer.waitForSelector("#notice:not([hidden])");
    assert.match(await viewer.textContent("#notice"), /finita/);
  });
}

await test("audio del computer: stereo, solo se chi guarda lo vuole", async () => {
  const demo = await open(base);
  await demo.evaluate(async () => {
    const ws = new WebSocket(location.origin.replace("http", "ws") + "/ws?role=publisher");
    const says = [];
    ws.onmessage = (m) => says.push(String(m.data));
    await new Promise((r) => (ws.onopen = r));
    ws.send(JSON.stringify({ t: "hello", version: 1, role: "publisher", room: "suono", pin: "12", key: "", owner: "" }));
    ws.send(JSON.stringify({ t: "status", state: "live" }));
    let seq = 0;
    const enc = new AudioEncoder({
      error: (e) => console.error(e),
      output: (c) => {
        const b = new Uint8Array(8 + c.byteLength);
        b[0] = 2;
        new DataView(b.buffer).setUint32(4, seq++, true);
        c.copyTo(b.subarray(8));
        ws.send(b);
      },
    });
    enc.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, bitrate: 96000 });
    // Suona solo a sinistra: a destra non deve arrivare nulla.
    let n = 0;
    setInterval(() => {
      const f = new Float32Array(1920);
      for (let i = 0; i < 960; i++) f[i] = 0.4 * Math.sin((2 * Math.PI * 440 * (n + i)) / 48000);
      const d = new AudioData({ format: "f32-planar", sampleRate: 48000, numberOfFrames: 960, numberOfChannels: 2, timestamp: (n / 48) * 1000, data: f });
      n += 960;
      enc.encode(d);
      d.close();
    }, 20);
  });
  const page = await (await browser.newContext()).newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  await page.addInitScript(() => {
    window.heard = [];
    const start = AudioBufferSourceNode.prototype.start;
    AudioBufferSourceNode.prototype.start = function (...a) {
      const peak = (c) => Math.max(...this.buffer.getChannelData(c).map(Math.abs));
      window.heard.push([this.buffer.numberOfChannels, peak(0), this.buffer.numberOfChannels > 1 ? peak(1) : 0]);
      return start.apply(this, a);
    };
  });
  await page.goto(`${base}/#stanza=suono&pin=12`);
  await page.waitForSelector("#sound:not([hidden])");
  await sleep(300);
  assert.equal(await page.evaluate(() => heard.length), 0, "suona senza permesso");
  await page.click("#sound");
  await page.waitForFunction(() => heard.length > 40);
  const [channels, left, right] = await page.evaluate(() => heard.at(-1));
  assert.equal(channels, 2);
  assert.ok(left > 0.3 && right < 0.05, `${left} ${right}`);
  await page.click("#sound");
  await sleep(200);
  const n = await page.evaluate(() => heard.length);
  await sleep(400);
  assert.equal(await page.evaluate(() => heard.length), n, "spento deve tacere");
  await demo.close();
});

await test("telefono: niente scorrimento laterale, regolazioni coerenti", async () => {
  const page = await open(base, { viewport: { width: 360, height: 740 }, deviceScaleFactor: 2 });
  await page.click("#tab-cast");
  await page.click("#share summary");
  await page.selectOption("#preset", { label: "Video fluido" });
  assert.equal(await page.inputValue("#bitrate"), "6000");
  assert.ok(await page.isVisible("#lbitrate"));
  assert.ok(!(await page.isVisible("#lquality")));
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  if (shots) await page.screenshot({ path: `${shots}/telefono.png`, fullPage: true });
});

// Il team, con uno Zitadel finto (`cargo build -p fakeoidc`).
const tport = port + 100;
const oport = port + 200;
const tbase = `http://localhost:${tport}`;
const histories = mkdtempSync(`${tmpdir()}/rustrovo-`);
run("fakeoidc", [String(oport)]);
await sleep(300);
const oidc = { OIDC_ISSUER: `http://127.0.0.1:${oport}`, OIDC_CLIENT_ID: "app", OIDC_WEB_CLIENT_ID: "web" };
run("relay", [], { LISTEN: `127.0.0.1:${tport}`, GUESTS: "on", HISTORY: "choice", ENCRYPTION: "choice", DATA: histories, ...oidc, ZITADEL_TOKEN: "chiave-di-prova", ZITADEL_PROJECT: "progetto" });
await sleep(500);
// Il primo byte dice se è voce o webcam.
const kind = (page, b) => (b[0] === 2 ? page.voice : page.cam);
const member = async (who, from = loud, at = tbase) => {
  const ctx = await from.newContext({ permissions: ["microphone", "camera"], viewport: { width: 1100, height: 700 } });
  await ctx.addInitScript(fakeScreen);
  const page = await ctx.newPage();
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => m.type() === "error" && complain(m));
  // Conta i pacchetti voce, per vedere davvero chi parla e quando.
  await ctx.addInitScript(() => {
    const send = WebSocket.prototype.send;
    WebSocket.prototype.send = function (b) {
      if (this.url.endsWith("/team")) window.team = this;
      return send.call(this, b);
    };
  });
  page.voice = { out: 0, in: 0 };
  page.cam = { out: 0, in: 0 };
  page.screen = 0;
  page.on("websocket", (ws) => {
    if (/\/ws/.test(ws.url())) ws.on("framereceived", (f) => typeof f.payload !== "string" && page.screen++);
    if (!ws.url().endsWith("/team")) return;
    ws.on("framesent", (f) => typeof f.payload !== "string" && kind(page, f.payload).out++);
    ws.on("framereceived", (f) => typeof f.payload !== "string" && kind(page, f.payload).in++);
  });
  await page.goto(at);
  await page.click("#signin");
  await page.click(`#${who}`);
  await page.waitForSelector("#inside:not([hidden])");
  return page;
};
const loud = await chromium.launch({
  args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
});
await test("team: accesso, apertura automatica, voce, puntatore", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  const dario = await member("dario");
  assert.match(await bruno.textContent("#tstate"), /Bruno Prova/);
  await bruno.waitForFunction(() => /Anna/.test(document.getElementById("people").textContent));
  if (shots) await bruno.screenshot({ path: `${shots}/team.png` });

  await anna.click("#tab-cast");
  await anna.click("#tshare");
  // Nessuno tocca niente: a Bruno lo schermo si apre da solo.
  await waitPicture(bruno);
  assert.ok(!(await bruno.isVisible("#copy")), "lo schermo del team non ha un link");
  assert.equal(await bruno.evaluate(() => location.hash), "");
  assert.equal(await dario.locator("#live li").count(), 0, "un'altra organizzazione non vede nulla");

  await sleep(800);
  assert.deepEqual([anna.voice.out, bruno.voice.out], [0, 0], "nessun microfono si apre da solo");
  await anna.click("#mic");
  await anna.waitForFunction(() => document.getElementById("mic").textContent === "Microfono aperto");
  for (let i = 0; i < 40 && !bruno.voice.in; i++) await sleep(100);
  assert.ok(bruno.voice.in > 0, "la voce non arriva");
  assert.equal(bruno.voice.out, 0);
  await bruno.click("#mic");
  for (let i = 0; i < 40 && !anna.voice.in; i++) await sleep(100);
  assert.ok(anna.voice.in > 0);
  await bruno.click("#mic");
  await sleep(300);
  const quiet = bruno.voice.out;
  await sleep(800);
  assert.equal(bruno.voice.out, quiet, "a microfono chiuso non parte nulla");

  const at = await bruno.locator("#screen").boundingBox();
  await bruno.mouse.move(at.x + at.width / 2, at.y + at.height / 2);
  await anna.waitForFunction(() => /Bruno/.test(document.getElementById("pointers").textContent));
  if (shots) await anna.screenshot({ path: `${shots}/team-onda.png` });
  if (shots) await bruno.screenshot({ path: `${shots}/team-guarda.png` });

  // Il link aperto a tutti: senza account si vede, spento non più.
  await anna.click("#open");
  await anna.waitForSelector("#copy:not([hidden])");
  const guest = await open(await anna.evaluate(() => location.href));
  await waitPicture(guest);
  assert.ok(!(await guest.isVisible("#mic")) && !(await guest.isVisible("#control")));
  if (shots) await anna.screenshot({ path: `${shots}/link-aperto.png` });
  await anna.click("#open");
  await guest.waitForSelector("#notice:not([hidden])", { timeout: 10000 });
  assert.match(await guest.textContent("#notice"), /non hai accesso/);
  await guest.close();
  await waitPicture(bruno);

  await anna.click("#leave");
  await bruno.waitForSelector("#home:not([hidden])");
  // Ricaricando si resta collegati; uscendo no.
  await bruno.reload();
  await bruno.waitForSelector("#inside:not([hidden])");
  await bruno.click("#signout");
  await bruno.reload();
  await sleep(500);
  assert.ok(await bruno.isVisible("#signin"));
});
await test("frecce, webcam nell'angolo, audio e finestrella dal browser", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  await anna.evaluate(() => (window.tone = true));
  await anna.click("#tab-cast");
  await anna.click("#tshare");
  await waitPicture(bruno);

  // Bruno disegna una freccia: la vedono tutti e due, e Anna la toglie.
  const inks = (p) => p.evaluate(() => {
    const c = document.getElementById("overlay");
    return c.getContext("2d").getImageData(0, 0, c.width, c.height).data.some((v) => v);
  });
  const until = async (p, want) => {
    for (let i = 0; i < 50 && (await inks(p)) !== want; i++) await sleep(100);
    assert.equal(await inks(p), want);
  };
  assert.ok(!(await bruno.isVisible("#wipe")));
  await bruno.click("#arrow");
  const at = await bruno.locator("#screen").boundingBox();
  await bruno.mouse.move(at.x + 100, at.y + 100);
  await bruno.mouse.down();
  await bruno.mouse.move(at.x + 260, at.y + 200, { steps: 4 });
  await bruno.mouse.up();
  await until(anna, true);
  await until(bruno, true);
  if (shots) await bruno.screenshot({ path: `${shots}/freccia.png` });
  await anna.click("#undo");
  await until(anna, false);
  await until(bruno, false);

  // La webcam sta in basso a destra.
  const corner = (p) => p.evaluate(() => {
    const c = document.getElementById("screen");
    return [...c.getContext("2d").getImageData(c.width - 80, c.height - 70, 1, 1).data].join();
  });
  const plain = await corner(bruno);
  await anna.click("#face");
  await anna.waitForSelector("#face[aria-pressed=true]");
  for (let i = 0; i < 50 && (await corner(bruno)) === plain; i++) await sleep(100);
  assert.notEqual(await corner(bruno), plain, "la webcam non si vede");
  if (shots) await bruno.screenshot({ path: `${shots}/webcam-angolo.png` });
  await anna.click("#face");

  await bruno.waitForSelector("#sound:not([hidden])");
  await anna.click("#sound");
  await anna.waitForFunction(() => document.getElementById("sound").textContent === "Audio spento");

  await bruno.click("#small");
  await bruno.waitForFunction(() => document.pictureInPictureElement?.videoWidth > 100);
  await anna.click("#leave");
  await bruno.waitForSelector("#home:not([hidden])");
  await bruno.waitForFunction(() => !document.pictureInPictureElement);
  for (const p of [anna, bruno]) await p.close();
});
await test("in due senza passare dal server, anche con un ospite", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  await anna.click("#tab-chat");
  await anna.click('#talks button:has-text("Bruno Prova")');
  await anna.click("#ring");
  await bruno.click("text=ti sta chiamando: rispondi");
  await bruno.waitForSelector("#callbar:not([hidden])");
  await anna.click("#ccam");
  const face = bruno.locator('#faces .tile[aria-label="Webcam di Anna Prova"] canvas:not(.wait)');
  await face.waitFor({ timeout: 15000 });
  assert.ok(!(await bruno.isVisible("#cdirect")), "la decide chi ha chiamato");
  assert.ok(!(await bruno.isVisible("#cnear")), "parte spenta");

  const direct = (p, limit = 15000) =>
    p.waitForFunction(() => /^Collegati direttamente: \d+ ms/.test(document.getElementById("cnear").textContent), null, { timeout: limit });
  await anna.click("#cdirect");
  const t = Date.now();
  await direct(anna);
  await direct(bruno);
  console.log(`   collegati in ${Date.now() - t} ms`);
  await anna.click("#cmic");
  // Dal server non passa più nulla, e Anna si muove e si sente lo stesso.
  const moves = async (p, sel) => {
    const at = () => p.locator(sel).evaluate((c) => c.toDataURL());
    const first = await at();
    for (let i = 0; i < 50; i++) if ((await sleep(100), await at()) !== first) return;
    throw new Error(`${sel} è fermo`);
  };
  await sleep(700);
  const old = [anna.cam.out, anna.voice.out, bruno.cam.in];
  await moves(bruno, "#faces canvas");
  await bruno.waitForSelector("#cpeople .talks", { timeout: 5000 });
  await sleep(1500);
  const more = [anna.cam.out, anna.voice.out, bruno.cam.in].map((n, i) => n - old[i]);
  assert.ok(more.every((n) => n < 4), `passa ancora dal server: ${more}`);
  if (shots) await bruno.screenshot({ path: `${shots}/diretta.png` });

  // Un file più grande di quanto accetta il server (100 MB) non lo disturba.
  const big = Buffer.alloc(110 << 20, "rustrovo");
  await writeFile(`${histories}/grande.bin`, big);
  await anna.setInputFiles("#file", `${histories}/grande.bin`);
  await bruno.click("#tab-chat");
  await bruno.click('#talks button:has-text("Anna Prova")');
  const save = bruno.locator('button:has-text("Scarica grande.bin")');
  await save.waitFor({ timeout: 60000 });
  const [got] = await Promise.all([bruno.waitForEvent("download"), save.click()]);
  assert.ok(readFileSync(await got.path()).equals(big), "il file è diverso");

  // Anche lo schermo.
  await anna.click("#tab-cast");
  await anna.click("#tshare");
  await waitPicture(bruno);
  await bruno.waitForFunction(() => /diretto/.test(document.getElementById("stats").textContent), null, { timeout: 15000 });
  await sleep(500);
  const seen = bruno.screen;
  await moves(bruno, "#screen");
  await sleep(1000);
  assert.ok(bruno.screen - seen < 4, `lo schermo passa ancora dal server: ${bruno.screen - seen}`);
  if (shots) await bruno.screenshot({ path: `${shots}/diretta-schermo.png` });

  // Spenta: si torna dal server, e lo schermo non si ferma.
  await anna.evaluate(() => document.getElementById("cdirect").click());
  await bruno.waitForFunction(() => !/diretto/.test(document.getElementById("stats").textContent), null, { timeout: 15000 });
  await moves(bruno, "#screen");
  for (let i = 0; i < 100 && bruno.screen <= seen + 4; i++) await sleep(100);
  assert.ok(bruno.screen > seen + 4, "lo schermo non torna dal server");
  await anna.click("#leave");
  await anna.click("#hangup");
  await bruno.click("#hangup");

  // Con un ospite: la accende chi crea la room, e l'ospite lo vede scritto.
  await anna.click("#tab-chat");
  await anna.click("#newgroup");
  await anna.fill("#gtopic", "Diretta");
  await anna.check("#gdoor");
  await anna.check("#gdirect");
  await anna.click('#members button:has-text("Bruno Prova")');
  if (shots) await anna.screenshot({ path: `${shots}/room-diretta.png` });
  await anna.click("#group >> text=Salva");
  await anna.context().grantPermissions(["clipboard-read", "clipboard-write", "microphone", "camera"]);
  await anna.click("#chead >> text=Copia link");
  const link = await anna.evaluate(() => navigator.clipboard.readText());
  await anna.click("#ring");
  await anna.waitForSelector("#callbar:not([hidden])");
  const guest = await open(link);
  await guest.fill("#gname", "Gina");
  await guest.click("text=Chiedi di entrare");
  await direct(guest);
  assert.match(await guest.textContent("#cnear"), /Vi mostrate l'indirizzo di rete/);
  // Entra un terzo: si torna dal server.
  await bruno.click("#tab-chat");
  await bruno.click('#talks button:has-text("Diretta")');
  await bruno.click("#ring");
  await guest.waitForSelector("#cnear", { state: "hidden", timeout: 10000 });
  await bruno.click("#hangup");
  await direct(guest);
  for (const p of [guest, bruno, anna]) await p.close();
});

// Con l'app vera, se c'è: `cargo build --release --example coppia`.
if (existsSync(`${bin}/coppia`)) await test("in due con l'app, senza passare dal server", async () => {
  // Un server a parte: l'app crea da sola il codice di Anna.
  run("relay", [], { LISTEN: `127.0.0.1:${tport + 50}`, ...oidc });
  await sleep(500);
  const bruno = await member("bruno", loud, `http://localhost:${tport + 50}`);
  const app = spawn(`${bin}/coppia`, ["chiama", `http://127.0.0.1:${tport + 50}`, "60"], { env: { ...process.env, PROJ_HOME: `${histories}/app` } });
  children.push(app);
  let said = "";
  for (const o of [app.stdout, app.stderr]) o.on("data", (b) => (said += b));
  const says = async (what) => {
    for (let i = 0; i < 300 && !said.includes(what); i++) await sleep(100);
    assert.ok(said.includes(what), `mai: ${what}. L'app dice: ${said}`);
  };
  await bruno.click('#calls button:has-text("Entra: Prova")');
  await bruno.waitForFunction(() => /^Collegati direttamente/.test(document.getElementById("cnear").textContent), null, { timeout: 15000 });
  await bruno.waitForSelector('#faces .tile[aria-label="Webcam di Anna Prova"] canvas:not(.wait)', { timeout: 15000 });
  await waitPicture(bruno);
  await bruno.waitForFunction(() => /diretto/.test(document.getElementById("stats").textContent), null, { timeout: 20000 });
  await sleep(1000);
  const seen = [bruno.screen, bruno.cam.in];
  await sleep(1500);
  assert.ok(bruno.screen - seen[0] < 4 && bruno.cam.in - seen[1] < 4, "passa ancora dal server");
  if (shots) await bruno.screenshot({ path: `${shots}/diretta-app.png` });
  await bruno.click("#leave");
  await bruno.click("#tab-chat");
  await bruno.click('#talks button:has-text("Anna Prova")');
  await bruno.locator(`button:has-text("Scarica dall'app.bin")`).waitFor({ timeout: 30000 });
  await writeFile(`${histories}/dal-browser.bin`, Buffer.alloc(20 << 20, 5));
  await bruno.setInputFiles("#file", `${histories}/dal-browser.bin`);
  await says(`ricevuto un file di ${20 << 20} byte`);
  console.log(`   ${said.trim().replaceAll("\n", "\n   ")}`);
  await bruno.close();
});

await test("risposte sotto un messaggio, attività, cartelle, salvati e bozze", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  const open = async (p, name) => {
    await p.click("#tab-chat");
    await p.click(`#talks button:has-text("${name}")`);
  };
  await open(anna, "Bruno Prova");
  await open(bruno, "Anna Prova");
  const say = async (p, t) => {
    await p.fill("#msg", t);
    await p.press("#msg", "Enter");
  };
  const about = async (p, t, name) => {
    await p.hover(`#log li.m:has-text("${t}")`);
    await p.click(`#log li.m:has-text("${t}") .dots`);
    await p.click(`#log .chips >> text="${name}"`);
  };
  await say(anna, "Che colore usiamo?");
  await about(bruno, "Che colore usiamo?", "Rispondi qui sotto");
  await say(bruno, "Il blu");
  await bruno.click('#chead [aria-label="Torna ai messaggi"]');
  await say(bruno, "Pagina finita");
  await anna.waitForSelector('#log li.m:has-text("Pagina finita")');
  assert.equal(await anna.locator('#log li.m:has-text("Il blu")').count(), 0, "resta sotto il suo messaggio");
  await anna.click("#log >> text=/1 risposta, ultima/");
  await anna.waitForSelector('#log li.m:has-text("Il blu")');
  await say(anna, "Meglio scuro");
  if (shots) await anna.screenshot({ path: `${shots}/sotto.png` });
  await bruno.click("#log >> text=/Anna Prova sotto «Che colore usiamo\\?»: Meglio scuro/");
  await bruno.waitForSelector('#log li.m:has-text("Il blu")');
  // Quello che si scrive qui sotto non finisce nella bozza degli altri messaggi.
  await bruno.fill("#msg", "bozza sotto");
  await bruno.click('#chead [aria-label="Torna ai messaggi"]');
  assert.equal(await bruno.inputValue("#msg"), "");
  await anna.click('#chead [aria-label="Torna ai messaggi"]');

  await anna.click("#showtask");
  await anna.fill("#twhat", "Mandare il preventivo");
  await anna.selectOption("#twho", { label: "Bruno Prova" });
  await anna.fill("#tdue", "2020-01-31");
  if (shots) await anna.screenshot({ path: `${shots}/attivita-nuova.png` });
  await anna.click("#task >> text=Aggiungi");
  await anna.waitForSelector("#log >> text=/entro 31\\/01\\/2020 · scaduta/");
  await bruno.click('#chead [aria-label="Attività e file"]');
  await bruno.waitForSelector("#log >> text=/Per te/");
  // Il clic vale anche se arriva qualcosa mentre si tiene premuto.
  await anna.click('#chead [aria-label="Torna ai messaggi"]');
  await bruno.hover("#log >> text=Mandare il preventivo");
  await bruno.mouse.down();
  await say(anna, "Guarda qui");
  await bruno.waitForTimeout(700);
  await bruno.mouse.up();
  await anna.click('#chead [aria-label="Attività e file"]');
  await anna.waitForSelector("#log >> text=/fatta, segnata da Bruno Prova/");
  if (shots) await anna.screenshot({ path: `${shots}/attivita.png` });
  await anna.click('#chead >> text="File"');
  await anna.waitForSelector("#log >> text=Nessun file.");
  await anna.click('#chead [aria-label="Torna ai messaggi"]');

  await about(anna, "Pagina finita", "Salva");
  await anna.click('#chead [aria-label="Altro"]');
  await anna.click("#chead >> text=Nuova cartella");
  await anna.fill("#fname", "Clienti");
  await anna.click("#newfolder >> text=Crea");
  await anna.click('#filters >> text="Clienti"');
  await anna.waitForFunction(() => document.querySelectorAll("#talks li").length === 1);
  await anna.fill("#msg", "da finire");
  await sleep(1000);
  await anna.reload();
  await anna.waitForSelector("#inside:not([hidden])", { state: "attached" });
  await open(anna, "Bruno Prova");
  assert.equal(await anna.inputValue("#msg"), "da finire");
  await anna.click('#filters >> text="Salvati"');
  if (shots) await anna.screenshot({ path: `${shots}/salvati.png` });
  await anna.click('#talks button:has-text("Pagina finita")');
  await anna.waitForSelector('#log li.m:has-text("Pagina finita"):has-text("salvato")');
  await anna.close();
  await bruno.close();
});

await test("messaggi programmati, promemoria e vocali", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  for (const [p, name] of [[anna, "Bruno Prova"], [bruno, "Anna Prova"]]) {
    await p.click("#tab-chat");
    await p.click(`#talks button:has-text("${name}")`);
  }
  await anna.fill("#msg", "Buongiorno in ritardo");
  await anna.click("#showlater");
  if (shots) await anna.screenshot({ path: `${shots}/piu-tardi.png` });
  await anna.click("#times >> text=Domani alle 9");
  await anna.waitForSelector("#planned >> text=/domani alle .*Buongiorno in ritardo/");
  assert.equal(await anna.inputValue("#msg"), "");
  assert.ok(!/in ritardo/.test(await bruno.textContent("#log")));
  await anna.click("#planned >> text=Annulla");
  await anna.waitForFunction(() => !document.getElementById("planned").textContent);

  await anna.fill("#msg", "da ricordare");
  await anna.press("#msg", "Enter");
  await anna.hover('#log li:has-text("da ricordare")');
  await anna.click('#log li:has-text("da ricordare") .dots');
  await anna.click("#log >> text=Ricordamelo");
  await anna.click("#log >> text=Tra un'ora");
  await anna.click('#talks button:has-text("Note per me")');
  await anna.waitForSelector("#planned >> text=/Tu: da ricordare/");
  assert.ok(!(await anna.isVisible("#ring")), "non ci si chiama da soli");
  if (shots) await anna.screenshot({ path: `${shots}/note.png` });

  await anna.click('#talks button:has-text("Bruno Prova")');
  await anna.click("#showmemo");
  await anna.waitForFunction(() => /0:02/.test(document.getElementById("lasting").textContent));
  await anna.click("#sendmemo");
  await bruno.click("text=/Ascolta vocale, 0:0[1-4]/");
  await bruno.waitForSelector("text=/Ferma vocale/");
  if (shots) await bruno.screenshot({ path: `${shots}/vocale.png` });
  // Finito, torna com'era: vuol dire che il file si è sentito davvero.
  await bruno.waitForSelector("text=/Ascolta vocale/", { timeout: 10000 });
  assert.equal(await bruno.textContent("#cstate"), "");
  await anna.close();
  await bruno.close();
});

await test("chat, file, chiamata e ospite di una riunione", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  const talk = (p, name) => p.click(`#talks button:has-text("${name}")`);
  const says = (p, re) => p.waitForFunction((re) => new RegExp(re).test(document.getElementById("log").textContent), re);
  const write = async (p, t) => {
    await p.fill("#msg", t);
    await p.press("#msg", "Enter");
  };
  await anna.click("#tab-chat");
  await talk(anna, "Bruno Prova");
  await write(anna, "Ciao <b>Bruno</b>");
  await bruno.waitForSelector("#tab-chat b");
  await bruno.click("#tab-chat");
  await talk(bruno, "Anna Prova");
  await says(bruno, "Ciao <b>Bruno");
  await says(anna, "letto");
  await anna.setInputFiles("#file", { name: "nota.txt", mimeType: "text/plain", buffer: Buffer.from("contenuto") });
  const [file] = await Promise.all([bruno.waitForEvent("download"), bruno.click("text=Scarica nota.txt")]);
  assert.equal(readFileSync(await file.path(), "utf8"), "contenuto");
  if (shots) await bruno.screenshot({ path: `${shots}/chat.png`, fullPage: true });

  // Risposta, reazione, correzione, sondaggio, eliminazione.
  const act = async (p, text, what) => {
    await p.hover(`#log li:has-text("${text}")`);
    await p.click(`#log li:has-text("${text}") .dots`);
    await p.click(`#log li:has-text("${text}") .chips >> text="${what}"`);
  };
  await act(bruno, "Ciao", "Rispondi");
  await write(bruno, "Eccomi @Anna Prova");
  await anna.waitForSelector("#log li.called .quote");
  await act(anna, "Eccomi", "👍");
  await says(bruno, "👍 1");
  await says(anna, "👍 1");
  await act(bruno, "Eccomi", "Correggi");
  await write(bruno, "Arrivo");
  await says(anna, "corretto.*Arrivo|Arrivo");
  await anna.click("#showpoll");
  await anna.fill("#question", "Pranzo?");
  await anna.fill("#options", "Pizza\nRiso");
  await anna.click("text=Manda sondaggio");
  await bruno.click("text=Pizza (0)");
  await anna.waitForSelector("text=Pizza (1)");
  await write(anna, "da togliere");
  await act(anna, "da togliere", "Elimina per tutti");
  await anna.click("text=Sì, elimina");
  await says(bruno, "Messaggio eliminato");
  await says(anna, "Messaggio eliminato");

  // Cifrata: basta che lo scelga uno. Prima ognuno crea il suo codice.
  for (const p of [anna, bruno]) {
    await p.click("#tab-settings");
    await p.click("#topics >> text=Privacy");
    await p.click("text=Crea il mio codice");
    await p.waitForSelector("#topic code");
    await p.click("#tab-chat");
  }
  await anna.click('#chead [aria-label="Altro"]');
  await anna.click("text=Conserva sul server");
  await anna.click("text=Cifra questa conversazione");
  await bruno.waitForSelector('#chead >> text="Cifrata"');
  await write(anna, "segretissimo");
  await says(bruno, "segretissimo");
  await anna.setInputFiles("#file", { name: "chiusa.txt", mimeType: "text/plain", buffer: Buffer.from("nascosto") });
  const [shut] = await Promise.all([bruno.waitForEvent("download"), bruno.click("text=Scarica chiusa.txt")]);
  assert.equal(readFileSync(await shut.path(), "utf8"), "nascosto");
  await sleep(1500);
  const inside = readdirSync(histories, { recursive: true, withFileTypes: true }).filter((f) => f.isFile());
  assert.ok(inside.length > 0, "la cronologia non viene conservata");
  for (const f of inside) {
    const b = readFileSync(`${f.parentPath}/${f.name}`);
    assert.ok(!b.includes("segretissimo") && !b.includes("nascosto"), "il server vede il testo cifrato");
  }
  if (shots) await anna.screenshot({ path: `${shots}/cifrata.png` });

  // Un altro browser: la cronologia arriva, e si legge solo col codice.
  await bruno.click("#tab-settings");
  const key = await bruno.textContent("#topic code");
  const other = await member("bruno");
  await other.click("#tab-chat");
  await talk(other, "Anna Prova");
  await says(other, "Messaggio cifrato");
  assert.ok(!/segretissimo/.test(await other.textContent("#log")));
  await other.click("#tab-settings");
  await other.click("#topics >> text=Privacy");
  await other.fill("#s-code", key);
  await other.click("text=Usa questo codice");
  await other.click("#tab-chat");
  await says(other, "segretissimo");
  // Ctrl+K: un messaggio si ritrova scrivendone un pezzo.
  await other.click("#tab-team");
  await other.keyboard.press("Control+k");
  await other.fill("#where", "segretis");
  await other.waitForSelector("#places >> text=segretissimo");
  if (shots) await other.screenshot({ path: `${shots}/cerca.png` });
  await other.keyboard.press("Enter");
  await says(other, "segretissimo");
  // Da telefono: le stesse sezioni in basso, un pannello alla volta.
  await other.setViewportSize({ width: 390, height: 844 });
  if (shots) await other.screenshot({ path: `${shots}/chat-telefono.png` });
  await other.click('#chead [aria-label="Indietro"]');
  assert.ok(await other.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  if (shots) await other.screenshot({ path: `${shots}/elenco-telefono.png` });
  await other.close();
  await bruno.click("#tab-chat");

  // La chiamata squilla, e la voce passa solo quando uno la apre.
  await anna.click("#ring");
  await anna.waitForSelector("#callbar:not([hidden])");
  await bruno.click("#tab-team");
  await bruno.click("text=ti sta chiamando: rispondi");
  await anna.waitForFunction(() => /Bruno/.test(document.getElementById("cpeople").textContent));
  assert.deepEqual([anna.voice.out, bruno.voice.out], [0, 0]);
  await bruno.click("#cmic");
  for (let i = 0; i < 40 && !anna.voice.in; i++) await sleep(100);
  assert.ok(anna.voice.in > 0, "la voce non arriva");
  if (shots) await anna.screenshot({ path: `${shots}/chiamata.png` });
  await bruno.click("#hand");
  await anna.waitForFunction(() => /✋ Bruno/.test(document.getElementById("cpeople").textContent));
  await bruno.click("#hangup");
  await anna.click("#hangup");

  await anna.click("#tab-calendar");
  await anna.click("#newmeeting");
  await anna.fill("#mtitle", "Punto");
  await anna.selectOption("#mevery", { label: "Ogni settimana" });
  await anna.check("#mlink");
  await anna.context().grantPermissions(["clipboard-read", "clipboard-write", "microphone"]);
  await anna.click("text=Crea riunione");
  await anna.click("#meetings >> text=Copia link");
  if (shots) await anna.screenshot({ path: `${shots}/calendario.png` });
  const link = new URL(await anna.evaluate(() => navigator.clipboard.readText())).hash;
  const guest = await open(`${tbase}/${link}`);
  await guest.fill("#gname", "Carla");
  await guest.click("text=Entra nella riunione");
  await guest.waitForFunction(() => /non è ancora iniziata/.test(document.getElementById("gstate").textContent));
  if (shots) await guest.screenshot({ path: `${shots}/ospite-attesa.png` });
  await anna.click("text=Inizia o entra");
  await guest.waitForSelector("#callbar:not([hidden])", { timeout: 15000 });
  await anna.waitForFunction(() => /Carla \(ospite\)/.test(document.getElementById("cpeople").textContent));
  assert.ok(!(await guest.isVisible("#staff")) && !(await guest.isVisible("#rail")), "un ospite non vede la chat del team");
  if (shots) await guest.screenshot({ path: `${shots}/ospite.png` });
  await anna.click("#tab-cast");
  await anna.click("#tshare");
  await waitPicture(guest);
  await guest.close();
  await anna.click("#leave");
  await anna.click("#hangup");
  await anna.click("#tab-team");
  await anna.click("#signout");
  assert.equal(await anna.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith("chat")).length), 0);
});
await test("una room col suo link, e un ospite alla porta", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  await anna.click("#tab-chat");
  await anna.click("#newgroup");
  await anna.fill("#gtopic", "Lancio");
  await anna.check("#gdoor");
  await anna.click("#group >> text=Salva");
  await anna.context().grantPermissions(["clipboard-read", "clipboard-write", "microphone"]);
  // Appena creata si apre da sola.
  await anna.click("#chead >> text=Copia link");
  const link = await anna.evaluate(() => navigator.clipboard.readText());
  assert.match(link, /#room=[a-z]{3}-[a-z]{4}-[a-z]{3}$/);
  // Chi ha già fatto l'accesso entra tra i membri.
  await bruno.goto("about:blank");
  await bruno.goto(link);
  await bruno.waitForSelector('#chead:has-text("Lancio")');
  assert.match(await bruno.textContent("#chead"), /2 persone/);
  const guest = await open(link);
  assert.match(await guest.textContent("#guest"), /Ho un account/);
  await guest.fill("#gname", "Gina");
  await guest.click("text=Chiedi di entrare");
  await guest.waitForFunction(() => /qualcuno di Lancio/.test(document.getElementById("gstate").textContent));
  if (shots) await guest.screenshot({ path: `${shots}/room-attesa.png` });
  await anna.waitForSelector("text=Gina (ospite) vuole entrare in Lancio");
  if (shots) await anna.screenshot({ path: `${shots}/room-bussa.png` });
  await bruno.click("text=Fai entrare");
  await guest.waitForSelector("#callbar:not([hidden])", { timeout: 15000 });
  assert.ok(!(await guest.isVisible("#rail")) && !(await anna.isVisible("#knocks")));
  await anna.click("#ring");
  await anna.waitForFunction(() => /Gina \(ospite\)/.test(document.getElementById("cpeople").textContent));
  // Mandato via, la sua pagina glielo dice.
  await anna.click("text=Fai uscire Gina");
  await anna.waitForFunction(() => !/Gina/.test(document.getElementById("cpeople").textContent));
  await guest.waitForSelector("#callbar", { state: "hidden" });
  assert.match(await guest.textContent("#notice"), /fatto uscire/);
  await anna.click("#hangup");
  // Un collega entra scrivendo il codice nella ricerca, e decide se le trasmissioni si aprono da sole.
  await bruno.click("#hangup").catch(() => {});
  await bruno.click("#chead >> [aria-label=Altro]");
  await bruno.click("text=Esci dalla room");
  await bruno.click("text=Sì, esci");
  await bruno.waitForFunction(() => !/Lancio/.test(document.getElementById("talks").textContent));
  await bruno.click("#palette");
  await bruno.fill("#where", link.split("=")[1]);
  await bruno.click("text=/Entra nella room/");
  await bruno.waitForSelector('#chead:has-text("Lancio")');
  await bruno.click("#chead >> [aria-label=Altro]");
  await bruno.click("text=Apri da sole le trasmissioni");
  assert.equal(await bruno.evaluate(() => JSON.parse(localStorage.chiuse).length), 1);
  for (const p of [guest, anna, bruno]) await p.close();
});
await test("pagina installabile, avvisi a pagina chiusa, resta collegato", async () => {
  const rules = (await fetch(tbase)).headers.get("content-security-policy");
  assert.match(rules, /script-src 'self' 'wasm-unsafe-eval';/, "un testo non può diventare codice");
  // Il Chromium ridotto nega sempre le notifiche.
  const whole = await chromium.launch({ channel: "chromium" });
  const anna = await member("anna", whole);
  const ctx = anna.context();
  const manifest = await anna.evaluate(async () => (await fetch("manifest.webmanifest")).json());
  for (const i of manifest.icons) assert.equal((await ctx.request.get(`${tbase}/${i.src}`)).status(), 200);
  await ctx.grantPermissions(["notifications", "microphone"]);
  await anna.click("#tab-settings");
  await anna.click("#topics >> text=Messaggi e avvisi");
  await anna.click("text=Notifiche del browser");
  // Qui il servizio del browser non c'è: la pagina lo dice, e suona da sola.
  await anna.waitForSelector("text=/Arrivano (solo a pagina aperta|anche a pagina chiusa)/", { timeout: 30000 });
  await anna.click("text=Solo chi scrive");
  assert.equal(await anna.evaluate(() => JSON.parse(localStorage.aspetto).show), "who");
  if (shots) await anna.screenshot({ path: `${shots}/avvisi.png` });

  // L'avviso arriva al browser come se lo mandasse il servizio.
  const cdp = await ctx.newCDPSession(anna);
  const found = new Promise((ok) => cdp.on("ServiceWorker.workerRegistrationUpdated", (e) => e.registrations[0] && ok(e.registrations[0])));
  await cdp.send("ServiceWorker.enable");
  const { registrationId } = await found;
  const page = await ctx.newPage();
  await page.goto("about:blank");
  await anna.close();
  const cdp2 = await ctx.newCDPSession(page);
  await cdp2.send("ServiceWorker.enable");
  const data = JSON.stringify({ title: "Bruno Prova", text: "Nuovo messaggio", with: "g1" });
  await cdp2.send("ServiceWorker.deliverPushMessage", { origin: tbase, registrationId, data });
  await sleep(500);
  await page.goto(`${tbase}/sw.js`);
  const shown = await page.evaluate(async () => {
    const r = await navigator.serviceWorker.getRegistration("/");
    return (await r.getNotifications()).map((n) => [n.title, n.body, n.data.chat]);
  });
  assert.deepEqual(shown, [["Bruno Prova", "Nuovo messaggio", "g1"]]);

  // Senza chiederlo, chiudendo la scheda si esce; chiedendolo no.
  await page.goto(tbase);
  await page.waitForSelector("#signin:not([hidden])");
  await page.check("#stay");
  await page.click("#signin");
  await page.click("#anna");
  await page.waitForSelector("#inside:not([hidden])");
  await page.close();
  const again = await ctx.newPage();
  // Il clic su un avviso apre quella conversazione.
  await again.goto(`${tbase}/#chat=`);
  await again.waitForSelector('#chead:has-text("Tutto il team")');
  await again.click("#tab-team");
  await again.click("#signout");
  await again.reload();
  await again.waitForSelector("#signin:not([hidden])");
  assert.equal(await again.evaluate(() => localStorage.refresh ?? null), null);
  await whole.close();
});
await test("la stessa persona da due browser, e uno si scollega", async () => {
  const one = await member("anna");
  const two = await member("anna");
  const bruno = await member("bruno");
  await one.click("#tab-chat");
  await one.click('#talks button:has-text("Bruno Prova")');
  await one.click("#ring");
  await bruno.click("text=ti sta chiamando: rispondi");
  assert.equal(await one.getAttribute("#chear", "aria-pressed"), "true");
  await two.click("text=/Entra anche da qui: /");
  await two.waitForSelector("#twin:not([hidden])");
  assert.equal(await two.getAttribute("#chear", "aria-pressed"), "false");
  // Un posto per ognuno, col nome del dispositivo.
  await bruno.waitForFunction(() => document.querySelectorAll("#cpeople .seat").length === 2);
  assert.match(await bruno.textContent("#cpeople"), /Anna Prova · anna-chrome/);
  if (shots) await two.screenshot({ path: `${shots}/due-dispositivi.png` });
  await two.click("#chear");
  assert.ok(!(await two.isVisible("#twin")));
  for (const p of [two, one, bruno]) await p.click("#hangup");
  await one.click("#tab-settings");
  await one.click("#topics >> text=I miei dispositivi");
  await one.waitForSelector("#topic .device >> nth=1");
  if (shots) await one.screenshot({ path: `${shots}/dispositivi.png` });
  one.on("dialog", (d) => d.accept(d.type() === "prompt" ? "Fisso di casa" : undefined));
  await one.click('.device:has-text("è questo") >> text=Cambia nome');
  await one.waitForSelector('.device:has-text("Fisso di casa")');
  await one.click('.device:has-text("collegato adesso") >> text=Scollega');
  await two.waitForSelector("#signin:not([hidden])", { state: "attached" });
  await two.click("#tab-team");
  assert.match(await two.textContent("#tstate"), /scollegato/i);
  // Ricaricare non basta per rientrare.
  await two.reload();
  await sleep(500);
  assert.ok(await two.isVisible("#signin"));
  for (const p of [one, two, bruno]) await p.close();
});

await test("sfondo sfocato, registrazione, telefono e file grandi", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  // Una persona disegnata davanti a un muro a righe.
  await anna.evaluate(() => {
    const real = MediaDevices.prototype.getUserMedia;
    MediaDevices.prototype.getUserMedia = async function (want) {
      if (!want.video) return real.call(this, want);
      const c = Object.assign(document.createElement("canvas"), { width: 640, height: 360 });
      const g = c.getContext("2d");
      const round = (color, x, y, a, b) => ((g.fillStyle = color), g.beginPath(), g.ellipse(x, y, a, b, 0, 0, 7), g.fill());
      setInterval(() => {
        for (let x = 0; x < 640; x += 10) (g.fillStyle = x % 20 ? "#eee" : "#999"), g.fillRect(x, 0, 10, 360);
        round("#28415f", 320, 375, 165, 137);
        g.fillStyle = "#cd967d";
        g.fillRect(295, 200, 50, 50);
        round("#3c281e", 320, 135, 62, 75);
        round("#e1ac91", 320, 155, 52, 68);
      }, 50);
      return c.captureStream(20);
    };
  });
  await anna.click("#tab-settings");
  await anna.click("#topics >> text=Audio e webcam");
  await anna.click("text=Sfoca lo sfondo");
  await anna.selectOption('select[aria-label="Microfono"]', { index: 2 });
  assert.ok(await anna.evaluate(() => JSON.parse(localStorage.scelti).mic.length > 3));
  await anna.click("#topics >> text=I miei dispositivi");
  await anna.waitForSelector("svg.qr path");
  assert.equal(await anna.evaluate(() => getComputedStyle(document.querySelector("svg.qr path")).stroke), "none");
  if (shots) await anna.screenshot({ path: `${shots}/telefono.png` });

  await anna.click("#tab-chat");
  await anna.click('#talks button:has-text("Bruno Prova")');
  await anna.click("#ring");
  await bruno.click("text=ti sta chiamando: rispondi");
  await bruno.waitForSelector("#callbar:not([hidden])");
  await anna.click("#ccam");
  await bruno.waitForSelector('#faces .tile[aria-label="Webcam di Anna Prova"] canvas:not(.wait)', { timeout: 20000 });
  const before = anna.cam.out;
  await sleep(2000);
  assert.ok(anna.cam.out - before > 12, `troppo lento: ${anna.cam.out - before} immagini in due secondi`);
  const sharp = await bruno.evaluate(() => {
    const c = document.querySelector("#faces canvas");
    const at = (x0, x1, y) => {
      const d = c.getContext("2d").getImageData(c.width * x0, c.height * y, c.width * (x1 - x0), 1).data;
      const v = d.filter((_, i) => i % 4 === 0);
      return [Math.min(...v), Math.max(...v)];
    };
    return { wall: at(0.05, 0.25, 0.2), face: at(0.47, 0.53, 0.45) };
  });
  if (shots) await bruno.screenshot({ path: `${shots}/sfocato.png` });
  assert.ok(sharp.wall[1] - sharp.wall[0] < 25, `le righe del muro si vedono: ${sharp.wall}`);
  assert.ok(sharp.face[0] > 190, `la faccia è sfocata: ${sharp.face}`);
  assert.equal(await anna.locator("#faces video").count(), 0, "anche io devo vedermi sfocato");

  // Registrando le voci, tutti lo vedono; fermando, il file si scarica.
  await anna.click("#cmic");
  await bruno.click("#crec");
  await anna.waitForSelector("text=Sta registrando: Bruno Prova");
  await sleep(2500);
  // Smettere di ascoltare non chiude il microfono.
  await anna.click("#chear");
  await sleep(300);
  const n = anna.voice.out;
  await sleep(1500);
  assert.ok(anna.voice.out > n, "il microfono si è chiuso");
  const [voices] = await Promise.all([bruno.waitForEvent("download"), bruno.click("#crec")]);
  assert.match(voices.suggestedFilename(), /^Rustrovo \d{4}-\d\d-\d\d \d\d\.\d\d\.webm$/);
  assert.ok(readFileSync(await voices.path()).length > 5000, "la registrazione è vuota");
  await anna.waitForSelector("#recording", { state: "hidden" });

  // Con uno schermo aperto si registra anche quello, e uscendo si salva da sola.
  await anna.click("#tab-cast");
  await anna.click("#tshare");
  await waitPicture(bruno);
  await bruno.click("#rec");
  await anna.waitForSelector("text=Sta registrando: Bruno Prova");
  await sleep(2500);
  const [film] = await Promise.all([bruno.waitForEvent("download"), bruno.click("#leave")]);
  assert.ok(readFileSync(await film.path()).includes("V_VP"), "manca il video");
  await anna.waitForSelector("#recording", { state: "hidden" });
  await anna.click("#leave");

  // Sopra i 20 MB, e il limite lo dice il server.
  await anna.click("#tab-chat");
  await bruno.click("#tab-chat");
  for (const p of [anna, bruno]) await p.click('#talks button:has-text("Tutto il team")');
  const heavy = join(tmpdir(), "grande.bin");
  writeFileSync(heavy, Buffer.alloc(30 << 20, 7));
  await anna.setInputFiles("#file", heavy);
  const [big] = await Promise.all([bruno.waitForEvent("download"), bruno.click("text=Scarica grande.bin", { timeout: 30000 })]);
  assert.equal(readFileSync(await big.path()).length, 30 << 20);
  writeFileSync(heavy, Buffer.alloc((100 << 20) + 1));
  await anna.setInputFiles("#file", heavy);
  await anna.waitForSelector("text=/file fino a 100 MB/");
  for (const p of [anna, bruno]) await p.click("#hangup");
  for (const p of [anna, bruno]) await p.close();
});
await test("webcam, lavagna e stanze separate", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  await anna.click("#tab-chat");
  await anna.click('#talks button:has-text("Bruno Prova")');
  await anna.click("#ring");
  await anna.waitForSelector("#callbar:not([hidden])");
  await bruno.click("text=ti sta chiamando: rispondi");
  await bruno.waitForSelector("#callbar:not([hidden])");
  await sleep(500);
  assert.deepEqual([anna.cam.out, bruno.cam.out], [0, 0], "nessuna webcam si accende da sola");
  await bruno.click("#ccam");
  const seen = anna.locator('#faces .tile[aria-label="Webcam di Bruno Prova"] canvas:not(.wait)');
  await seen.waitFor({ timeout: 15000 });
  const print = () => seen.evaluate((c) => c.getContext("2d").getImageData(0, 0, c.width, c.height).data.reduce((a, v) => (a * 31 + v) | 0, 7));
  const first = await print();
  await sleep(1200);
  assert.notEqual(await print(), first, "l'immagine non si muove");
  await anna.click("#ccam");
  await bruno.waitForSelector('#faces .tile[aria-label="Webcam di Anna Prova"] canvas:not(.wait)');
  await anna.waitForSelector("#faces video");
  if (shots) await anna.screenshot({ path: `${shots}/webcam.png` });
  await anna.click("#ccam");
  await bruno.waitForFunction(() => document.querySelectorAll("#faces .tile").length === 1);
  await sleep(300);
  const quiet = anna.cam.out;
  await sleep(700);
  assert.equal(anna.cam.out, quiet, "a webcam spenta non parte nulla");

  // Un tratto e una scritta si vedono dall'altra parte.
  const dark = (p) =>
    p.evaluate(() => {
      const c = document.getElementById("paper");
      const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
      let n = 0;
      for (let i = 0; i < d.length; i += 4) n += d[i] + d[i + 1] + d[i + 2] < 500;
      return n;
    });
  const until = async (p, f, what) => {
    for (let i = 0; i < 50; i++) {
      if (f(await dark(p))) return;
      await sleep(100);
    }
    throw new Error(what);
  };
  await bruno.click("#cboard");
  await anna.click("#cboard");
  await anna.click('#colors [aria-label="Blu"]');
  const at = await anna.locator("#paper").boundingBox();
  await anna.mouse.move(at.x + 80, at.y + 80);
  await anna.mouse.down();
  await anna.mouse.move(at.x + 300, at.y + 160, { steps: 8 });
  await anna.mouse.up();
  await until(bruno, (n) => n > 500, "il tratto non arriva");
  const line = await dark(bruno);
  await anna.click("#btext");
  await anna.mouse.click(at.x + 120, at.y + 220);
  await anna.keyboard.type("Prima bozza");
  await anna.keyboard.press("Enter");
  await until(bruno, (n) => n > line + 100, "la scritta non arriva");
  if (shots) await bruno.screenshot({ path: `${shots}/lavagna.png` });
  const [svg] = await Promise.all([anna.waitForEvent("download"), anna.click("#bsave")]);
  assert.match(readFileSync(await svg.path(), "utf8"), /<svg.*Prima bozza/s);
  await anna.click("#bundo");
  await until(bruno, (n) => n === line, "la scritta non si toglie");
  assert.ok(await bruno.isDisabled("#bundo"), "ognuno toglie solo il suo");
  await anna.click("#bclose");
  await bruno.click("#bclose");

  // Bruno finisce nella stanza 1 con la webcam spenta, poi torna.
  assert.ok(!(await bruno.isVisible("#crooms")), "divide solo chi ha cominciato");
  await anna.click("#crooms");
  if (shots) await anna.screenshot({ path: `${shots}/stanze.png` });
  await anna.click("text=Apri le stanze");
  await bruno.waitForFunction(() => /Stanza 1/.test(document.getElementById("ctopic").textContent));
  assert.equal(await bruno.getAttribute("#ccam", "aria-pressed"), "false");
  await anna.click("#crooms");
  await anna.waitForFunction(() => /Stanza 1: Bruno/.test(document.getElementById("rooms").textContent));
  await anna.click("text=Riporta tutti nella riunione");
  await bruno.waitForFunction(() => !/Stanza/.test(document.getElementById("ctopic").textContent));
  await anna.waitForFunction(() => /Bruno/.test(document.getElementById("cpeople").textContent));
  await anna.setViewportSize({ width: 390, height: 844 });
  await bruno.click("#ccam");
  await seen.waitFor({ timeout: 15000 });
  assert.ok(await anna.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  if (shots) await anna.screenshot({ path: `${shots}/chiamata-telefono.png` });
  await bruno.click("#hangup");
  await anna.waitForSelector("#faces", { state: "hidden" });
  await anna.click("#hangup");
  await anna.close();
  await bruno.close();
});

await test("faccine, sottotitoli, tasti veloci e un orario per tutti", async () => {
  const anna = await member("anna");
  const bruno = await member("bruno");
  await anna.click("#tab-calendar");
  const plan = async (title) => {
    await anna.click("#newmeeting");
    await anna.fill("#mtitle", title);
    await anna.click('#mwho >> text="Bruno Prova"');
    await anna.click("#mfind");
    await anna.waitForSelector("text=Liberi tutti:");
    return anna.locator("#mslots button").allTextContents();
  };
  const first = await plan("Con Bruno");
  assert.equal(first.length, 6, first.join());
  const morning = first.filter((t) => t.endsWith("09:00")).pop();
  await anna.click(`#mslots >> text="${morning}"`);
  assert.match(await anna.inputValue("#mwhen"), /T09:00$/);
  if (shots) await anna.screenshot({ path: `${shots}/orari.png`, fullPage: true });
  await anna.click("text=Crea riunione");
  await anna.waitForSelector('#meetings >> text="Annulla riunione"');
  const now = await plan("Un'altra");
  assert.ok(!now.includes(morning) && now.includes(morning.replace("09:00", "09:30")), now.join());
  await anna.click("#noplan");

  await anna.keyboard.press("Alt+2");
  await anna.click('#talks button:has-text("Bruno Prova")');
  await anna.click("#ring");
  await bruno.click("text=ti sta chiamando: rispondi");
  await bruno.waitForSelector("#callbar:not([hidden])");
  await anna.click("#ccam");
  await bruno.waitForSelector('#faces .tile[aria-label="Webcam di Anna Prova"] canvas:not(.wait)');
  await anna.click("#ccheer");
  await anna.click('#cheers >> text="👏"');
  await bruno.waitForSelector('#faces .cheer:text("👏")');
  await bruno.waitForSelector("#cpeople >> text=/👏 Anna/");
  await anna.waitForSelector("#cpeople >> text=Tu 👏");
  if (shots) await bruno.screenshot({ path: `${shots}/faccine.png` });
  await bruno.waitForSelector("#faces .cheer", { state: "detached" });

  // Li scrive l'app di un collega: qui basta accenderli.
  assert.ok(!(await anna.isVisible("#ccaptions")));
  const share = await bruno.evaluate(() => new Promise((done) => {
    window.team.addEventListener("message", (m) => {
      const t = typeof m.data === "string" && JSON.parse(m.data);
      if (t.t === "calls" && t.calls.length) done(t.calls[0].id);
    });
    document.getElementById("hand").click();
  }));
  const tell = (m) => bruno.evaluate((m) => window.team.send(JSON.stringify(m)), { share, ...m });
  await tell({ t: "captions", on: true });
  await anna.click("#ccaptions");
  await anna.waitForSelector("text=I sottotitoli li scrive il computer di Bruno Prova.");
  await tell({ t: "caption", who: 0, text: "Cominciamo dal preventivo" });
  await anna.waitForSelector('#subs >> text="Bruno Prova: Cominciamo dal preventivo"');
  if (shots) await anna.screenshot({ path: `${shots}/sottotitoli.png` });

  await anna.keyboard.press("Control+e");
  await bruno.waitForSelector("#faces", { state: "hidden" });
  await anna.keyboard.press("Control+Alt+h");
  await bruno.waitForSelector("#cpeople >> text=/✋ Anna/");
  await anna.keyboard.press("Control+d");
  await anna.waitForSelector('#cmic[aria-pressed="true"]');
  await anna.keyboard.press("Control+/");
  await anna.waitForSelector("text=In chiamata: microfono");
  if (shots) await anna.screenshot({ path: `${shots}/scorciatoie.png` });
  for (const p of [anna, bruno]) await p.click("#hangup");
  for (const p of [anna, bruno]) await p.close();
});

await test("organizzazione: persone e aziende", async () => {
  const bruno = await member("bruno");
  await bruno.click("#tab-settings");
  assert.equal(await bruno.locator("#topics >> text=Organizzazione").count(), 0, "solo per chi amministra");
  await bruno.close();
  const anna = await member("anna");
  await anna.click("#tab-settings");
  await anna.click("#topics >> text=Organizzazione");
  await anna.click("text=Aggiungi una persona");
  await anna.fill("#s-name", "Gino");
  await anna.fill("#s-surname", "Nuovo");
  await anna.fill("#s-email", "gino@example.com");
  if (shots) await anna.screenshot({ path: `${shots}/organizzazione.png`, fullPage: true });
  await anna.click("text=Manda l'invito");
  await anna.waitForSelector('.member:has-text("Gino Nuovo"):has-text("invito in attesa")');
  await anna.click('[aria-label="Gestisci Gino Nuovo"]');
  await anna.click("text=Fai amministratore");
  await anna.waitForSelector('.member:has-text("Gino Nuovo"):has-text("amministratore")');
  await anna.click('[aria-label="Gestisci Gino Nuovo"]');
  if (shots) await anna.screenshot({ path: `${shots}/persone.png`, fullPage: true });
  await anna.click("text=Elimina…");
  await anna.fill("#s-confirm", "Gino");
  await anna.click("#topic >> text=/^Elimina$/");
  await anna.waitForSelector("text=non è scritto allo stesso modo");
  await anna.fill("#s-confirm", "Gino Nuovo");
  await anna.click("#topic >> text=/^Elimina$/");
  await anna.waitForFunction(() => !/Gino/.test(document.getElementById("topic").textContent));
  await anna.fill("#s-company", "Filiale");
  await anna.click("text=Crea organizzazione");
  await anna.click('#topic button:text-is("Filiale")');
  await anna.click("text=Elimina Filiale…");
  await anna.fill("#s-confirm", "Filiale");
  await anna.click("#topic >> text=/^Elimina$/");
  await anna.waitForFunction(() => !/Filiale/.test(document.getElementById("topic").textContent));
  await anna.close();
});

await test("due aziende si parlano, ognuna dal suo server", async () => {
  const [one, two] = [port + 300, port + 400];
  for (const p of [one, two]) {
    const DATA = mkdtempSync(`${tmpdir()}/rustrovo-`);
    run("relay", [], { LISTEN: `127.0.0.1:${p}`, PUBLIC_URL: `http://127.0.0.1:${p}`, FEDERATION: "on", FEDERATION_PRIVATE: "on", DATA, ...oidc, OIDC_ADMIN_ROLE: "schermo" });
  }
  await sleep(500);
  const anna = await member("anna", loud, `http://localhost:${one}`);
  const dario = await member("dario", loud, `http://localhost:${two}`);
  const add = async (page, at, name) => {
    await page.click("#tab-settings");
    await page.click("#topics >> text=Altre aziende");
    await page.fill("#s-ally", `http://127.0.0.1:${at}`);
    await page.fill("#s-allyname", name);
    await page.click("#topic >> text=/^Aggiungi$/");
  };
  await add(anna, two, "Beta");
  await anna.waitForSelector("text=Non collegata");
  await add(dario, one, "Alfa");
  for (const p of [anna, dario]) await p.waitForSelector("text=/· Collegata/");
  if (shots) await anna.screenshot({ path: `${shots}/aziende.png`, fullPage: true });

  // Solo con l'indirizzo completo.
  await anna.click("#tab-chat");
  await anna.click("#faraway");
  await anna.fill("#fwho", "dario");
  await anna.click("#find button");
  await anna.waitForSelector("text=Serve l'indirizzo completo");
  await anna.fill("#fwho", `nessuno@127.0.0.1:${two}`);
  await anna.click("#find button");
  await anna.waitForFunction(() => !/completo|attimo/.test(document.getElementById("fstate").textContent));
  if (shots) await anna.screenshot({ path: `${shots}/cerca-fuori.png` });
  await anna.fill("#fwho", `dario.prova@127.0.0.1:${two}`);
  await anna.click("#find button");
  await anna.waitForSelector("#bond >> text=Non ha ancora accettato");
  await anna.fill("#msg", "Buongiorno da Alfa");
  await anna.keyboard.press("Enter");

  // Chi riceve decide, e intanto non si sa se c'è.
  await dario.click("#tab-chat");
  await dario.click('#talks >> text="Anna Prova (Alfa)"');
  await dario.waitForSelector("#log >> text=Buongiorno da Alfa");
  assert.match(await anna.textContent("#chead"), /Non collegato/);
  if (shots) await dario.screenshot({ path: `${shots}/accetta.png` });
  await dario.click("#bond >> text=Accetta");
  await anna.waitForSelector("#bond", { state: "detached" });
  await anna.waitForSelector("#chead >> text=Disponibile");
  await dario.fill("#msg", "Buongiorno a voi");
  await dario.keyboard.press("Enter");
  await anna.waitForSelector("#log >> text=Buongiorno a voi");
  if (shots) await anna.screenshot({ path: `${shots}/chat-fuori.png` });

  // Ci si chiama: chi risponde resta sul suo server, in una scheda sua.
  await anna.click("#ring");
  await anna.waitForSelector("#callbar", { state: "visible" });
  const rings = dario.locator("#calls >> text=Anna Prova (Alfa) ti sta chiamando: rispondi");
  await dario.click("#tab-team");
  await rings.waitFor();
  const opened = dario.context().waitForEvent("page");
  await rings.click();
  const far = await opened;
  await far.waitForSelector("#cpeople >> text=Anna Prova (Alfa)");
  assert.equal(new URL(far.url()).port, String(two));
  await anna.waitForSelector("#cpeople >> text=Dario Prova (Beta)");
  await dario.waitForFunction(() => !/ti sta chiamando/.test(document.getElementById("calls").textContent));
  await far.click("#cshow");
  await anna.waitForSelector("#stage", { state: "visible" });
  await anna.waitForFunction(() => document.getElementById("screen").width > 300);
  if (shots) await far.screenshot({ path: `${shots}/chiamata-fuori.png` });
  if (shots) await anna.screenshot({ path: `${shots}/chiamata-fuori-qui.png` });
  await anna.click("#hangup");
  await far.waitForSelector("text=La chiamata è finita.");
  await far.close();

  // Una room con dentro tutte e due.
  await anna.click("#tab-chat");
  await anna.click("#newgroup");
  await anna.fill("#gtopic", "Lancio");
  await anna.click('#members >> text="Dario Prova (Beta)"');
  await anna.waitForSelector("#lgdirect", { state: "hidden" });
  await anna.click("#group >> text=Salva");
  await anna.waitForSelector("#chead >> text=con Beta");
  await anna.fill("#msg", "Partiamo lunedì");
  await anna.keyboard.press("Enter");
  await dario.click("#tab-chat");
  await dario.click('#talks >> text="Lancio"');
  await dario.waitForSelector("#log >> text=Partiamo lunedì");
  await dario.waitForSelector("#chead >> text=con Alfa");
  await dario.fill("#msg", "Va bene");
  await dario.keyboard.press("Enter");
  await anna.waitForSelector("#log >> text=Va bene");
  assert.doesNotMatch(await anna.textContent("#p-chat"), /sta scrivendo/);
  if (shots) await dario.screenshot({ path: `${shots}/room-fuori-la.png` });
  await anna.click('[aria-label="Altro"]');
  await anna.waitForSelector("text=Ci sono Anna Prova, Dario Prova (Beta).");
  if (shots) await anna.screenshot({ path: `${shots}/room-fuori.png` });
  await anna.click('#talks >> text="Dario Prova (Beta)"');

  // Un'azienda interrompe: subito, per tutte e due.
  await dario.click("#tab-settings");
  await dario.click("#topics >> text=Altre aziende");
  await dario.click('[aria-label="Interrompi con Alfa"]');
  await dario.click("text=Sì, interrompi");
  await anna.waitForSelector("#bond >> text=non sono collegate");
  await anna.waitForSelector("#say", { state: "hidden" });
  for (const p of [anna, dario]) await p.close();
});
await loud.close();

if (shots) {
  const page = await open(base, { viewport: { width: 1100, height: 700 } });
  await page.screenshot({ path: `${shots}/home.png` });
}
await test("nessun errore nella console", async () => assert.deepEqual(errors, []));
await browser.close();
children.forEach((c) => c.kill("SIGKILL"));
process.exit(failed ? 1 : 0);
