# Teams (rust-screenshare relay) — operazioni Lenovo

Dominio: `https://teams.ambrasolutionsdev.it` · Relay solo WebSocket/TCP
(`DIRECT=off`, niente UDP) · nginx `:8110/:8113` → container `127.0.0.1:7878`.

## Stato al 31/12/2026 (live)

- ✅ Deploy Lenovo: `teams-relay` su, health ok, log
  `Solo WebSocket: nessuna porta UDP`, nessuna UDP `7878/7879`.
- ✅ Scopes OIDC corretti: il compose ora chiede anche
  `urn:zitadel:iam:org:project:roles` (senza, userinfo non portava `member`
  e il login cadeva in silenzio). `/team/config` live conferma gli scopes
  completi; allineato anche OpenBao `teams/app` (versione 2).
- ✅ Catena pubblica **senza toccare IIS**: IIS catch-all
  `^(.*\.)?ambrasolutionsdev\.it$` → `http://192.168.1.11:8110/{R:1}`;
  nginx ascolta anche su `8110` con `server_name teams...` e smista
  **prima** del `default_server` HotelSuite. Verifica:
  `https://teams.ambrasolutionsdev.it/health` → `ok`.
- ✅ Zitadel provisionato con client `adminacer`
  (`~/apps/msg/dashboard/.env`, `client_credentials`): progetto **Teams**
  `406402915633201154`, ruolo `member`, `authorizationRequired=true`,
  grant `member` **solo** a `mario.attrovio@gmail.com`
  (`400150604971769859`), app `teams-native` + `teams-web` (PKCE, senza
  segreto). `/team/config` restituisce issuer/client id.
- ✅ OpenBao namespace `dev`: policy `teams-app-write` su
  `secret/data/teams/app`; segreti Teams scritti in `secret/teams/app`.
  Token dedicati (768h, rinnovabili): Lenovo in
  `~/apps/teams/.openbao-token-lenovo` (600), Windows in
  `%LOCALAPPDATA%\Temp\opencode\bao-token-teams-windows.txt` (copia locale).
  Entrambi verificati: 200 su `teams/app`, 403 su `hotelsuite/app`.
  Root token **non** salvato nei progetti (file segreto temporaneo rimosso).
- ✅ Runner `lenovo-teams` su `ambra-stack`; immagine
  `ghcr.io/attrovio-bot/rust-screenshare-relay:<sha>`; workflow con
  login GHCR prima del pull (pacchetto privato).

## Non serve più

- Nessuna regola IIS dedicata `teams`: il catch-all esistente basta.
- Nessun PAT Zitadel da incollare: per rigenerare usa `deploy/teams/zitadel-provision.sh`
  con `adminacer` (client_credentials) invece del PAT.

## Verifiche rapide

```bash
curl -s https://teams.ambrasolutionsdev.it/health            # ok
curl -s https://teams.ambrasolutionsdev.it/team/config       # JSON con issuer/client_id
curl -s -H 'Host: teams.ambrasolutionsdev.it' http://127.0.0.1:8110/health
curl -s http://127.0.0.1:7878/metrics | head -3               # interno (pubblico: /metrics 404)
docker logs teams-relay --tail 5                              # "Solo WebSocket: nessuna porta UDP"
ss -lunp | grep -E '7878|7879' || echo "nessuna UDP: DIRECT=off ok"
```

## Segreti (OpenBao)

- Namespace `dev`, mount `secret`, path `teams/app`.
- Lenovo: `OPENBAO_TOKEN=$(cat ~/apps/teams/.openbao-token-lenovo) bash ~/apps/teams/scripts/apply-secrets.sh`
- Windows: token in `%LOCALAPPDATA%\Temp\opencode\bao-token-teams-windows.txt`,
  API `https://vault.ambrasolutionsdev.it`, header `X-Vault-Namespace: dev`.
