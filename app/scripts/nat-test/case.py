#!/usr/bin/env python3
"""case.py NAME...   the cases of "two PCs in two homes"; `case.py list` names them. Each starts from nothing."""
import re, threading
from lib import *

LINES = "for i in $(seq 1 %d); do echo line $i; sleep 0.5; done"
def text(b, id):
    out = b.call("job_output", {"job": id}); return out if isinstance(out, str) else json.dumps(out)
def lines_ok(b, id, n):
    """The output of the counting job: complete, in order, nothing twice?"""
    got = [int(x) for x in re.findall(r"line (\d+)", text(b, id))]
    ok = got == list(range(1, n + 1)); log(f"output: {len(got)} of {n} lines, {'complete and in order' if ok else 'NOT RIGHT ' + str(got[:3]) + '..' + str(got[-3:])}"); return ok
def running(b, id, secs=300): return b.until("job runs", lambda x: b.st(id, x) in ("running", "done"), secs)
def ended(b, id, secs=300):
    t = b.until("job ended", lambda x: b.st(id, x) in ("done", "failed", "stopped"), secs); log("state", json.dumps(b.j(id)["state"])); return t
def project(b, name, files):
    d = f"{b.dir}/work/{name}"; os.makedirs(d, exist_ok=True)
    for n, mb in files.items(): open(f"{d}/{n}", "wb").write(os.urandom(int(mb * 1024 * 1024)))
    return b.call("add_project", {"path": d}), d
def out_b(): return int(net("bytes", "natB").split()[0])
class Watch(threading.Thread):
    """Writes down each change of the link and of a job while something else happens."""
    def __init__(s, b, a, id=None): super().__init__(daemon=True); s.b, s.a, s.id, s.on = b, a, id, True; s.start()
    def run(s):
        old = None
        while s.on:
            try:
                x = s.b.state(); p = s.b.pc(s.a, x); l = p.get("link") or {}
                v = ("on " + ("relay" if l.get("relay") else "direct")) if p["online"] else f"off {p.get('why_off')}"
                if s.id: j = s.b.j(s.id, x)["state"]; v += " | job " + j["state"] + " " + str(j.get("message") or j.get("detail") or j.get("text") or "")
                if v != old: log("   see:", v); old = v
            except Exception as e: pass
            time.sleep(0.2)
def copy(b, a, mb, name="big", during=None, secs=900):
    """Copies a project of random data; returns seconds, and what the router of B sent."""
    p, d = project(b, name, {"big.bin": mb, "small.bin": 0.1}); s0 = out_b(); t = time.time()
    id = b.job("sha256sum big.bin; echo line 1", p); w = Watch(b, a, id); speeds = []
    if during: during(id)
    while time.time() - t < secs:
        x = b.state(); j = b.j(id, x); m = (b.pc(a, x).get("link") or {}).get("mbit")
        if m: speeds.append(m)
        if j["state"]["state"] in ("done", "failed", "stopped"): break
        time.sleep(0.2)
    dt = time.time() - t; w.on = False; sent = (out_b() - s0) / 1048576
    h = subprocess.run(["sha256sum", d + "/big.bin"], capture_output=True, text=True).stdout.split()[0]
    log(f"copy {mb} MB: {dt:.1f} s = {mb*8.389/dt:.1f} Mbit/s, router sent {sent:.1f} MB, shown {min(speeds, default=0):.1f}..{max(speeds, default=0):.1f} Mbit/s, content {'same' if h in text(b, id) else 'DIFFERENT'}, state {json.dumps(b.j(id)['state'])}")
    return id
def hold(b, a, secs):
    """How steady the connection is."""
    off = n = 0; t = time.time()
    while time.time() - t < secs: n += 1; off += not b.pc(a)["online"]; time.sleep(0.5)
    log(f"{secs} s watched: off in {off} of {n} looks; now {b.link(a)}")

def c_invite():
    for ra, rb in ((0, 0), (1, 0), (0, 1), (1, 1)):
        a, b = two(relay=False)
        if ra: a.relay()
        if rb: b.relay()
        time.sleep(3); log(f"--- relay: A {'on' if ra else 'off'}, B {'on' if rb else 'off'}")
        g = a.call("create_group", {"name": "T", "personal": False})["id"]; i = a.call("invite", {"group": g}); log("link has", len(i["link"]), "letters")
        for w in ("link", "code"):
            t = time.time()
            try: b.call("join", {"code_or_link": i[w]}); log(w, f"joined in {time.time()-t:.1f} s")
            except Err as e: log(w, f"refused after {time.time()-t:.1f} s:", e)
