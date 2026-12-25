#!/bin/sh
# Accende uno Zitadel vero con docker compose, ci accede da app e browser, poi lo cancella.
# Serve: docker, node con playwright, e il relay compilato (primo argomento, di base target/release/relay).
set -eu
cd "$(dirname "$0")/../.."
relay=${1:-target/release/relay}
OUT=$(mktemp -d); chmod 777 "$OUT"; export OUT
MASTERKEY=$(openssl rand -hex 16); PG=$(openssl rand -hex 16); ADMIN="Aa1!$(openssl rand -hex 10)"
export MASTERKEY PG ADMIN
dc() { docker compose -p prova-zitadel -f tests/zitadel/compose.yml "$@"; }
trap 'dc down -v >/dev/null 2>&1; rm -rf "$OUT"' EXIT
dc up -d --quiet-pull
i=0
# "ready" arriva un attimo prima delle API: si chiede direttamente a loro.
until [ -s "$OUT/pat" ] && curl -fs --noproxy '*' -H "authorization: Bearer $(cat "$OUT/pat")" \
  http://localhost:8080/management/v1/orgs/me >/dev/null; do
  i=$((i + 1)); [ $i -lt 60 ] || { dc logs --tail 40 zitadel; exit 1; }
  sleep 2
done
node tests/zitadel/prepara.mjs http://localhost:8080 "$OUT/pat" > "$OUT/env"
set -a; . "$OUT/env"; set +a
node tests/zitadel/web.mjs "$relay"
cargo test --locked --test zitadel -- --ignored
