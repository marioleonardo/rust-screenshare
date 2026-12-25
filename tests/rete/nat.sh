#!/bin/bash
# Due computer dietro due router diversi, col server in mezzo a internet. Serve root su Linux.
# Uso: nat.sh <cartella con relay e coppia>
set -eu
bin=$(realpath "$1"); T=$(mktemp -d)
# miniupnpd parla con le tabelle di una volta.
ipt=$(command -v iptables-legacy || command -v iptables)
names="wan r1 r2 casa1 casa2"
clean() {
  for n in $names; do
    ip netns pids $n 2>/dev/null | xargs -r kill 2>/dev/null || true
    ip netns del $n 2>/dev/null || true
  done
  wait 2>/dev/null || true
}
trap 'clean; rm -rf "$T"' EXIT
at() { ip netns exec "$@"; }
wire() { # ns1 if1 ip1 ns2 if2 ip2
  ip link add "$2" netns "$1" type veth peer name "$5" netns "$4"
  ip -n "$1" addr add "$3" dev "$2"; ip -n "$4" addr add "$6" dev "$5"
  ip -n "$1" link set "$2" up; ip -n "$4" link set "$5" up
}
build() {
  clean
  for n in $names; do ip netns add $n; ip -n $n link set lo up; done
  # Un ponte fa da internet. Isolato: gli indirizzi sembrano pubblici perché miniupnpd rifiuta quelli finti.
  ip -n wan link add ponte type bridge; ip -n wan addr add 11.0.0.1/24 dev ponte; ip -n wan link set ponte up
  for i in 1 2; do
    ip link add up$i netns wan type veth peer name wan netns r$i
    ip -n wan link set up$i master ponte; ip -n wan link set up$i up
    ip -n r$i addr add 11.0.0.1$i/24 dev wan; ip -n r$i link set wan up
    wire r$i lan 192.168.$i.1/24 casa$i eth 192.168.$i.10/24
    ip -n casa$i route add default via 192.168.$i.1
    at r$i sysctl -qw net.ipv4.ip_forward=1
    # Da fuori passano solo le risposte, come in un router di casa.
    at r$i $ipt -P FORWARD DROP; at r$i $ipt -A INPUT -i wan -j DROP
    at r$i $ipt -A FORWARD -i lan -j ACCEPT
    at r$i $ipt -A FORWARD -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
    at r$i $ipt -t nat -A POSTROUTING -o wan -j MASQUERADE ${nat[$i]:-}
    [ -z "${delay:-}" ] || at r$i tc qdisc add dev wan root netem delay $delay 2>/dev/null || echo "(qui i ritardi non si possono simulare)"
  done
}
run() { # titolo, esito atteso
  LISTEN=11.0.0.1:7878 at wan "$bin/relay" >/dev/null 2>&1 &
  sleep 0.5
  at casa1 "$bin/coppia" trasmetti 11.0.0.1:7878 14 >"$T/a" 2>&1 &
  sleep 1
  at casa2 "$bin/coppia" guarda 11.0.0.1:7878 11 >"$T/b" 2>&1 || true
  echo "== $1"; cat "$T/b"
  grep -q "$2" "$T/b" || { echo "atteso: $2"; cat "$T/a"; exit 1; }
  at wan curl -s 11.0.0.1:7878/metrics | grep bytes_in
}

declare -A nat=(); build; run "due router normali" "diretto via internet"
delay="20ms"; build; run "due router normali, 20 ms a tratta" "diretto via internet"; delay=
nat[1]=--random-fully; build; run "un router che cambia porta a ogni destinazione" "diretto via internet"
nat[2]=--random-fully; build; run "tutti e due così: si resta sul server" "dal server"
if command -v miniupnpd >/dev/null; then
  build
  cat >"$T/upnp.conf" <<C
ext_ifname=wan
listening_ip=lan
enable_upnp=${UPNP:-yes}
enable_pcp_pmp=${PMP:-yes}
allow 1024-65535 192.168.1.0/24 1024-65535
C
  for t in nat:PREROUTING filter:FORWARD; do
    at r1 $ipt -t ${t%:*} -N MINIUPNPD
    at r1 $ipt -t ${t%:*} -I ${t#*:} -i wan -j MINIUPNPD
  done
  at r1 $ipt -t nat -N MINIUPNPD-POSTROUTING
  at r1 miniupnpd -d -f "$T/upnp.conf" -P "$T/pid" >"$T/upnp" 2>&1 &
  sleep 1
  run "tutti e due così, ma uno apre la porta su richiesta" "diretto via internet"
fi
nat=(); build
for i in 1 2; do at r$i $ipt -I FORWARD -p udp -j DROP; at casa$i $ipt -A OUTPUT -p udp -j DROP; done
run "UDP vietato: si resta sul server" "dal server"
