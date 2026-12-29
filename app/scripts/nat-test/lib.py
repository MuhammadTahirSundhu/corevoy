"""Two PCs behind two routers: helpers of the cases. Runs in the test machine as a normal user with sudo."""
import json, os, shutil, socket, subprocess, sys, time
HERE = os.path.expanduser("~/nat"); RELAY = "https://203.0.113.10"
CA = HERE + "/cert/ca.der"; T0 = time.time()
def log(*a): print(f"{time.time()-T0:7.1f}", *a, flush=True)
def net(*a): return subprocess.run(["sudo", "bash", HERE + "/net.sh", *map(str, a)], check=True, capture_output=True, text=True).stdout.strip()
def relay_up(): return subprocess.run(["bash", HERE + "/relay.sh"], capture_output=True, text=True, stdin=subprocess.DEVNULL).stdout.strip()
class Err(Exception): pass
class Pc:
    def __init__(s, k, person, give_up=600):
        s.k, s.person, s.ns, s.inst, s.give_up = k, person, "pc" + k, "nat" + k.lower(), give_up
        s.dir = f"{HERE}/pc{k}"; s.sock = os.path.expanduser(f"~/.local/share/corevoy/run/{s.inst}.sock")
    def host(s):
        v = {"metrics": {"cpu_pct": 5.0, "ram_used_mib": 2000, "disk_free_mb": 500000, "on_battery": False, "cpu_c": 50.0, "gpu_pct": 7.0, "vram_used_mib": 1000},
             "facts": {"threads": 8, "cores": 4, "ram_mib": 16000, "gpu_name": "Test card", "vram_mib": 8192}, "hour": 12, "restart": False, "clock": 0}
        open(s.dir + "/host.json", "w").write(json.dumps(v))
    def start(s, fresh=True):
        if fresh: shutil.rmtree(s.dir, ignore_errors=True)
        os.makedirs(s.dir, exist_ok=True); s.host()
        s.out = open(s.dir + "/out.log", "ab")
        s.p = subprocess.Popen(["sudo", "ip", "netns", "exec", s.ns, "sudo", "-u", os.environ["USER"], "env", f"HOME={os.environ['HOME']}", f"NAT_TEST_CA={CA}",
            "RUST_LOG=" + os.environ.get("PCLOG", "info,ps_net=debug,ps_daemon=debug"), HERE + "/corevoy-service", "--instance", s.inst, "--data-dir", s.dir + "/data", "--no-discovery", "--fake-spaces",
            "--fake-host", s.dir + "/host.json", "--give-up", str(s.give_up)], stdin=subprocess.DEVNULL, stdout=s.out, stderr=s.out, start_new_session=True)
        s.until("started", lambda x: x["me"], 20, quiet=True); s.id = s.state()["me"]
    def pid(s): return subprocess.run(["pgrep", "-f", f"^{HERE}/corevoy-service --instance {s.inst} "], capture_output=True, text=True).stdout.split()
    def sig(s, n):
        for p in s.pid(): subprocess.run(["kill", f"-{n}", p])
    def call(s, m, p=None, t=170):
        c = socket.socket(socket.AF_UNIX); c.settimeout(t); c.connect(s.sock)
        r = {"id": 1, "method": m, "params": p or {}}
        c.sendall((json.dumps(r) + "\n").encode())
        for l in c.makefile("rb"):
            v = json.loads(l)
            if v.get("id") == 1:
                c.close()
                if "err" in v: raise Err(json.dumps(v["err"]))
                return v.get("ok")
    def state(s): return s.call("get_state")
    def until(s, what, f, secs=60, quiet=False, every=0.1):
        """Seconds until f(state) is true, or None."""
        a = time.time(); last = None
        while time.time() - a < secs:
            try:
                last = s.state()
                if f(last):
                    if not quiet: log(f"{s.k}: {what}: {time.time()-a:.1f} s")
                    return round(time.time() - a, 1)
            except (OSError, KeyError, IndexError, TypeError, StopIteration): pass
            time.sleep(every)
        log(f"{s.k}: NOT in {secs} s: {what}"); return None
    def pc(s, o, x=None): return next(p for p in (x or s.state())["pcs"] if p["peer"] == o.id)
    def link(s, o):
        p = s.pc(o); l = p.get("link") or {}
        return "off:" + str(p.get("why_off")) if not p["online"] else ("relay" if l.get("relay") else "direct") + ("/near" if l.get("near") else "") + f" {l.get('delay_ms')} ms" + (f" {l['mbit']:.1f} Mbit/s" if l.get("mbit") else "")
    def is_(s, o, how, secs=60):
        def f(x):
            p = s.pc(o, x); return (p["online"] and (p["link"]["relay"] if how == "relay" else not p["link"]["relay"])) if how in ("relay", "direct") else (p["online"] if how == "on" else (not p["online"] and (how == "off" or p.get("why_off") == how)))
        return s.until(f"{o.k} is {how}", f, secs)
    def public(s):
        g = s.state()["settings"]; g["relay"] = {"kind": "public"}; s.call("set_settings", {"settings": g})
    def relay(s, on=True):
        g = s.state()["settings"]; g["relay"] = {"kind": "custom", "url": RELAY} if on else {"kind": "off"}; s.call("set_settings", {"settings": g})
    def lend(s):
        p = s.state()["policy"]; p.update(enabled=True, mode="fixed", reserve_ram_mib=1000, stay_awake=False, max={"threads": 4, "ram_mib": 4000, "vram_mib": 0, "disk_mib": 20000}); s.call("set_policy", {"policy": p})
    def job(s, cmd, project=None, **k):
        p = {"name": "test", "kind": "tests", "project": project, "argv": ["bash", "-c", cmd], "interactive": False, "ports": [], "need": {"threads": 2, "ram_mib": 1000, "vram_mib": 0, "disk_mib": 100}}; p.update(k); return s.call("start_job", p)
    def j(s, id, x=None): return next(j for j in (x or s.state())["jobs"] if j["spec"]["id"] == id)
    def st(s, id, x=None): return s.j(id, x)["state"]["state"]
