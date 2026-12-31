#!/usr/bin/env bash
# deploy.sh — deploy Teams sul Lenovo (runner self-hosted lenovo,teams).
#
# Flusso: il runner ha gia fatto checkout del commit; questo script
#   1. installa docker-compose.yml (path canonico ambra-stack se symlink)
#   2. installa la conf nginx host e ricarica nginx
#   3. pull immagine GHCR del commit (IMAGE_TAG) e up -d (DIRECT=off)
#   4. verifica /health attraverso nginx :8113 e via loopback :7878
#
# Non crea segreti: ~/apps/teams/.env (600) deve esistere (da OpenBao dev/teams/app).
# In CI IMAGE_TAG e lo SHA del commit. Watchtower disabilitato (label false).
set -euo pipefail

APP_DIR="${APP_DIR:-$HOME/apps/teams}"
ENV_FILE="${ENV_FILE:-$APP_DIR/.env}"
REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
NGINX_CONF_NAME="teams.ambrasolutionsdev.it.conf"
NGINX_PORT="${NGINX_PORT:-8113}"
HOST="${HOST:-teams.ambrasolutionsdev.it}"

export IMAGE_TAG="${IMAGE_TAG:-latest}"
PULL="${PULL:-1}"

if [ ! -f "$ENV_FILE" ]; then
  echo "ERRORE: $ENV_FILE mancante. Generarlo da OpenBao dev/teams/app (vedi README in deploy/teams/)." >&2
  exit 1
fi

echo "== repo:   $REPO_DIR"
echo "== target: $APP_DIR (IMAGE_TAG=$IMAGE_TAG)"

mkdir -p "$APP_DIR/data" "$APP_DIR/logs"

# 1. Compose: se in ~/apps/teams e un symlink verso ambra-stack, aggiorna
#    il file canonico; altrimenti copia direttamente in APP_DIR.
COMPOSE_DST="$APP_DIR/docker-compose.yml"
if [ -L "$COMPOSE_DST" ]; then
  COMPOSE_DST="$(readlink -f "$COMPOSE_DST")"
  echo "== compose canonico (symlink): $COMPOSE_DST"
  mkdir -p "$(dirname "$COMPOSE_DST")"
fi
install -m 644 "$REPO_DIR/deploy/teams/docker-compose.yml" "$COMPOSE_DST"

# 2. nginx host (solo se nginx e presente su questo host).
if command -v nginx >/dev/null 2>&1; then
  sudo install -m 644 "$REPO_DIR/deploy/teams/nginx/$NGINX_CONF_NAME" "/etc/nginx/conf.d/$NGINX_CONF_NAME"
  sudo nginx -t
  sudo systemctl reload nginx
  echo "== nginx aggiornato"
fi

# 3. Pull + up (solo servizio relay; DIRECT=off nel compose).
cd "$APP_DIR"
if [ "$PULL" = "1" ]; then
  docker compose --env-file "$ENV_FILE" pull --quiet relay
fi
docker compose --env-file "$ENV_FILE" up -d --remove-orphans relay

# 4. Health check: loopback diretto e attraverso nginx (Host pubblico).
ok=0
for i in $(seq 1 40); do
  if curl -fsS --max-time 5 "http://127.0.0.1:7878/health" >/dev/null 2>&1 \
     && curl -fsS --max-time 5 -H "Host: $HOST" "http://127.0.0.1:$NGINX_PORT/health" >/dev/null 2>&1; then
    echo "OK: Teams risponde su http://127.0.0.1:7878 e via nginx :$NGINX_PORT (Host $HOST)"
    ok=1
    break
  fi
  echo "attendo Teams... ($i/40)"
  sleep 3
done

docker compose --env-file "$ENV_FILE" ps relay || true
if [ "$ok" != "1" ]; then
  echo "ERRORE: Teams non risponde" >&2
  docker logs --tail 60 teams-relay >&2 || true
  exit 1
fi

# 5. Verifica visiva: pagina web (title) via nginx.
curl -fsS --max-time 5 -H "Host: $HOST" "http://127.0.0.1:$NGINX_PORT/" 2>/dev/null | grep -qi '<title>' \
  && echo "OK: pagina web Teams presente" || echo "ATTENZIONE: / non contiene <title> (controllare a mano)"
docker image prune -f >/dev/null 2>&1 || true
