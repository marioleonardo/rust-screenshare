"""Quanto costa l'agente in attesa. Uso: idle.py <cartella eseguibili> [secondi] [server].
Servono proj, relay, fakeoidc e psutil. Su Linux, se c'è, dbus-run-session gli dà un posto per icona e notifiche."""
import base64, hashlib, http.client, json, os, pathlib, shutil, subprocess, sys, tempfile, time, urllib.parse
import psutil

run, secs = pathlib.Path(sys.argv[1]).resolve(), int(sys.argv[2]) if len(sys.argv) > 2 else 60
many = int(sys.argv[3]) if len(sys.argv) > 3 else 1
OIDC, RELAY, BACK = 9391, 9392, "http://127.0.0.1:1/"

def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", OIDC)
    c.request(method, path, body and urllib.parse.urlencode(body), {"Content-Type": "application/x-www-form-urlencoded"})
    r = c.getresponse()
    return r.getheader("location"), r.read()

def sign_in(home, relay):
    proof = "x" * 64
    q = dict(client_id="app", redirect_uri=BACK, response_type="code", scope="openid", state="s", login_hint="bruno",
             code_challenge=base64.urlsafe_b64encode(hashlib.sha256(proof.encode()).digest()).decode().rstrip("="),
             code_challenge_method="S256")
    code = urllib.parse.parse_qs(urllib.parse.urlparse(ask("GET", "/authorize?" + urllib.parse.urlencode(q))[0]).query)["code"][0]
    t = json.loads(ask("POST", "/token", dict(grant_type="authorization_code", code=code, client_id="app",
                                               redirect_uri=BACK, code_verifier=proof))[1])
    server, issuer = f"http://127.0.0.1:{relay}", f"http://127.0.0.1:{OIDC}"
    (home / ("accesso-" + hashlib.sha256(server.encode()).hexdigest()[:16])).write_text(json.dumps(dict(server=server, issuer=issuer, client_id="app", token=t["refresh_token"])))
    return dict(server=server, issuer=issuer, client_id="app", signed_in=True, device="0" * 32)

def tree(p):
    try:
        return [p, *p.children(recursive=True)]
    except psutil.NoSuchProcess:
        return []

def seen(p):
    t, c = p.cpu_times(), p.num_ctx_switches()
    return round((t.user + t.system) * 1000), c.voluntary + c.involuntary

with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
    home, procs = pathlib.Path(d) / "casa", []
    home.mkdir()
    env = {k: v for k, v in os.environ.items() if "proxy" not in k.lower() and k not in ("DISPLAY", "WAYLAND_DISPLAY")}
    issuer = dict(OIDC_ISSUER=f"http://127.0.0.1:{OIDC}", OIDC_CLIENT_ID="app", OIDC_WEB_CLIENT_ID="web")
    try:
        procs.append(subprocess.Popen([run / "fakeoidc", str(OIDC)], env=env, stdout=subprocess.DEVNULL))
        time.sleep(3)
        ports = [RELAY + 2 * i for i in range(many)]
        for p in ports:
            procs.append(subprocess.Popen([run / "relay"], env=env | issuer | dict(LISTEN=f"127.0.0.1:{p}"), stdout=subprocess.DEVNULL))
        time.sleep(2)
        first, *others = [sign_in(home, p) for p in ports]
        (home / "team.json").write_text(json.dumps(first | dict(others=others)))
        bus = ["dbus-run-session", "--"] if shutil.which("dbus-run-session") else []
        procs.append(subprocess.Popen([*bus, run / "proj", "--agente"], env=env | dict(PROJ_HOME=str(home), HOME=str(home)),
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        time.sleep(10)
        p = next(x for x in tree(psutil.Process(procs[-1].pid)) if x.name().startswith("proj"))
        # Collegato davvero, altrimenti si misura un agente che non fa niente.
        on = {c.raddr.port for c in p.net_connections() if c.raddr and c.status == "ESTABLISHED"}
        assert on.issuperset(ports), "non è collegato"
        a = seen(p)
        time.sleep(secs)
        b = seen(p)
        # Il Mac non dice quanta memoria è solo sua; i risvegli si contano bene solo su Linux.
        own = "" if sys.platform == "darwin" else f"{p.memory_full_info().uss / 1e6:.1f} MB propri, "
        wakes = f"{b[1] - a[1]} risvegli, " if sys.platform == "linux" else ""
        print(f"{sys.platform}, {secs} s: {b[0] - a[0]} ms di CPU, {wakes}{p.num_threads()} thread, "
              f"{own}{p.memory_info().rss / 1e6:.1f} MB residenti")
        assert b[0] - a[0] < secs * 10, "a riposo usa più dell'1% di un processore"
    finally:
        for x in reversed(procs):
            for y in reversed(tree(psutil.Process(x.pid)) if x.poll() is None else []):
                y.terminate()
            x.wait()
