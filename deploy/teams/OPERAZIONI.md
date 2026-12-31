# Teams (rust-screenshare relay) — operazioni Lenovo

Dominio: `https://teams.ambrasolutionsdev.it` · Relay solo WebSocket/TCP
(`DIRECT=off`, niente UDP) · Porta nginx `8113` → container `127.0.0.1:7878`.

## Stato al 31/12/2026

- ✅ Repo `rust-screenshare` branch `dev-lenovo-teams` pushato (compose, pipeline,
  script deploy/init-env/apply-secrets, IIS template).
- ✅ Repo `ambra-stack` (`stacks/teams/`, nginx `teams...conf`, workflow
  `teams-deploy.yml`) pushato su `main`.
- ✅ Runner `lenovo-teams` (labels `lenovo,teams`) registrato su `ambra-stack`,
  servizio systemd attivo.
- ✅ `~/apps/teams/.env` (600) creato con `PUBLISH_KEY` nuova, `PUBLIC_URL`,
  `GUESTS=on`, `FEDERATION=off`.
- ✅ nginx `:8113` installato e ricaricato.
- ⏳ Immagine: build locale in corso (GHCR: prima pubblicazione via pipeline
  `teams-deploy` in `ambra-stack`); deploy via `deploy/teams/deploy.sh`.
- ❌ **IIS da lanciare tu** (vedi sotto) — senza, il pubblico vede 404/502.
- ❌ **Zitadel PAT admin + client id**: password grant disabilitato in v4.
  Serve un PAT `IAM_OWNER` creato dalla UI (vedi sotto), poi provisioning
  automatico (progetto Teams, ruolo `member`, app native/web, unico grant a
  `mario.attrovio@gmail.com` = utente `...859`, org `400001185056096259`).
- ❌ **OpenBao policy/token `teams`**: il token HotelSuite legge solo
  `hotelsuite/app`. Serve policy dedicata in namespace `dev` (vedi sotto),
  poi `apply-secrets.sh` copia `.env` → `secret/teams/app`.

## 1) IIS (tu, su 192.168.1.42) — 1 comando

```powershell
# PowerShell come amministratore, nella cartella del repo clonato
# (o copia solo deploy\teams\iis\ su IIS):
.\deploy\teams\iis\iis-teams.ps1
iisreset   # oppure ricicla il pool del sito dal IIS Manager
```

La regola: `teams.ambrasolutionsdev.it` → `http://192.168.1.11:8113/{R:1}`
(`preserveHostHeader=true`, body 110 MB, WebSocket via ARR proxy).
Verifica: `https://teams.ambrasolutionsdev.it/health` → `ok`.

## 2) Zitadel: PAT admin (tu, una volta dalla UI)

1. Apri `https://auth.ambrasolutionsdev.it/ui/console/` con `admin@ambrasolutionsdev.it`.
2. Organizzazione di default → Utenti → `admin@ambrasolutionsdev.it` →
   **Personal Access Token** → crea (scadenza 2031). Copia il token (mostrato una volta).
3. Sul Lenovo, in un colpo solo (non stamperà mai il token):

```bash
ssh mario-lenovo-g50-70
ZITADEL_ADMIN_PAT='<incolla>' bash /tmp/teams-zitadel-provision.sh
```

Lo script (in `deploy/teams/zitadel-provision.sh`) crea progetto **Teams**,
ruolo **`member`**, app `teams-native` (`http://127.0.0.1/callback`) e
`teams-web` (`https://teams.ambrasolutionsdev.it/`), grant `member` **solo**
a `mario.attrovio@gmail.com`, e scrive `OIDC_ISSUER/CLIENT_ID/WEB_CLIENT_ID/ROLE`
in `~/apps/teams/.env`. Poi: `docker compose ... up -d relay` per applicare.

## 3) OpenBao: policy + token teams (tu, una volta dalla UI)

1. Apri `https://vault.ambrasolutionsdev.it/ui/` (login OIDC) → namespace `dev`.
2. Policies → crea **`teams`**:

```hcl
path "secret/data/teams/app" {
  capabilities = ["create", "read", "update", "delete", "list"]
}
path "secret/data/teams/*" {
  capabilities = ["list"]
}
```

3. Access → Tokens → crea token con policy `teams` (copia il valore).
4. Sul Lenovo:

```bash
OPENBAO_TOKEN='<token-teams>' bash deploy/teams/apply-secrets.sh
# verifica: GET secret/teams/app in namespace dev deve dare 200
```

Nota: in namespace `dev`, il mount si chiama `secret` e il path KV è
`teams/app` (`/v1/secret/data/teams/app`, header `X-Vault-Namespace: dev`).

## Verifiche rapide (dopo IIS)

```bash
curl -s https://teams.ambrasolutionsdev.it/health            # ok
curl -s -H 'Host: teams.ambrasolutionsdev.it' http://127.0.0.1:8113/health
curl -s http://127.0.0.1:7878/metrics | head -3               # interno (IIS 404 su /metrics)
docker logs teams-relay --tail 5                              # "Solo WebSocket: nessuna porta UDP"
ss -lunp | grep -E '7878|7879' || echo "nessuna UDP: DIRECT=off ok"
```
