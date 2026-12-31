#!/usr/bin/env bash
# init-env.sh — crea ~/apps/teams/.env una volta (dal template + OpenBao).
#
# Uso sul Lenovo (con token OpenBao con permesso su dev/teams/app):
#   OPENBAO_TOKEN=... bash deploy/teams/init-env.sh
# Il token NON viene stampato. Senza token, genera solo uno scheletro
# con PUBLISH_KEY generata localmente (da ruotare poi in OpenBao).
set -euo pipefail

APP_DIR="${APP_DIR:-$HOME/apps/teams}"
ENV_FILE="${ENV_FILE:-$APP_DIR/.env}"
OPENBAO_ADDR="${OPENBAO_ADDR:-http://127.0.0.1:8200}"
OPENBAO_NAMESPACE="${OPENBAO_NAMESPACE:-dev}"
OPENBAO_MOUNT="${OPENBAO_MOUNT:-secret}"
OPENBAO_PATH="${OPENBAO_PATH:-teams/app}"
HOST="${HOST:-teams.ambrasolutionsdev.it}"

mkdir -p "$APP_DIR/data" "$APP_DIR/logs"

if [ -f "$ENV_FILE" ]; then
  echo "ERRORE: $ENV_FILE esiste gia (non sovrascrivo). Per rigenerare: rinominarlo prima." >&2
  exit 1
fi

write_skeleton() {
  local pk="$1"
  cat > "$ENV_FILE" <<EOF
# Teams (rust-screenshare relay) — generato da deploy/teams/init-env.sh
# Sorgente segreti: OpenBao namespace dev, mount secret, path teams/app
# DIRECT=off e fissato nel compose (solo WebSocket/TCP, niente UDP).
PUBLISH_KEY=$pk
MAX_VIEWERS=5000
MAX_ROOMS=1000
OIDC_ISSUER=
OIDC_CLIENT_ID=
OIDC_WEB_CLIENT_ID=
OIDC_ROLE=
PUBLIC_URL=https://$HOST
GUESTS=on
FEDERATION=off
AMQP_URL=
SMTP_URL=
SMTP_FROM=
EOF
  chmod 600 "$ENV_FILE"
  echo "OK: scheletro scritto in $ENV_FILE (600)"
}

if [ -n "${OPENBAO_TOKEN:-}" ]; then
  echo "==> Leggo OpenBao $OPENBAO_NAMESPACE/$OPENBAO_MOUNT/$OPENBAO_PATH ..."
  CODE=$(curl -s -o "/tmp/teams-openbao.$$" -w '%{http_code}' \
    "${OPENBAO_ADDR%/}/v1/${OPENBAO_MOUNT}/data/${OPENBAO_PATH}" \
    -H "X-Vault-Token: $OPENBAO_TOKEN" -H "X-Vault-Namespace: $OPENBAO_NAMESPACE" || echo 000)
  if [ "$CODE" != "200" ]; then
    echo "ATTENZIONE: OpenBao HTTP $CODE, uso scheletro locale." >&2
    head -c 300 "/tmp/teams-openbao.$$" 2>/dev/null >&2 || true; echo >&2
    rm -f "/tmp/teams-openbao.$$"
    write_skeleton "$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' | cut -c1-48)"
    exit 0
  fi
  python3 - "/tmp/teams-openbao.$$" "$ENV_FILE" <<'PY'
import json, sys
raw = json.load(open(sys.argv[1]))
data = raw.get("data", {}).get("data", {})
keys = ["PUBLISH_KEY","MAX_VIEWERS","MAX_ROOMS","OIDC_ISSUER","OIDC_CLIENT_ID",
        "OIDC_WEB_CLIENT_ID","OIDC_ROLE","OIDC_ROLE_CLAIM","OIDC_SCOPES",
        "PUBLIC_URL","GUESTS","FEDERATION","AMQP_URL","SMTP_URL","SMTP_FROM",
        "HISTORY","HISTORY_DAYS","ENCRYPTION","S3_ENDPOINT","S3_BUCKET",
        "S3_ACCESS_KEY","S3_SECRET_KEY","S3_REGION"]
with open(sys.argv[2], "w") as fh:
    fh.write("# Teams — da OpenBao dev/secret/teams/app (generato, non committare)\n")
    for k in keys:
        if k in data and str(data[k]) != "":
            fh.write(f"{k}={data[k]}\n")
PY
  chmod 600 "$ENV_FILE"
  rm -f "/tmp/teams-openbao.$$"
  echo "OK: $ENV_FILE generato da OpenBao (600), chiavi presente: $(grep -c '^PUBLISH_KEY=.' "$ENV_FILE" || true)"
else
  echo "==> OPENBAO_TOKEN assente: scheletro locale con PUBLISH_KEY generata."
  write_skeleton "$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' | cut -c1-48)"
  echo "    Ricordati di ruotare PUBLISH_KEY e salvarla in OpenBao dev/teams/app."
fi
