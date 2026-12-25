#!/bin/bash
# Due computer con Tailscale vero, senza account: il controllo lo fa un Headscale locale.
# Serve root e docker. Uso: tailscale.sh <cartella con relay e coppia>
set -eu
bin=$(realpath "$1"); T=$(mktemp -d); chmod 755 "$T"
clean() { kill $(jobs -p) 2>/dev/null || true; docker rm -f prova-hs prova-ts1 prova-ts2; docker network rm prova-ts; rm -rf "$T"; }
trap 'clean >/dev/null 2>&1' EXIT
openssl req -x509 -newkey rsa:2048 -nodes -days 3 -keyout "$T/k.pem" -out "$T/c.pem" -subj /CN=prova-hs \
  -addext "subjectAltName=DNS:prova-hs" 2>/dev/null
chmod 644 "$T/k.pem"
cat >"$T/config.yaml" <<'C'
server_url: https://prova-hs:443
listen_addr: 0.0.0.0:443
tls_cert_path: /etc/headscale/c.pem
tls_key_path: /etc/headscale/k.pem
noise: { private_key_path: /var/lib/headscale/noise.key }
prefixes: { v4: 100.64.0.0/10, v6: "fd7a:115c:a1e0::/48" }
derp:
  server:
    { enabled: true, region_id: 999, region_code: prova, region_name: prova, stun_listen_addr: "0.0.0.0:3478",
      private_key_path: /var/lib/headscale/derp.key, automatically_add_embedded_derp_region: true }
  urls: []
database: { type: sqlite, sqlite: { path: /var/lib/headscale/db.sqlite } }
dns: { magic_dns: false, override_local_dns: false, base_domain: prova.internal }
C
docker network create prova-ts >/dev/null
docker run -d --name prova-hs --network prova-ts -v "$T:/etc/headscale:ro" headscale/headscale:v0.29.9 serve >/dev/null
for _ in $(seq 20); do docker exec prova-hs headscale users create prova >/dev/null 2>&1 && break; sleep 1; done
key=$(docker exec prova-hs headscale preauthkeys create --user 1 --reusable 2>/dev/null | tail -1)
for i in 1 2; do
  docker run -d --name prova-ts$i --network prova-ts --cap-add NET_ADMIN --device /dev/net/tun \
    -v "$T/c.pem:/c.pem:ro" -e SSL_CERT_FILE=/c.pem -e TS_USERSPACE=false -e TS_AUTHKEY="$key" \
    -e TS_EXTRA_ARGS="--login-server=https://prova-hs:443" tailscale/tailscale:stable >/dev/null
  pid[i]=$(docker inspect -f '{{.State.Pid}}' prova-ts$i)
done
for i in 1 2; do for _ in $(seq 30); do docker exec prova-ts$i tailscale ip -4 >/dev/null 2>&1 && break; sleep 1; done; done
sleep 3
gate=$(docker network inspect prova-ts -f '{{(index .IPAM.Config 0).Gateway}}')
LISTEN=$gate:7878 "$bin/relay" >/dev/null 2>&1 &
sleep 0.5
run() {
  echo "== $1"
  nsenter -t "${pid[1]}" -n "$bin/coppia" trasmetti "$gate:7878" 12 >/dev/null &
  sleep 1
  nsenter -t "${pid[2]}" -n "$bin/coppia" guarda "$gate:7878" 9 | tee "$T/out"
  grep -q "$2" "$T/out" || { echo "atteso: $2"; exit 1; }
  sleep 3
}
run "stessa rete, con Tailscale acceso" "diretto via rete locale"
for i in 1 2; do nsenter -t "${pid[i]}" -n iptables -I OUTPUT -o eth0 -p udp ! --sport 41641 -j DROP; done
run "passa solo Tailscale" "diretto via Tailscale"
