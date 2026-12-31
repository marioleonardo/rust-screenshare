#!/usr/bin/env bash
# apply-secrets.sh — copia i segreti di ~/apps/teams/.env in OpenBao.
#
# Namespace: dev (default; override OPENBAO_NAMESPACE)
# Mount KV v2: secret, path: teams/app
# Token: OPENBAO_TOKEN con permessi di scrittura su dev/teams/app (obbligatorio).
# Il payload viaggia solo via stdin; curl non stampa ne payload ne token.
#
# Uso: OPENBAO_TOKEN=... bash deploy/teams/apply-secrets.sh [ENV_FILE]
set -euo pipefail

ENV_FILE="${1:-${ENV_FILE:-$HOME/apps/teams/.env}}"
OPENBAO_ADDR="${OPENBAO_ADDR:-http://127.0.0.1:8200}"
OPENBAO_ADDR="${OPENBAO_ADDR%/}"
OPENBAO_NAMESPACE="${OPENBAO_NAMESPACE:-dev}"
OPENBAO_MOUNT="${OPENBAO_MOUNT:-secret}"
OPENBAO_PATH="${OPENBAO_PATH:-teams/app}"

if [ ! -f "$ENV_FILE" ]; then
  echo "ERRORE: $ENV_FILE mancante" >&2
  exit 1
fi
if [ -z "${OPENBAO_TOKEN:-}" ]; then
  echo "ERRORE: OPENBAO_TOKEN non impostato: nessuna scrittura su OpenBao." >&2
  echo "Fornire un token con permessi di scrittura sul namespace '$OPENBAO_NAMESPACE'." >&2
  exit 2
fi

PAYLOAD="$(python3 - "$ENV_FILE" <<'PY'
import json, sys
data = {}
with open(sys.argv[1], encoding="utf-8") as fh:
    for line in fh:
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        key = key.strip()
        if key.replace("_", "").isalnum():
            data[key] = value
print(json.dumps({"data": data}))
PY
)"

HTTP_CODE="$(printf '%s' "$PAYLOAD" | curl -sS -o "/tmp/teams-openbao-response.$$" -w '%{http_code}' \
  -X POST "${OPENBAO_ADDR}/v1/${OPENBAO_MOUNT}/data/${OPENBAO_PATH}" \
  -H "X-Vault-Token: ${OPENBAO_TOKEN}" \
  -H "X-Vault-Namespace: ${OPENBAO_NAMESPACE}" \
  -H "Content-Type: application/json" \
  --data-binary @- || true)"

if [ "$HTTP_CODE" = "200" ] || [ "$HTTP_CODE" = "204" ]; then
  echo "OK: segreti scritti in ${OPENBAO_MOUNT}/${OPENBAO_PATH} (namespace ${OPENBAO_NAMESPACE})"
  rm -f "/tmp/teams-openbao-response.$$"
  exit 0
fi

echo "ERRORE: OpenBao ha risposto HTTP ${HTTP_CODE:-000}; dettaglio (senza segreti):" >&2
head -c 400 "/tmp/teams-openbao-response.$$" 2>/dev/null >&2 || true
echo >&2
rm -f "/tmp/teams-openbao-response.$$"
exit 1
