// Accede come farebbe una persona nel browser. Uso: node accedi.mjs <indirizzo> <utente>
import { createRequire } from "node:module";
const { chromium } = createRequire(import.meta.url)("playwright");

export async function accedi(page, who) {
  await page.fill("#loginName", who);
  await page.click("#submit-button");
  await page.fill("#password", process.env.ZITADEL_PASSWORD);
  await page.click("#submit-button");
  // La prima volta Zitadel propone il secondo fattore.
  const skip = page.locator("button[name=skip]");
  const done = page.waitForURL((u) => !u.pathname.startsWith("/ui/login"), { timeout: 15000 });
  await Promise.race([done, skip.waitFor({ timeout: 15000 }).then(() => skip.click()).catch(() => {})]);
  await done;
}

if (process.argv[1].endsWith("accedi.mjs")) {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  try {
    await page.goto(process.argv[2]);
    await accedi(page, process.argv[3]);
  } catch (e) {
    console.error("pagina:", page.url().split("?")[0], (await page.innerText("body")).slice(0, 400));
    throw e;
  } finally {
    await browser.close();
  }
}
