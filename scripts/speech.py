"""Confronta i modelli di trascrizione: parole sbagliate, tempo e memoria.
Uso: speech.py <eseguibile trascrivi> <cartella modelli>. Servono espeak-ng e ffmpeg."""
import re, subprocess, sys, tempfile, pathlib

TEXTS = {
    "it": ["Buongiorno a tutti, oggi parliamo del nuovo progetto e delle scadenze di questa settimana.",
           "Possiamo spostare la riunione a giovedì pomeriggio, così abbiamo il tempo di finire le prove."],
    "en": ["Good morning everyone, today we will talk about the new project and this week's deadlines.",
           "We can move the meeting to Thursday afternoon, so we have time to finish the tests."],
    "fr": ["Bonjour à tous, aujourd'hui nous parlons du nouveau projet et des délais de cette semaine."],
    "de": ["Guten Morgen zusammen, heute sprechen wir über das neue Projekt und die Termine dieser Woche."],
    "es": ["Buenos días a todos, hoy hablamos del nuevo proyecto y de los plazos de esta semana."],
}

def words(t):
    return re.findall(r"\w+", t.lower())

def wrong(a, b):
    row = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        old, row[0] = row[0], i
        for j, y in enumerate(b, 1):
            old, row[j] = row[j], min(row[j] + 1, row[j - 1] + 1, old + (x != y))
    return row[-1]

run, models = sys.argv[1:]
with tempfile.TemporaryDirectory() as d:
    clips = []
    for lang, texts in TEXTS.items():
        for i, t in enumerate(texts):
            f = f"{d}/{lang}{i}.f32"
            wav = subprocess.run(["espeak-ng", "-v", lang, "-s", "145", "--stdout", t], capture_output=True, check=True).stdout
            subprocess.run(["ffmpeg", "-v", "error", "-i", "-", "-f", "f32le", "-ac", "1", "-ar", "16000", f], input=wav, check=True)
            clips.append((lang, t, f))
    for m in sorted(pathlib.Path(models).glob("*.bin"), key=lambda p: p.stat().st_size):
        bad = total = time = mem = 0
        for _, text, f in clips:
            r = subprocess.run(["/usr/bin/env", "python3", "-c", "import resource,subprocess,sys;r=subprocess.run(sys.argv[1:]);"
                "print(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)", run, str(m), "auto", f],
                capture_output=True, text=True, check=True)
            out = r.stdout.splitlines()
            line = next(l for l in out if "\t" in l)
            kb = next(l for l in out if l.isdigit())
            t, said = line.split("\t")
            a = words(text)
            bad, total, time, mem = bad + wrong(a, words(said)), total + len(a), time + float(t), max(mem, int(kb))
        print(f"{m.name}: {100 * bad / total:.0f}% parole sbagliate, {time / len(clips):.2f} volte la durata, {mem // 1024} MB")