def c_direct():
    a, b = joined(); b.is_(a, "direct", 30); log("B sees A:", b.link(a), "| A sees B:", a.link(b)); copy(b, a, 100); hold(b, a, 20)
def c_blocked():
    a, b = two(); net("fault", "direct"); log("join took", pair(a, b)); b.call("set_roles", {"borrow": True, "lend": b.state()["lend"]}); b.is_(a, "on"); time.sleep(5)
    log("B sees A:", b.link(a)); copy(b, a, 50); hold(b, a, 20); net("heal"); log("block taken away"); b.is_(a, "direct", 180); log(b.link(a))
def c_switch():
    a, b = joined(); b.is_(a, "direct"); id = b.job(LINES % 240); running(b, id); w = Watch(b, a, id); time.sleep(5)
    log("direct is blocked"); net("fault", "direct"); b.is_(a, "relay", 90); time.sleep(20); net("heal"); log("free again"); b.is_(a, "direct", 120); ended(b, id); lines_ok(b, id, 240); w.on = False
def udp(kind):
    a, b = two(); net("fault", kind); time.sleep(3); log("join took", pair(a, b)); b.call("set_roles", {"borrow": True, "lend": b.state()["lend"]}); b.is_(a, "on"); time.sleep(3); log("B sees A:", b.link(a))
    copy(b, a, 30); hold(b, a, 20); net("heal"); log("UDP is free again"); b.is_(a, "direct", 300); log(b.link(a))
def c_udpA(): udp("udpA")
def c_udp(): udp("udp")
def c_udpswitch():
    a, b = joined(); b.is_(a, "direct"); id = b.job(LINES % 200); running(b, id); w = Watch(b, a, id); time.sleep(5); log("UDP is blocked at both"); net("fault", "udp"); time.sleep(1); b.is_(a, "relay", 120); ended(b, id); lines_ok(b, id, 200); w.on = False
def line(mbit, ms, loss, mb, relay=False):
    log(f"--- line {mbit} Mbit/s, {ms} ms each way and router, loss {loss} % at each of 2 routers, {'relay' if relay else 'direct'}")
    a, b = two()
    if relay: net("fault", "direct")
    net("fault", "line", mbit, ms, loss); time.sleep(2); log("join took", pair(a, b)); b.call("set_roles", {"borrow": True, "lend": b.state()["lend"]}); b.is_(a, "on")
    time.sleep(5); log("B sees A:", b.link(a)); id = b.job(LINES % 40); running(b, id); ended(b, id); lines_ok(b, id, 40); copy(b, a, mb); hold(b, a, 30)
def c_slow(): line(2, 40, 0, 8)
def c_slowrelay(): line(2, 40, 0, 8, True)
def c_veryslow(): line(0.5, 150, 0, 2)
def c_loss1(): line(20, 20, 0.5, 20)
def c_loss5(): line(20, 20, 5, 20)
def c_loss15(): line(20, 20, 15, 5)
def c_lossrelay(): line(20, 20, 5, 5, True)
def cut_copy(secs, kind, mb=40):
    a, b = joined(); b.is_(a, "direct"); net("fault", "line", 20, 10, 0)
    def d(id):
        time.sleep(9); log(f"{kind} for {secs} s, router had sent {out_b()/1048576:.1f} MB"); net("fault", kind); time.sleep(secs); net("heal"); net("fault", "line", 20, 10, 0); log("line is back")
    copy(b, a, mb, during=d)
def c_cutcopy12(): cut_copy(12, "cutA")
def c_cutcopy60(): cut_copy(60, "cutA")
def c_cutcopy150(): cut_copy(150, "cutA")
def c_plugcopy(): cut_copy(25, "plugA")
def cut_job(secs, kind, relay=False):
    a, b = joined(); n = (secs + 30) * 2
    if relay: net("fault", "direct"); b.is_(a, "relay", 60)
    id = b.job(LINES % n); running(b, id); w = Watch(b, a, id); time.sleep(5); log(f"{kind} for {secs} s"); net("fault", kind); t = time.time(); b.is_(a, "off", 60); time.sleep(max(0, secs - time.time() + t)); net("heal")
    if relay: net("fault", "direct")
    log("line is back"); b.is_(a, "on", 120); ended(b, id); lines_ok(b, id, n); w.on = False
