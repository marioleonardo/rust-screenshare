# Teams — deploy Lenovo (teams.ambrasolutionsdev.it)

Relay **rust-screenshare** con `DIRECT=off`: solo WebSocket/TCP su 7878, niente
UDP/STUN/QUIC/WebRTC. Tutto passa dal relay (gruppi inclusi).

## Catena

```
Browser / app desktop
  → https://teams.ambrasolutionsdev.it (IIS 192.168.1.42, TLS terminato qui)
  → http://192.168.1.11:8113   (nginx Lenovo, porta libera verificata 31/12/2026)
  → http://127.0.0.1:7878     (container teams-relay, loopback)
```

DNS wildcard `*.ambrasolutionsdev.it` già punta a `95.110.180.200`: nessun
record da aggiungere. Il relay è in HTTP plain dietro proxy (`TRUST_PROXY=true`),
TLS solo su IIS.

## File (sorgenti canoniche)

| Dove | Cosa |
|---|---|
| `marioleonardo/rust-screenshare` branch `dev-lenovo-teams` → `main` | `deploy/teams/docker-compose.yml`, `deploy/teams/deploy.sh`, `deploy/teams/init-env.sh`, `deploy/teams/apply-secrets.sh`, `deploy/teams/nginx/teams.ambrasolutionsdev.it.conf`, `deploy/teams/iis/*`, workflow `.github/workflows/deploy.yml` |
| `attrovio-bot/ambra-stack` `stacks/teams/` | copia del compose (symlink in `~/apps/teams/`) + `.env.example` |
| `attrovio-bot/ambra-stack` `nginx/conf.d/teams.ambrasolutionsdev.it.conf` | conf nginx host (symlink in `/etc/nginx/conf.d/`) |

Poiché `rust-screenshare` è pubblica e i runner self-hosted vivono solo su repo
`attrovio-bot/*`, il runner `lenovo-teams` è registrato su **`ambra-stack`** e la
pipeline di deploy sta lì (`.github/workflows/teams-deploy.yml`, trigger
workflow_dispatch + push su `stacks/teams/**`): builda l'immagine da
`rust-screenshare@dev-lenovo-teams` (GHCR `marioleonardo/rust-screenshare-relay`),
poi `deploy.sh` sul Lenovo. In alternativa: push su `rust-screenshare:main`
builda solo l'immagine GHCR (job `build` in `deploy.yml`); il deploy resta
avviato dal dispatch su `ambra-stack`.

## Pipeline (standard HotelSuite/QR)

1. `build` (ubuntu): `docker build -f deploy/Dockerfile` → push GHCR con tag = SHA
   (mai `latest` in prod).
2. `deploy` (runner `[self-hosted, lenovo, teams]`): login GHCR, poi
   `bash deploy/teams/deploy.sh` con `IMAGE_TAG=<sha>`:
   installa compose + nginx, `pull` + `up -d relay`, verifica `/health` su
   loopback e via nginx `:8113`. Watchtower **disabilitato** (label `enable=false`).

## Segreti (OpenBao)

Namespace **`dev`**, mount `secret`, path **`teams/app`** (KV v2).
Il token esistente di HotelSuite legge solo `hotelsuite/app`: serve un token
con scrittura su `teams/app` (policy dedicata). Flusso:

```bash
# una tantum sul Lenovo (dopo aver creato policy+token teams in OpenBao):
OPENBAO_TOKEN=<token-teams> bash deploy/teams/init-env.sh   # crea ~/apps/teams/.env (600)
OPENBAO_TOKEN=<token-teams> bash deploy/teams/apply-secrets.sh  # .env -> OpenBao
```

In CI il deploy **non** crea segreti: `~/apps/teams/.env` deve esistere già.

Chiavi: `PUBLISH_KEY`, `OIDC_ISSUER`, `OIDC_CLIENT_ID`, `OIDC_WEB_CLIENT_ID`,
`OIDC_ROLE`, `PUBLIC_URL=https://teams.ambrasolutionsdev.it`, `GUESTS=on`,
`FEDERATION=off` (di default; AMQP/SMTP/S3 vuoti = disattivati).

## Zitadel (solo mario.attrovio@gmail.com)

Progetto **Teams** in `https://auth.ambrasolutionsdev.it`, ruolo progetto
**`member`**, due app OIDC senza segreto (PKCE):

- Native (desktop): redirect `http://127.0.0.1/callback` → `OIDC_CLIENT_ID`
- User Agent (browser): redirect `https://teams.ambrasolutionsdev.it/` → `OIDC_WEB_CLIENT_ID`

Relay: `OIDC_ISSUER=https://auth.ambrasolutionsdev.it`, `OIDC_ROLE=member`.
L'accesso è consentito **solo** a utenti con grant del ruolo `member` nel
progetto Teams; l'unico grant esistente è quello per
`mario.attrovio@gmail.com`. Chi non lo ha viene rifiutato
(`ti manca il ruolo "member"`). Il claim ruoli Zitadel è
`urn:zitadel:iam:org:project:roles` (default del relay, nessuna variabile extra).

> Nota: il relay deve raggiungere `auth.ambrasolutionsdev.it` per discovery/JWKS.
> Dal container Lenovo funziona (hairpin via IIS); se in futuro non risolvesse,
> aggiungere `extra_hosts: auth.ambrasolutionsdev.it:192.168.1.42` al compose.

## IIS (manuale, tu su 192.168.1.42)

```powershell
# in deploy/teams/iis/ (repo rust-screenshare), come amministratore:
.\iis-teams.ps1   # backup + web.config -> C:\inetpub\wwwroot\web.config
iisreset          # oppure ricicla il pool del sito dal IIS Manager
```

La regola riscrive `teams.ambrasolutionsdev.it` → `http://192.168.1.11:8113/{R:1}`
con `preserveHostHeader=true` e body limit 110 MB. TLS: certificato IIS (il
wildcard `*.ambrasolutionsdev.it` copre anche `teams`).

## Verifiche

```bash
ssh mario-lenovo-g50-70
cd ~/apps/teams && docker compose ps relay
curl -s http://127.0.0.1:7878/health        # atteso: ok
curl -s -H 'Host: teams.ambrasolutionsdev.it' http://127.0.0.1:8113/health
curl -s https://teams.ambrasolutionsdev.it/health   # dopo IIS
ss -ltnp | grep 7878   # solo TCP 127.0.0.1:7878, niente UDP (DIRECT=off)
```

## Rollback

Il compose è pinnato per SHA: `IMAGE_TAG=<sha-precedente>` + `deploy.sh`.
Dati in volume `teams-relay-data` (non toccato dai rollback di immagine).
