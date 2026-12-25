// La pagina web con lo Zitadel vero. Uso: node web.mjs <binario del relay>
import { createRequire } from "node:module";
import { spawn } from "node:child_process";
import assert from "node:assert/strict";
import { accedi } from "./accedi.mjs";
const { chromium } = createRequire(import.meta.url)("playwright");

const env = {
  ...process.env,
  LISTEN: "127.0.0.1:9292",
  OIDC_ISSUER: process.env.ZITADEL_ISSUER,
  OIDC_CLIENT_ID: process.env.ZITADEL_APP,
  OIDC_WEB_CLIENT_ID: process.env.ZITADEL_WEB,
  OIDC_ROLE: "schermo",
};
const relay = spawn(process.argv[2], [], { env, stdio: "inherit" });
const browser = await chromium.launch();
try {
  await new Promise((r) => setTimeout(r, 500));
  const page = await browser.newPage();
  await page.goto("http://localhost:9292/");
  await page.click("#signin");
  await page.waitForSelector("#loginName");
  await accedi(page, "anna");
  await page.waitForSelector("#inside:not([hidden])");
  assert.match(await page.textContent("#tstate"), /Anna Prova/);
  // Ricaricando si rinnova l'accesso senza rifarlo.
  await page.reload();
  await page.waitForSelector("#inside:not([hidden])");
  console.log("web con Zitadel: ok");
} finally {
  await browser.close();
  relay.kill();
}