def pair(a, b, invite=None):
    """a invites, b joins with the link. Returns the seconds of `join`."""
    if invite is None:
        g = a.call("create_group", {"name": "Team", "personal": False})["id"]; t = time.time(); invite = a.call("invite", {"group": g}); log(f"invite took {time.time()-t:.1f} s")
        if a.state()["settings"]["relay"]["kind"] != "off" and not invite.get("everywhere"): log("NO RELAY ADDRESS IN THE LINK")
    t = time.time(); v = b.call("join", {"code_or_link": invite["link"]}); t = time.time() - t
    a.until("asked", lambda x: any(p["state"] == "compare" and p["mine_to_approve"] for p in x["pairs"]), 20, True)
    m = next(p for p in a.state()["pairs"] if p["state"] == "compare" and p["mine_to_approve"]); assert m["words"] == v["words"]
    a.call("approve_pair", {"pair": m["id"], "yes": True}); b.until("approved", lambda x: any(p["id"] == v["id"] and p["state"] == "approved" for p in x["pairs"]), 30, True)
    b.call("agree_pc", {"peer": a.id, "yes": True})
    return round(t, 2)
def two(relay=True, give_up=600, mode=()):
    stop(); net("down"); net("up", *mode); relay_up()
    log("network ready"); a, b = Pc("A", "Ann", give_up), Pc("B", "Bob", give_up); a.start(); b.start(); log("both started")
    a.call("set_profile", {"person": "Ann", "pc_name": "Ann-PC"}); b.call("set_profile", {"person": "Bob", "pc_name": "Bob-PC"})
    if relay: a.relay(); b.relay(); log("relay on")
    time.sleep(2.5); a.lend()
    return a, b
def joined(**k):
    a, b = two(**k); t = pair(a, b); log("join took", t, "s"); b.call("set_roles", {"borrow": True, "lend": b.state()["lend"]})
    b.until("A offers power", lambda x: b.pc(a, x)["online"] and b.pc(a, x)["offer"]["sharing"], 60); return a, b
def stop():
    subprocess.run(["pkill", "-CONT", "-f", f"^{HERE}/corevoy-service"]); subprocess.run(["pkill", "-f", f"^{HERE}/corevoy-service"]); subprocess.run(["sudo", "pkill", "-f", f"^{HERE}/iroh-relay"]); time.sleep(1)