def c_cutjob12(): cut_job(12, "cutA")
def c_cutjob60(): cut_job(60, "cutA")
def c_cutjob200(): cut_job(200, "cutA")
def c_cutjobrelay(): cut_job(40, "cutA", True)
def c_cutend():
    a, b = joined(); b.is_(a, "direct"); p, d = project(b, "res", {"x": 0.1}); id = b.job("sleep 8; head -c 20000000 /dev/urandom > result.bin; sha256sum result.bin; echo line 1", p); running(b, id); w = Watch(b, a, id)
    time.sleep(3); net("fault", "cutA"); log("cut; the job ends meanwhile"); time.sleep(25); net("heal"); log("line is back"); ended(b, id); time.sleep(3)
    h = subprocess.run(["sha256sum", d + "/result.bin"], capture_output=True, text=True).stdout.split(); log("result came back:", bool(h) and h[0] in text(b, id)); w.on = False
def back(b, a, id, d):
    import glob
    for k in range(8):
        f = d + "/result.bin"; log("in the folder:", os.listdir(d), os.path.exists(f) and os.path.getsize(f)); time.sleep(2)
    h = subprocess.run(["sha256sum", d + "/result.bin"], capture_output=True, text=True).stdout.split(); log("output", text(b, id)[:300]); log("hash", h[:1]); log("job", json.dumps(b.j(id))[:1500])
    log("result came back:", bool(h) and h[0] in text(b, id))
def c_nocut():
    a, b = joined(); p, d = project(b, "res", {"x": 0.1}); id = b.job("head -c 20000000 /dev/urandom > result.bin; sha256sum result.bin; echo line 1", p); ended(b, id); back(b, a, id, d)
def c_cutend2():
    a, b = joined(); b.is_(a, "direct"); p, d = project(b, "res", {"x": 0.1}); id = b.job("sleep 8; head -c 20000000 /dev/urandom > result.bin; sha256sum result.bin; echo line 1", p); running(b, id); w = Watch(b, a, id)
    time.sleep(3); net("fault", "cutA"); log("cut; the job ends meanwhile"); time.sleep(25); net("heal"); log("line is back"); ended(b, id); back(b, a, id, d); w.on = False
def c_relaydown():
    a, b = joined(); b.is_(a, "direct"); id = b.job(LINES % 120); running(b, id); w = Watch(b, a, id); log("--- relay stops, connection is direct"); net("fault", "relay"); ended(b, id); lines_ok(b, id, 120); w.on = False; log(b.link(a), "| my own view of the internet:", json.dumps(b.state().get("net")))
    log("--- B starts again, relay still down"); b.sig(9); time.sleep(1); b.start(fresh=False); b.is_(a, "on", 90); log(b.link(a))
    log("--- both start again, relay still down"); a.sig(9); b.sig(9); time.sleep(1); a.start(fresh=False); b.start(fresh=False); b.is_(a, "on", 90); log(b.link(a)); log("relay is back", relay_up()); b.is_(a, "on", 120); log(b.link(a))
def c_relaydown2():
    a, b = joined(); net("fault", "direct"); b.is_(a, "relay", 60); id = b.job(LINES % 160); running(b, id); w = Watch(b, a, id); log("--- relay stops, connection is by relay"); net("fault", "relay"); b.is_(a, "off", 60); time.sleep(30); log("why:", b.link(a), "| A says", a.link(b))
    log("relay is back", relay_up()); b.is_(a, "on", 120); ended(b, id); lines_ok(b, id, 160); w.on = False
def c_move():
    a, b = joined(); b.is_(a, "direct"); id = b.job(LINES % 200); running(b, id); w = Watch(b, a, id); time.sleep(4); log("--- A goes to the hotspot"); net("move", "hot"); time.sleep(1); b.is_(a, "on", 60); b.is_(a, "direct", 60); log(b.link(a)); time.sleep(20)
    log("--- A goes home"); net("move", "home"); time.sleep(1); b.is_(a, "on", 60); b.is_(a, "direct", 60); ended(b, id); lines_ok(b, id, 200); w.on = False
