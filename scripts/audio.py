"""Confronta i codec audio sulla stessa musica sintetica: banda, CPU, rumore udibile.
Serve ffmpeg e numpy. Uso: python3 scripts/audio.py"""
import resource, subprocess, tempfile, os
import numpy as np

R, SECS = 48000, 30
rng = np.random.default_rng(1)
t = np.arange(R * SECS) / R
pcm = np.zeros((len(t), 2))
# Accordi con armoniche, melodia, percussioni.
for bar in range(SECS * 2):
    a, b = bar * R // 2, (bar + 1) * R // 2
    x = t[a:b] - t[a]
    root = 110 * 2 ** ([0, 5, 7, 3][bar // 4 % 4] / 12)
    for k, pan in ((1, 0.5), (1.26, 0.2), (1.5, 0.8), (4 * 2 ** (rng.integers(0, 12) / 12), 0.6)):
        n = sum(np.sin(2 * np.pi * root * k * h * x) / h ** 1.3 for h in range(1, 12)) * np.exp(-x * 2)
        pcm[a:b] += 0.08 * np.outer(n, [1 - pan, pan])
    hit = rng.normal(size=b - a) * np.exp(-x * (60 if bar % 2 else 25))
    pcm[a:b] += 0.12 * np.outer(hit, [0.6, 0.4])
pcm = (np.clip(pcm, -1, 1) * 32767).astype("<i2")

BARK = np.array([0, 100, 200, 300, 400, 510, 630, 770, 920, 1080, 1270, 1480, 1720, 2000, 2320, 2700, 3150,
                 3700, 4400, 5300, 6400, 7700, 9500, 12000, 15500])

def bands(x):
    n = len(x) // 1024 * 1024
    f = np.fft.rfft(x[:n].reshape(-1, 1024) * np.hanning(1024), axis=1)
    at = np.searchsorted(np.fft.rfftfreq(1024, 1 / R), BARK)
    return np.add.reduceat(np.abs(f) ** 2, at[:-1], axis=1)

def noise(out):
    """Quanto il rumore sta sotto al suono, banda per banda come le separa l'orecchio."""
    a, b = pcm.astype(float), out.astype(float)
    probe = a[R * 5:R * 6, 0]
    lag = max(range(-3000, 3001), key=lambda d: np.dot(probe, b[R * 5 + d:R * 6 + d, 0]))
    n = min(len(a), len(b) - lag) - 3000
    a, b = a[3000:n], b[3000 + lag:n + lag]
    r = []
    for c in (0, 1):
        s, e = bands(a[:, c]), bands(a[:, c] - b[:, c])
        loud = s > s.max() * 1e-7
        r.append(np.clip(10 * np.log10(s[loud] / (e[loud] + 1e-9)), -5, 60).mean())
    return np.mean(r)

def run(args, data):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    out = subprocess.run(["ffmpeg", "-v", "error", "-threads", "1", *args], input=data, stdout=subprocess.PIPE, check=True).stdout
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return out, after.ru_utime - before.ru_utime

raw = ["-f", "s16le", "-ar", str(R), "-ac", "2"]
print(f"{'codec':32} kbps  CPU%  segnale/rumore")
opus = lambda c, d, app="audio": ["-c:a", "libopus", "-compression_level", str(c), "-frame_duration", str(d), "-application", app]
for name, enc, fmt in [
    ("Opus 20 ms", opus(5, 20), "ogg"), ("Opus 20 ms, complessità 10", opus(10, 20), "ogg"),
    ("Opus 10 ms", opus(5, 10), "ogg"), ("Opus 20 ms, ritardo ridotto", opus(5, 20, "lowdelay"), "ogg"),
    ("AAC", ["-c:a", "aac"], "adts"), ("MP3", ["-c:a", "libmp3lame"], "mp3"), ("Vorbis", ["-c:a", "libvorbis"], "ogg"),
]:
    for k in (64, 96, 128, 160):
        with tempfile.TemporaryDirectory() as d:
            f = os.path.join(d, "x")
            _, cpu = run([*raw, "-i", "-", *enc, "-b:a", f"{k}k", "-f", fmt, f], pcm.tobytes())
            size = os.path.getsize(f)
            out, _ = run(["-i", f, *raw, "-"], None)
        q = noise(np.frombuffer(out, "<i2").reshape(-1, 2))
        print(f"{name:32} {size * 8 / SECS / 1000:4.0f}  {cpu / SECS * 100:4.2f}  {q:.1f} dB", flush=True)
