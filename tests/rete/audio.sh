#!/bin/bash
# L'audio di un computer arriva all'altro? Due PulseAudio separati, un tono da una parte, si registra dall'altra.
# Uso: audio.sh <cartella con relay e coppia>
set -eu
bin=$(realpath "$1"); T=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$T"' EXIT
for c in a b; do
  mkdir -m 700 "$T/$c"
  HOME=$T/$c XDG_CONFIG_HOME=$T/$c/conf XDG_RUNTIME_DIR=$T/$c pulseaudio -n --daemonize=no --exit-idle-time=-1 --disallow-exit \
    -L "module-native-protocol-unix socket=$T/$c/s" -L "module-null-sink sink_name=casse" >/dev/null 2>&1 &
done
on() { c=$1; shift; HOME=$T/$c XDG_CONFIG_HOME=$T/$c/conf PULSE_SERVER=unix:$T/$c/s "$@"; }
for c in a b; do for _ in $(seq 50); do on $c pactl info >/dev/null 2>&1 && break; sleep 0.2; done; done
LISTEN=127.0.0.1:7979 "$bin/relay" >/dev/null 2>&1 &
sleep 0.5
AUDIO=1 on a "$bin/coppia" trasmetti 127.0.0.1:7979 13 &
sleep 1.5
on b "$bin/coppia" guarda 127.0.0.1:7979 11 &
sleep 3
python3 - "$T/tono" <<'P'
import math,struct,sys
# 880 Hz a sinistra, 1320 a destra, 6 secondi.
f=open(sys.argv[1],"wb")
for i in range(48000*6):
    f.write(struct.pack("<hh",*(int(9000*math.sin(2*math.pi*h*i/48000)) for h in (880,1320))))
P
on a paplay --raw --rate=48000 --format=s16le --channels=2 "$T/tono" &
on b timeout 5 parec -d casse.monitor --raw --rate=48000 --format=s16le --channels=2 >"$T/sentito" || true
python3 - "$T/sentito" <<'P'
import array,math,sys
v=array.array("h",open(sys.argv[1],"rb").read()); n=48000
def tone(c,hz):
    x=v[len(v)//2//2*2+c:][:2*n:2]; w=2*math.pi*hz/48000
    s=sum(a*math.sin(i*w) for i,a in enumerate(x)); k=sum(a*math.cos(i*w) for i,a in enumerate(x))
    return 2*math.hypot(s,k)/max(1,len(x))
r=[round(tone(c,h)) for c,h in ((0,880),(1,1320),(0,1320),(1,880))]
print("sinistra %d, destra %d, scambiati %d e %d"%tuple(r))
sys.exit(not (r[0]>6000 and r[1]>6000 and r[2]<500 and r[3]<500))
P
