"""Confronta i modelli di trascrizione su voci vere: parole sbagliate, tempo e memoria.
Uso: speech.py <eseguibile trascrivi> <cartella modelli> <cartella FLEURS> [frasi per lingua]. Serve ffmpeg.
FLEURS (Google, CC-BY-4.0): per ogni lingua, data/<lingua>/dev.tsv e audio/dev.tar.gz aperto lì accanto."""
import csv, pathlib, re, subprocess, sys, tempfile, unicodedata

RUN = "import resource,subprocess,sys;subprocess.run(sys.argv[1:],check=True);print('KB',resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)"

def words(t):
    return re.findall(r"\w+", unicodedata.normalize("NFC", t.lower()))

def wrong(a, b):
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        old, row[0] = row[0], i
        for j, y in enumerate(b, 1):
            old, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, old + (x != y))
    return row[-1]

run, models, voices = sys.argv[1:4]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 60
with tempfile.TemporaryDirectory() as d:
    clips = {}
    for tsv in sorted(pathlib.Path(voices).glob("*/dev.tsv")):
        lang, seen = tsv.parent.name, set()
        for row in csv.reader(open(tsv, encoding="utf-8"), delimiter="\t", quoting=csv.QUOTE_NONE):
            # La stessa frase è letta da più persone: ne basta una.
            if row[0] in seen or len(seen) == count:
                continue
            seen.add(row[0])
            f = f"{d}/{lang}-{row[0]}.f32"
            subprocess.run(["ffmpeg", "-v", "error", "-i", tsv.parent / "dev" / row[1], "-f", "f32le", "-ac", "1", "-ar", "16000", f], check=True)
            clips.setdefault(lang, []).append((row[2], f))
    for m in sorted([*pathlib.Path(models).glob("*.bin"), *pathlib.Path(models).glob("*.gguf")], key=lambda p: p.stat().st_size):
        bad = total = time = length = mem = 0
        each = []
        for lang, c in clips.items():
            out = subprocess.run([sys.executable, "-c", RUN, run, m, "auto", *[f for _, f in c]], capture_output=True, text=True, check=True).stdout.splitlines()
            lines = [l.split("\t") for l in out if l.count("\t") == 2]
            assert len(lines) == len(c)
            mem = max(mem, *[int(l.split()[1]) for l in out if l.startswith("KB ")])
            b = sum(wrong(words(t), words(l[2])) for (t, _), l in zip(c, lines))
            n = sum(len(words(t)) for t, _ in c)
            each.append(f"{lang[:2]} {100 * b / n:.1f}%")
            bad, total = bad + b, total + n
            time, length = time + sum(float(l[0]) for l in lines), length + sum(float(l[1]) for l in lines)
        print(f"{m.name}: {100 * bad / total:.1f}% parole sbagliate ({', '.join(each)}), {time / length:.2f} volte la durata, {mem // 1024} MB", flush=True)