def c_moveblocked():
    a, b = joined(); net("fault", "direct"); b.is_(a, "relay", 60); id = b.job(LINES % 120); running(b, id); w = Watch(b, a, id); log("--- A goes to the hotspot, only the relay works"); net("move", "hot"); time.sleep(1); b.is_(a, "on", 60); ended(b, id); lines_ok(b, id, 120); w.on = False
def c_sleep():
    a, b = joined(); b.is_(a, "direct"); id = b.job(LINES % 300); running(b, id); w = Watch(b, a, id)
    log("--- B (the user) sleeps 60 s"); b.sig("STOP"); time.sleep(60); b.sig("CONT"); log("awake"); b.is_(a, "on", 60); hold(b, a, 10)
    log("--- A (the sharer) sleeps 60 s"); a.sig("STOP"); b.is_(a, "off", 60); time.sleep(30); a.sig("CONT"); log("awake"); b.is_(a, "on", 90); ended(b, id); lines_ok(b, id, 300); w.on = False
def c_public():
    import lib; lib.CA = "/none"  # the real public relay, with test data only
    for f in os.environ.get("BLOCK", "none direct udpworld").split():
        log("--- public relay, blocked:", f); a, b = two(relay=False); net("world"); f != "none" and net("fault", f); a.public(); b.public(); time.sleep(8)
        log("join took", pair(a, b), "s"); b.call("set_roles", {"borrow": True, "lend": b.state()["lend"]}); b.until("A offers power", lambda x: b.pc(a, x)["online"] and b.pc(a, x)["offer"]["sharing"], 60); time.sleep(10)
        log(f"B sees A: {b.link(a)} | A sees B: {a.link(b)}"); p, d = project(b, "res", {"x": 1}); id = b.job("sha256sum x > back.txt; for i in $(seq 60); do echo line $i; sleep 0.25; done", p); w = Watch(b, a, id); ended(b, id); lines_ok(b, id, 60)
        h = subprocess.run(["sha256sum", d + "/x"], capture_output=True, text=True).stdout.split()[0]; log("content same:", h in open(d + "/back.txt").read(), "| now", b.link(a)); w.on = False
    net("heal")
def c_off():
    a, b = joined(); b.is_(a, "direct")
    def why(what, secs=45):
        t = b.is_(a, "off", secs); time.sleep(12); log(f"{what}: off after {t} s, B says {b.link(a)}, A says {a.link(b) if a.pid() else None}")
    a.sig(15); why("A closed"); a.start(fresh=False); b.is_(a, "on", 90)
    net("fault", "cutA"); why("internet of A gone"); net("heal"); b.is_(a, "on", 90)
    net("fault", "plugA"); why("cable of A out"); net("heal"); b.is_(a, "on", 90)
    net("fault", "direct"); b.is_(a, "relay", 60)
    a.relay(False); why("A turns the relay off, direct is blocked"); a.relay(); b.is_(a, "on", 120)
    b.relay(False); why("B turns the relay off, direct is blocked"); b.relay(); b.is_(a, "on", 120)
    a.relay(False); b.relay(False); why("both off"); a.relay(); b.relay(); log("both on again"); b.is_(a, "on", 180)
def nat(mode, what):
    a, b = joined(mode=mode); time.sleep(8); log(what, "B sees A:", b.link(a), "| A sees B:", a.link(b)); copy(b, a, 30); hold(b, a, 20)
def c_same(): nat(["same"], "both homes use 192.168.1.0/24, both PCs .10:")
def c_sym(): nat(["sym"], "both routers give every target another port:")
def c_norelay():
    a, b = joined(); b.is_(a, "direct"); log("both turn the relay off while connected"); a.relay(False); b.relay(False); time.sleep(5); b.is_(a, "on", 60); log(b.link(a)); hold(b, a, 60)
ALL = {k[2:]: v for k, v in list(globals().items()) if k.startswith("c_")}
if sys.argv[1:] in ([], ["list"]): print(*ALL); sys.exit()
for n in sys.argv[1:]:
    log(f"=== {n}")
    try: ALL[n]()
    except Exception as e: log("CASE BROKE:", type(e).__name__, e, "line", e.__traceback__.tb_next.tb_lineno if e.__traceback__.tb_next else "")
    finally: stop()
