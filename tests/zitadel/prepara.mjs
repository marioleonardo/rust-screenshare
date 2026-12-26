// Prepara uno Zitadel appena nato: progetto, due app, un ruolo, tre persone in due organizzazioni.
// Scrive in uscita le variabili per le prove. Uso: node prepara.mjs <issuer> <file del token>
import { readFileSync } from "node:fs";
import { randomBytes } from "node:crypto";

const [issuer, pat] = process.argv.slice(2);
const token = readFileSync(pat, "utf8").trim();
async function api(path, body, org) {
  const headers = { authorization: `Bearer ${token}`, "content-type": "application/json" };
  if (org) headers["x-zitadel-orgid"] = org;
  const r = await fetch(issuer + path, { method: body ? "POST" : "GET", headers, body: body && JSON.stringify(body) });
  if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
  return r.json();
}

const mine = (await api("/management/v1/orgs/me")).org.id;
const other = (await api("/management/v1/orgs", { name: "Altra azienda" })).id;
const project = (await api("/management/v1/projects", { name: "Schermo", projectRoleAssertion: true })).id;
for (const roleKey of ["schermo", "admin", "owner"])
  await api(`/management/v1/projects/${project}/roles`, { roleKey, displayName: roleKey });
const grant = (await api(`/management/v1/projects/${project}/grants`, { grantedOrgId: other, roleKeys: ["schermo", "admin"] })).grantId;

const app = (name, type, redirect, dev) =>
  api(`/management/v1/projects/${project}/apps/oidc`, {
    name,
    redirectUris: [redirect],
    responseTypes: ["OIDC_RESPONSE_TYPE_CODE"],
    grantTypes: ["OIDC_GRANT_TYPE_AUTHORIZATION_CODE", "OIDC_GRANT_TYPE_REFRESH_TOKEN"],
    appType: type,
    authMethodType: "OIDC_AUTH_METHOD_TYPE_NONE",
    devMode: dev,
  });
const native = await app("Desktop", "OIDC_APP_TYPE_NATIVE", "http://127.0.0.1/callback", false);
const web = await app("Browser", "OIDC_APP_TYPE_USER_AGENT", process.env.WEB_URL ?? "http://localhost:9292/", true);

const password = `Aa1!${randomBytes(12).toString("hex")}`;
const ids = {};
for (const [who, org, role] of [["anna", mine, 1], ["bruno", mine, 1], ["carla", mine, 0], ["dario", other, 1]]) {
  const profile = { firstName: who[0].toUpperCase() + who.slice(1), lastName: "Prova" };
  const email = { email: `${who}@example.com`, isEmailVerified: true };
  const u = await api("/management/v1/users/human/_import", { userName: who, profile, email, password }, org);
  ids[who] = u.userId;
  if (role) {
    const roleKeys = who === "anna" ? ["schermo", "owner"] : ["schermo"];
    const g = { projectId: project, roleKeys, ...(org === other && { projectGrantId: grant }) };
    await api(`/management/v1/users/${u.userId}/grants`, g, org);
  }
}
// L'account di servizio con cui il server gestisce le persone, con i soli permessi che servono.
const machine = { userName: "rustrovo", name: "Rustrovo", accessTokenType: "ACCESS_TOKEN_TYPE_BEARER" };
const service = (await api("/management/v1/users/machine", machine)).userId;
const roles = (process.env.SERVICE_ROLES ?? "IAM_ORG_MANAGER IAM_USER_MANAGER").split(" ");
await api("/admin/v1/members", { userId: service, roles });
const expirationDate = new Date(Date.now() + 864e5).toISOString();
const key = (await api(`/management/v1/users/${service}/pats`, { expirationDate })).token;

const out = {
  ZITADEL_SERVICE: key,
  ZITADEL_PROJECT: project,
  ZITADEL_ANNA: ids.anna,
  ZITADEL_DARIO: ids.dario,
  ZITADEL_ISSUER: issuer,
  ZITADEL_PAT: pat,
  ZITADEL_APP: native.clientId,
  ZITADEL_WEB: web.clientId,
  ZITADEL_PASSWORD: password,
  ZITADEL_BRUNO: ids.bruno,
};
for (const [k, v] of Object.entries(out)) console.log(`${k}=${v}`);
