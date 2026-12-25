"""Quanto costa l'agente in attesa, solo Linux. Uso: idle.py <cartella eseguibili> [secondi].
Servono proj, relay e fakeoidc. Se c'è, dbus-run-session gli dà un posto per icona e notifiche."""
import base64, hashlib, http.client, json, os, pathlib, shutil, subprocess, sys, tempfile, time, urllib.parse

run, secs = pathlib.Path(sys.argv[1]).resolve(), int(sys.argv[2]) if len(sys.argv) > 2 else 60
OIDC, RELAY, BACK = 9391, 9392, "http://127.0.0.1:1/"

def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", OIDC)
    c.request(method, path, body and urllib.parse.urlencode(body), {"Content-Type": "application/x-www-form-urlencoded"})
    r = c.getresponse()
    return r.getheader("location"), r.read()

def sign_in(home):
    proof = "x" * 64
    q = dict(client_id="app", redirect_uri=BACK, response_type="code", scope="openid", state="s", login_hint="bruno",
             code_challenge=base64.urlsafe_b64encode(hashlib.sha256(proof.encode()).digest()).decode().rstrip("="),
             code_challenge_method="S256")
    code = urllib.parse.parse_qs(urllib.parse.urlparse(ask("GET", "/authorize?" + urllib.parse.urlencode(q))[0]).query)["code"][0]
    t = json.loads(ask("POST", "/token", dict(grant_type="authorization_code", code=code, client_id="app",
                                               redirect_uri=BACK, code_verifier=proof))[1])
    server, issuer = f"http://127.0.0.1:{RELAY}", f"http://127.0.0.1:{OIDC}"
    (home / "accesso").write_text(json.dumps(dict(server=server, issuer=issuer, client_id="app", token=t["refresh_token"])))
    (home / "team.json").write_text(json.dumps(dict(server=server, issuer=issuer, client_id="app", signed_in=True, device="0" * 32)))

def agent():
    """Il processo vero, sotto dbus-run-session."""
    for p in pathlib.Path("/proc").glob("[0-9]*"):
        try:
            if (p / "exe").resolve() == run / "proj" and str(home).encode() in (p / "environ").read_bytes():
                return p
        except OSError:
            pass

def seen(p):
    s = (p / "stat").read_text().rsplit(")", 1)[1].split()
    wakes = sum(int(l.split()[1]) for t in (p / "task").glob("*/status") for l in t.read_text().splitlines() if "ctxt" in l)
    return (int(s[11]) + int(s[12])) * 1000 // os.sysconf("SC_CLK_TCK"), wakes

with tempfile.TemporaryDirectory() as d:
    home, procs = pathlib.Path(d) / "casa", []
    home.mkdir()
    env = {k: v for k, v in os.environ.items() if "proxy" not in k.lower() and k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    issuer = dict(LISTEN=f"127.0.0.1:{RELAY}", OIDC_ISSUER=f"http://127.0.0.1:{OIDC}", OIDC_CLIENT_ID="app", OIDC_WEB_CLIENT_ID="web")
    try:
        procs.append(subprocess.Popen([run / "fakeoidc", str(OIDC)], env=env, stdout=subprocess.DEVNULL))
        time.sleep(3)
        procs.append(subprocess.Popen([run / "relay"], env=env | issuer, stdout=subprocess.DEVNULL))
        time.sleep(2)
        sign_in(home)
        bus = ["dbus-run-session", "--"] if shutil.which("dbus-run-session") else []
        procs.append(subprocess.Popen([*bus, run / "proj", "--agente"], env=env | dict(PROJ_HOME=str(home), HOME=str(home)),
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True))
        time.sleep(10)
        p = agent()
        # Collegato davvero, altrimenti si misura un agente che non fa niente.
        mine = {os.readlink(f) for f in (p / "fd").iterdir()}
        rows = [l.split() for l in pathlib.Path("/proc/net/tcp").read_text().splitlines()[1:]]
        assert any(r[2].endswith(f":{RELAY:04X}") and r[3] == "01" and f"socket:[{r[9]}]" in mine for r in rows), "non è collegato"
        a = seen(p)
        time.sleep(secs)
        b = seen(p)
        mem = {l.split()[0]: int(l.split()[1]) for l in (p / "smaps_rollup").read_text().splitlines()[1:]}
        own = mem["Private_Clean:"] + mem["Private_Dirty:"]
        print(f"{secs} s: {b[0] - a[0]} ms di CPU, {max(b[1] - a[1], 0)} risvegli, {len(list((p / 'task').iterdir()))} thread, "
              f"{mem['Private_Dirty:'] / 1024:.1f} MB scritti da lui, {own / 1024:.1f} MB col programma caricato, "
              f"{mem['Rss:'] / 1024:.1f} MB residenti")
    finally:
        if len(procs) == 3:
            os.killpg(procs[2].pid, 15)
        for x in reversed(procs):
            x.terminate()
            x.wait()
