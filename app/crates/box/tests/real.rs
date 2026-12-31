//! Real tests with our own Ubuntu in WSL. They need the installed distribution and take minutes:
//!   cargo test -p ps-box --test real -- --ignored --nocapture install
//!   cargo test -p ps-box --test real -- --ignored --nocapture walls
//! They touch only the distribution `Corevoy` and two test spaces, which are deleted at the end.
//! Network checks make single connection attempts to: example.com, 8.8.8.8, the own PC, the own
//! router and Tailscale's fixed service address.
#![cfg(windows)]
#![allow(clippy::unwrap_used)]
use ps_box::LocalSpaces;
use ps_core::{peer::StreamFrame, traits::*, types::*};
use ps_files::{FileMeta, Manifest};
use std::{path::PathBuf, process::Command, sync::{atomic::{AtomicU64, Ordering}, Arc}, time::{Duration, Instant}};
use tokio::time::{sleep, timeout};

/// `whole_life` needs a name of its own, see there.
fn distro() -> String { std::env::var("COREVOY_TEST_DISTRO").unwrap_or_else(|_| "Corevoy".into()) }
fn data() -> PathBuf { PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Corevoy/main") }
static N: AtomicU64 = AtomicU64::new(0);
fn new_id() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    blake3::hash(format!("{t}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)).as_bytes()).to_hex()[..32].to_string()
}
/// Root in our own Ubuntu: the control side of a test, never the attacked side.
fn root(script: &str) -> String {
    let o = Command::new("wsl.exe").args(["-d", &distro(), "--user", "root", "--cd", "/", "--exec", "/bin/bash", "-c", script]).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).replace('\0', "")
}
fn wsl(args: &[&str]) -> String { String::from_utf8_lossy(&Command::new("wsl.exe").env("WSL_UTF8", "1").args(args).output().unwrap().stdout).replace(['\0', '\r'], "") }

struct T { s: Arc<LocalSpaces>, bad: Vec<String> }
fn spec(argv: &[&str]) -> JobSpec {
    JobSpec { id: JobId(new_id()), name: "test".into(), kind: JobKind::Command, need: Power::default(), argv: argv.iter().map(|s| s.to_string()).collect(), env: vec![], cwd: String::new(), project: None, interactive: false, tool: None, ports: vec![] }
}
fn limits(threads: u32, ram: u64, disk: u64, internet: bool) -> SpaceLimits { SpaceLimits { power: Power { threads, ram_mib: ram, vram_mib: 0, disk_mib: disk }, weight: 5, internet } }
/// Reads until the end, or until `stop` says enough.
async fn read(p: &mut Proc, mut stop: impl FnMut(&str) -> bool) -> (String, Option<JobState>, u64) {
    let (mut out, mut st, mut skipped) = (vec![], None, 0);
    while let Ok(Some(f)) = timeout(Duration::from_secs(600), p.output.recv()).await {
        match f { StreamFrame::Out(b) | StreamFrame::Err(b) => { out.extend(b); if stop(&String::from_utf8_lossy(&out)) { break; } } StreamFrame::State(s) => st = Some(s), StreamFrame::Skipped(n) => skipped = n, _ => {} }
    }
    (String::from_utf8_lossy(&out).into_owned(), st, skipped)
}
impl T {
    fn is(&mut self, name: &str, ok: bool, seen: impl std::fmt::Display) {
        let seen = seen.to_string().trim().replace('\n', " | ");
        println!("{} | {name} | {}", if ok { "PASS" } else { "FAIL" }, seen.chars().take(400).collect::<String>());
        if !ok { self.bad.push(name.into()); }
    }
    async fn job(&self, u: &PeerId, s: JobSpec) -> (String, JobState) {
        self.s.start(u, &s).await.unwrap();
        let mut p = self.s.attach(u, &s.id, 0).await.unwrap();
        p.input.send(StreamFrame::InEnd).await.unwrap();
        let (o, st, _) = read(&mut p, |_| false).await;
        (o, st.unwrap())
    }
    async fn sh(&self, u: &PeerId, script: &str) -> (String, JobState) { self.job(u, spec(&["bash", "-c", script])).await }
    async fn py(&self, u: &PeerId, script: &str) -> (String, JobState) { self.job(u, spec(&["python3", "-c", script])).await }
    async fn put(&self, u: &PeerId, p: &ProjectId, files: &[(&str, &[u8], bool)]) -> Result<()> {
        let mut m = Manifest::default();
        for (n, b, exec) in files {
            let hash = *blake3::hash(b).as_bytes();
            m.files.insert(n.to_string(), FileMeta { hash, size: b.len() as u64, exec: *exec, mtime: 0 });
            if !self.s.missing_blobs(u, &[hash]).await?.is_empty() { self.s.put_blob(u, hash, b.to_vec()).await?; }
        }
        self.s.place(u, p, &m.encode()?).await
    }
    async fn files(&self, u: &PeerId, p: &ProjectId) -> Manifest { Manifest::decode(&self.s.manifest(u, p).await.unwrap()).unwrap() }
}
const NET: &str = "
import socket,sys
def t(n,h,p,k=socket.SOCK_STREAM):
  s=socket.socket(socket.AF_INET6 if ':' in h else socket.AF_INET,k); s.settimeout(3)
  try: s.connect((h,p)); print(n,'CONNECTED')
  except Exception as e: print(n,type(e).__name__)
for a in sys.argv[1:]:
  h,p=a.rsplit(',',1); t(a,h,int(p))
";
/// The same for all targets at once, after a line of input.
const NET2: &str = "
import socket,sys,threading
def t(a):
  h,p=a.rsplit(',',1); s=socket.socket(); s.settimeout(1.5)
  try: s.connect((h,int(p))); r='CONNECTED'
  except Exception as e: r=type(e).__name__
  sys.stdout.write(a+' '+r+'\\n')
print('ready',flush=True); sys.stdin.readline()
v=[threading.Thread(target=t,args=(a,)) for a in sys.argv[1:]]
[x.start() for x in v]; [x.join() for x in v]
";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs the distribution Corevoy"]
async fn install() {
    let before = wsl(&["-l", "-v"]);
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let p = tokio::spawn(async move { while let Some((t, p)) = rx.recv().await { println!("{p:3} % {t}"); } });
    let t = Instant::now();
    LocalSpaces::install(&data(), None, tx).await.unwrap();
    p.await.unwrap();
    println!("install took {:.0} s", t.elapsed().as_secs_f32());
    let after = wsl(&["-l", "-v"]);
    println!("before:\n{before}\nafter:\n{after}");
    let star = |s: &str| s.lines().find(|l| l.starts_with('*')).and_then(|l| l.split_whitespace().nth(1).map(String::from));
    if star(&before).is_some() { assert_eq!(star(&before), star(&after), "the default distribution changed"); }
    println!("{}", LocalSpaces::connect(&data()).await.unwrap().ready().await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the installed distribution Corevoy"]
async fn walls() {
    let s = LocalSpaces::connect(&data()).await.unwrap();
    println!("{}", s.ready().await.unwrap());
    let (a, b) = (PeerId(format!("{}{}", new_id(), new_id())), PeerId(format!("{}{}", new_id(), new_id())));
    let mut t = T { s, bad: vec![] };
    let r = tokio::spawn({ let (a, b) = (a.clone(), b.clone()); async move { all(&mut t, &a, &b).await; let mut bad = t.bad; drop(t.s); bad.extend(alone(&a).await); bad } }).await;
    // Always clean up.
    let s = LocalSpaces::connect(&data()).await.unwrap();
    let f = (s.forget(&a, None).await, s.forget(&b, None).await);
    println!("test spaces deleted: {f:?}; left: {}", root("ls /var/lib/corevoy/spaces /var/lib/corevoy/jobs; grep -c Corevoy /etc/passwd; losetup -a | wc -l").trim().replace('\n', " | "));
    assert!(f.0.is_ok() && f.1.is_ok());
    let bad = r.unwrap();
    assert!(bad.is_empty(), "failed: {bad:?}");
}

async fn all(t: &mut T, a: &PeerId, b: &PeerId) {
    let base = limits(2, 1024, 2048, true);
    let i = Instant::now();
    t.s.ensure(a, &base).await.unwrap();
    println!("INFO | first space made in {:.1} s", i.elapsed().as_secs_f32());
    t.s.ensure(b, &base).await.unwrap();
    t.s.set_total(&Power { threads: 6, ram_mib: 4096, vram_mib: 0, disk_mib: 0 }).await.unwrap();

    // --- Who the job is
    let (o, _) = t.sh(a, "id -u; grep -E 'CapEff|CapBnd|NoNewPrivs|Seccomp:' /proc/self/status; cat /proc/self/uid_map | tr -s ' '").await;
    t.is("no root, no capabilities, no new privileges, filter on", o.starts_with("1000\n") && o.matches("0000000000000000").count() == 2 && o.contains("NoNewPrivs:\t1") && o.contains("Seccomp:\t2"), &o);
    let (o, _) = t.sh(a, "sudo -n true; su -c true; touch /etc/x /usr/bin/x /opt/x; find / -xdev -perm /6000 -type f 2>/dev/null | wc -l").await;
    t.is("no sudo or su, system is read-only, no set-user-id programs", o.contains("sudo: command not found") && o.matches("Read-only").count() == 3 && o.trim_end().ends_with('0'), &o);
    let (o, _) = t.sh(a, "ls /mnt /media; ls -d /mnt/c /mnt/wsl /mnt/wslg /init /run/WSL /var/run/docker.sock /run/docker.sock /run/podman /dev/sd* /dev/dxg /dev/vsock /dev/kvm /dev/fuse /dev/net 2>/dev/null; command -v cmd.exe powershell.exe wsl.exe docker podman; echo end").await;
    t.is("no Windows drives, no cmd.exe, no docker socket, no raw devices", o == "/media:\n\n/mnt:\nend\n", &o);
    let exe = std::fs::read("C:\\Windows\\System32\\whoami.exe").unwrap();
    let pe = ProjectId(new_id());
    t.put(a, &pe, &[("w.exe", &exe, true)]).await.unwrap();
    let (o, st) = t.job(a, JobSpec { project: Some(pe.clone()), ..spec(&["bash", "-c", "./w.exe; echo code $?"]) }).await;
    t.is("a Windows program copied into the space does not run", o.contains("code 126") || o.contains("code 127") || o.contains("cannot execute"), format!("{o} {st:?}"));
    let (o, _) = t.py(a, "
import socket,ctypes
for n,f,k in [('vsock',40,1),('packet',17,3),('alg',38,5),('netlink-nft',16,3),('bluetooth',31,1)]:
  try: socket.socket(f,k,12 if n=='netlink-nft' else 0); print(n,'OPEN')
  except OSError as e: print(n,'blocked',e.errno)
l=ctypes.CDLL(None,use_errno=True)
for n,c in [('unshare-user',lambda:l.unshare(0x10000000)),('unshare-net',lambda:l.unshare(0x40000000)),('mount',lambda:l.mount(b'none',b'/tmp',b'tmpfs',0,0)),('keyctl',lambda:l.syscall(250,0,-3,0)),('io_uring',lambda:l.syscall(425,1,0)),('bpf',lambda:l.syscall(321,0,0,0)),('clone-newuser',lambda:l.syscall(56,0x10000011,0,0,0,0)),('clone3',lambda:l.syscall(435,0,0))]:
  r=c(); print(n,'OPEN' if r>=0 else 'blocked %d'%ctypes.get_errno())
").await;
    t.is("hypervisor sockets, raw sockets, new namespaces, mounts, keys, io_uring, bpf are blocked", !o.contains("OPEN") && o.matches("blocked").count() == 13, &o);

    // --- Two spaces
    let marker = format!("marker{}", &new_id()[..8]);
    let mut srv = spec(&["bash", "-c", &format!("echo {marker} > ~/{marker}.txt; echo {marker} > /tmp/{marker}.txt; cd ~; python3 -c \"import socket;s=socket.socket(socket.AF_UNIX);s.bind(chr(0)+'{marker}');s.listen();import time;time.sleep(900)\" & exec python3 -u -m http.server 18080 --bind 127.0.0.1")]);
    srv.ports = vec![18080];
    t.s.start(b, &srv).await.unwrap();
    sleep(Duration::from_secs(2)).await;
    let (o, _) = t.sh(b, &format!("cat ~/{marker}.txt; ps aux | grep -c '[h]ttp.server'; curl -s -o /dev/null -w '%{{http_code}}' http://127.0.0.1:18080/; grep -c {marker} /proc/net/unix")).await;
    t.is("(control) the other space sees its own file, program, port and socket", o.lines().eq([marker.as_str(), "1", "2001"]) || o.contains("200"), &o);
    let (o, _) = t.sh(a, &format!("find / -name '*{marker}*' 2>/dev/null | wc -l; ps aux | grep -c '[h]ttp.server'; curl -s -m 3 http://127.0.0.1:18080/ ; echo curl $?; grep -c {marker} /proc/net/unix; ls /home; ls -A /tmp | wc -l; ls -d /proc/[0-9]* | wc -l")).await;
    let l: Vec<&str> = o.lines().collect();
    t.is("files, programs, ports and sockets of the other space are not visible", l.len() >= 5 && l[..4] == ["0", "0", "curl 7", "0"] && l[4] == "dev", &o);

    // --- Network walls. The listener stands for any service of the owner's own Ubuntu: same network.
    let mut control = Command::new("wsl.exe").args(["-d", "Corevoy", "--user", "root", "--cd", "/tmp", "--exec", "/usr/bin/timeout", "240", "/usr/bin/python3", "-m", "http.server", "18099", "--bind", "0.0.0.0", "--directory", "/mnt"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    sleep(Duration::from_secs(2)).await;
    let ip = root("ip -4 -o addr show eth0 | awk '{print $4}' | cut -d/ -f1").trim().to_string();
    let host = root("ip route show default | awk '{print $3}'").trim().to_string();
    let ps = Command::new("powershell.exe").args(["-NoProfile", "-Command", "(Get-NetRoute -DestinationPrefix 0.0.0.0/0 | Sort-Object RouteMetric | Select-Object -First 1).NextHop; (Get-NetIPAddress -AddressFamily IPv4 | Where-Object {$_.IPAddress -like '100.*'} | Select-Object -First 1).IPAddress"]).output().unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout).into_owned();
    let router = ps.lines().next().unwrap_or_default().trim().to_string();
    let tail = ps.lines().nth(1).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("100.100.100.100").to_string();
    let local = ["127.0.0.1,18099".to_string(), format!("{ip},18099"), "10.255.255.254,18099".into()];
    let far = vec![format!("{host},445"), format!("{host},135"), format!("{router},80"), format!("{router},443"), format!("{tail},445"), "100.100.100.100,80".into(), "169.254.169.254,80".into(), "::1,18099".into(), "fe80::1,80".into()];
    let targets: Vec<String> = local.iter().chain(&far).cloned().collect();
    let control_out = root(&format!("cat > /tmp/net.py <<'X'\n{NET}\nX\npython3 /tmp/net.py {}; rm /tmp/net.py", targets.join(" ")));
    t.is("(control) root of our Ubuntu does reach the shared localhost and the Windows PC", control_out.contains("127.0.0.1,18099 CONNECTED") && control_out.contains(&format!("{host},445 CONNECTED")), &control_out);
    let mut j = spec(&["python3", "-c", NET]);
    j.argv.extend(targets.iter().cloned());
    let (o, _) = t.job(a, j.clone()).await;
    t.is("a space reaches none of: shared localhost, Windows PC, router, Tailscale, link-local, metadata", !o.contains("CONNECTED") && o.lines().count() == targets.len(), &o);
    let (o, _) = t.sh(a, "curl -s -m 15 -o /dev/null -w '%{http_code} ' https://example.com; getent hosts example.com | wc -l").await;
    t.is("internet and names work", o.trim().starts_with("200 ") && !o.trim().ends_with(" 0"), &o);
    let (o, _) = t.py(a, "
import socket
q=bytes.fromhex('123401000001000000000000076578616d706c6503636f6d0000010001')
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); s.settimeout(3); s.sendto(q,('8.8.8.8',53))
try: s.recv(500); print('ANSWER')
except Exception as e: print(type(e).__name__)
").await;
    t.is("DNS only to the PC's own resolver", !o.contains("ANSWER"), &o);
    // Someone else flushes the rules of the shared network.
    root("nft delete table inet corevoy");
    let (o, _) = t.job(a, JobSpec { id: JobId(new_id()), ..j.clone() }).await;
    t.is("walls stand (second layer, and repair at the next start) after the firewall table was deleted", !o.contains("CONNECTED"), &o);
    // The second layer alone: a job that waits, and an answer before the table is back.
    let mut second = String::new();
    let mut alone = false;
    for _ in 0..4 {
        let mut w = spec(&["python3", "-c", NET2]);
        w.argv.extend(local.iter().chain([&format!("{host},445")]).cloned());
        t.s.start(a, &w).await.unwrap();
        let mut p = t.s.attach(a, &w.id, 0).await.unwrap();
        read(&mut p, |o| o.contains("ready")).await;
        root("nft delete table inet corevoy");
        p.input.send(StreamFrame::In(b"\n".to_vec())).await.unwrap();
        second = read(&mut p, |_| false).await.0;
        alone = root("nft list table inet corevoy 2>/dev/null | grep -c 'jump space'").trim() == "0";
        if alone { break; }
    }
    // Known gap, accepted (Known-risks.md): without our table, 10.255.255.254 is open on every port. It is
    // the DNS address of WSL, so the second layer must allow it, and that layer cannot tell ports apart.
    // What is promised: closed while the table is there, and the table is back within seconds (next checks).
    let gap = "10.255.255.254,";
    println!("INFO | known gap while the table is gone: {}", second.lines().find(|l| l.starts_with(gap)).unwrap_or("no answer"));
    t.is("while the firewall table is gone, the second layer keeps the other addresses of this PC closed", alone && second.lines().count() == local.len() + 1 && !second.lines().any(|l| l.contains("CONNECTED") && !l.starts_with(gap)), format!("table gone: {alone}; {second}"));
    root("nft delete table inet corevoy 2>/dev/null");
    let i = Instant::now();
    let mut back = false;
    while !back && i.elapsed() < Duration::from_secs(30) { sleep(Duration::from_millis(500)).await; back = root("nft list table inet corevoy 2>/dev/null | grep -c 'jump space'").trim() == "1"; }
    let took = i.elapsed().as_secs_f32();
    t.is("a deleted firewall table comes back by itself within 15 s", back && took < 15.0, format!("back: {back}, after {took:.1} s"));
    let (o, _) = t.job(a, JobSpec { id: JobId(new_id()), ..j.clone() }).await;
    t.is("with the table back, everything is closed again, 10.255.255.254 too", !o.contains("CONNECTED") && o.lines().count() == targets.len() && o.contains(gap), &o);
    let foreign = root("nft list ruleset | grep -E '^table' ");
    t.is("we own exactly one firewall table and match only our user numbers", foreign.matches("inet corevoy").count() == 1 && root("nft list chain inet corevoy out | grep -cE 'skuid 1900000000-2147000000 jump'").trim() == "1", foreign);

    // --- Internet switch, live, seen by a running job
    let long = spec(&["bash", "-c", "for i in $(seq 40); do curl -s -m 2 -o /dev/null https://example.com && echo yes || echo no; sleep 1; done"]);
    t.s.start(a, &long).await.unwrap();
    sleep(Duration::from_secs(4)).await;
    t.s.set_limits(a, &limits(2, 1024, 2048, false)).await.unwrap();
    let (o, _) = t.sh(a, "curl -s -m 5 -o /dev/null https://example.com; echo $?; curl -s -m 5 -o /dev/null https://1.1.1.1; echo $?; timeout 6 getent hosts example.org | wc -l").await;
    let own = "cd /tmp; python3 -m http.server 18081 --bind 127.0.0.1 >/dev/null 2>&1 & sleep 1.5; curl -s -m 3 -o /dev/null -w '%{http_code}' http://127.0.0.1:18081/";
    let (l0, _) = t.sh(a, own).await;
    let off = !o.lines().take(2).any(|l| l == "0") && o.trim().ends_with('0');
    let (o2, _) = t.sh(b, "curl -s -m 15 -o /dev/null -w '%{http_code}' https://example.com").await;
    t.is("no-internet switch: nothing goes out, also no DNS; the other space keeps its internet", off && o2.contains("200"), format!("{o} other: {o2}"));
    t.s.set_limits(a, &base).await.unwrap();
    let (o, _) = t.sh(a, "sleep 1; curl -s -m 15 -o /dev/null -w '%{http_code}' https://example.com").await;
    t.is("internet on again, live", o.contains("200"), &o);
    let (l1, _) = t.sh(a, own).await;
    t.is("a space's own localhost works, with internet off and on", l0 == "200" && l1 == "200", format!("off {l0}, on {l1}"));
    let mut p = t.s.attach(a, &long.id, 0).await.unwrap();
    let (o, ..) = read(&mut p, |_| false).await;
    let seq: Vec<&str> = o.lines().collect();
    t.is("the running job saw yes, then no, then yes", seq.first() == Some(&"yes") && seq.contains(&"no") && seq.last() == Some(&"yes"), seq.concat().replace("yes", "Y").replace("no", "n"));
    let _ = control.kill();
    let _ = control.wait();

    // --- RAM
    t.s.set_limits(a, &limits(2, 512, 2048, true)).await.unwrap();
    let quiet = spec(&["sleep", "300"]);
    t.s.start(a, &quiet).await.unwrap();
    let (o, st) = t.py(a, "x=[]\nfor i in range(64): x.append(bytearray(16<<20)); print(i,flush=True)").await;
    let others = (t.s.status(a, &quiet.id).await.unwrap(), t.s.status(b, &srv.id).await.unwrap());
    t.is("too much RAM ends only that job, with a clear message", matches!(&st, JobState::Failed { message, .. } if message.contains("RAM")) && others == (JobState::Running, JobState::Running), format!("reached {} x 16 MB; {st:?}; others {others:?}", o.lines().count()));
    // A smaller limit while a job uses RAM must not end it.
    t.s.set_limits(a, &limits(2, 1024, 2048, true)).await.unwrap();
    let hold = spec(&["python3", "-c", "x=bytearray(400<<20); print('held',flush=True); import time; time.sleep(15); print('alive')"]);
    t.s.start(a, &hold).await.unwrap();
    let mut p = t.s.attach(a, &hold.id, 0).await.unwrap();
    let (mut o0, ..) = read(&mut p, |o| o.contains("held")).await;
    t.s.set_limits(a, &limits(2, 256, 2048, true)).await.unwrap();
    let (o, st, _) = read(&mut p, |_| false).await;
    o0.push_str(&o);
    t.is("lowering the RAM limit does not end a running job", o0.contains("held") && o.contains("alive"), format!("{o} {st:?}"));
    t.s.set_limits(a, &base).await.unwrap();
    let (o, st) = t.sh(a, "dd if=/dev/zero of=/dev/shm/x bs=1M count=600; ls -s /dev/shm; rm -f /dev/shm/x").await;
    t.is("RAM disk is limited too", o.contains("No space left"), format!("{o} {st:?}"));

    // --- Processor, live
    let burn = spec(&["bash", "-c", "for i in 1 2 3 4; do (while :; do :; done) & done; wait"]);
    t.s.start(a, &burn).await.unwrap();
    let mut seen = vec![];
    for n in [1u32, 3] {
        t.s.set_limits(a, &limits(n, 1024, 2048, true)).await.unwrap();
        sleep(Duration::from_millis(700)).await;
        let cpu = async || t.s.usage().await.unwrap().into_iter().find(|x| x.0 == *a).unwrap().1.cpu_secs;
        let (c, i) = (cpu().await, Instant::now());
        sleep(Duration::from_secs(3)).await;
        seen.push((cpu().await - c) / i.elapsed().as_secs_f64());
    }
    t.is("processor limit changes live (1, then 3 threads; 4 busy loops)", (0.8..1.15).contains(&seen[0]) && (2.3..3.3).contains(&seen[1]), format!("{seen:.2?} threads used"));
    let i = Instant::now();
    t.s.stop(a, &burn.id).await.unwrap();
    t.is("stop ends the whole group", t.sh(a, "ps aux | grep -c '[w]hile :'").await.0.trim() == "0", format!("{:.1} s, {:?}", i.elapsed().as_secs_f32(), t.s.status(a, &burn.id).await));
    let deaf = spec(&["bash", "-c", "trap '' TERM; (trap '' TERM; setsid sleep 500) & while :; do sleep 1; done"]);
    t.s.start(a, &deaf).await.unwrap();
    sleep(Duration::from_secs(1)).await;
    let i = Instant::now();
    t.s.stop(a, &deaf.id).await.unwrap();
    let left = t.sh(a, "ps aux | grep -c '[s]leep 500'").await.0;
    t.is("a job that ignores TERM is ended by force after 10 s, with children that left its session", (9.0..14.0).contains(&i.elapsed().as_secs_f32()) && left.trim() == "0", format!("{:.1} s, left {left}", i.elapsed().as_secs_f32()));

    // --- Fork bomb
    t.s.set_limits(a, &base).await.unwrap();
    let bomb = spec(&["bash", "-c", "f(){ f|f& }; f; sleep 100"]);
    t.s.start(a, &bomb).await.unwrap();
    sleep(Duration::from_secs(4)).await;
    let tasks = t.s.usage().await.unwrap().into_iter().find(|x| x.0 == *a).unwrap().1.tasks;
    let i = Instant::now();
    let (o, _) = t.sh(b, "echo fine").await;
    let other = i.elapsed().as_secs_f32();
    let i = Instant::now();
    let stopped = t.s.stop(a, &bomb.id).await;
    let after = t.s.usage().await.unwrap().into_iter().find(|x| x.0 == *a).unwrap().1.tasks;
    t.is("fork bomb is limited and can be stopped; the other space works", tasks <= 520 && o.trim() == "fine" && stopped.is_ok() && after < 100, format!("{tasks} tasks at most, other space answered in {other:.1} s, stopped in {:.1} s, {after} tasks left", i.elapsed().as_secs_f32()));

    // --- Disk
    let (o, _) = t.sh(a, "head -c 3G /dev/zero > ~/big; stat -c %s ~/big; df -m --output=size,avail /home/dev | tail -1").await;
    let size: u64 = o.lines().find_map(|l| l.trim().parse().ok()).unwrap_or(0);
    t.is("disk limit of 2 GB holds", o.contains("No space left") && (1_500 << 20..=2048 << 20).contains(&size), &o);
    let err = t.s.put_blob(a, *blake3::hash(&vec![9u8; 3 << 20]).as_bytes(), vec![9u8; 3 << 20]).await;
    t.is("a full disk gives a clear error", matches!(&err, Err(PsError::NoRoom(_))), format!("{err:?}"));
    t.s.set_limits(a, &limits(2, 1024, 3072, true)).await.unwrap();
    let (o, _) = t.sh(a, "head -c 700M /dev/zero > ~/more && stat -c %s ~/more; rm ~/big ~/more; df -m --output=avail /home/dev | tail -1").await;
    t.is("the disk grows live", o.contains("734003200"), &o);
    t.s.set_limits(a, &limits(2, 1024, 1024, true)).await.unwrap();
    let (o, _) = t.sh(a, "head -c 1500M /dev/zero > ~/big; stat -c %s ~/big; rm ~/big").await;
    t.is("a smaller disk limit counts live", o.contains("No space left"), &o);
    t.s.set_limits(a, &base).await.unwrap();

    // --- Files, and links planted by a job
    let p1 = ProjectId(new_id());
    let good: &[(&str, &[u8], bool)] = &[("a.txt", b"one", false), ("src/deep/b.txt", b"two", false), ("run.sh", b"#!/bin/sh\necho ran\n", true), (".env", b"KEY=1", false)];
    t.put(a, &p1, good).await.unwrap();
    let (o, _) = t.job(a, JobSpec { project: Some(p1.clone()), cwd: "src".into(), ..spec(&["bash", "-c", "pwd; cat ../a.txt deep/b.txt; ../run.sh; echo new > made.txt; mkdir -p ../node_modules/x; echo k > ../node_modules/x/k; stat -c %a ../a.txt"]) }).await;
    let m = t.files(a, &p1).await;
    t.is("project is placed, the job works in it, changes come back", o.contains("onetwo") && o.contains("ran") && o.contains("644") && m.files.keys().eq([".env", "a.txt", "run.sh", "src/deep/b.txt", "src/made.txt"]) && m.files["run.sh"].exec, format!("{o} {:?}", m.files.keys()));
    t.is("content of a new file comes back", t.s.get_blob(a, m.files["src/made.txt"].hash).await.unwrap() == b"new\n", "new");
    let (o, _) = t.job(a, JobSpec { project: Some(p1.clone()), cwd: "empty/deep".into(), ..spec(&["bash", "-c", "pwd; touch y && stat -c %u:%a ."]) }).await;
    t.is("a missing start folder is made inside the project", o.contains("/empty/deep") && o.contains("1000:755"), &o);
    t.sh(a, &format!("mkdir ~/aim; cd ~/projects/{}; ln -s ~/aim lk; ln -s /etc lk2", p1.0)).await;
    let mut seen = vec![];
    for c in ["lk/new", "lk", "lk2/new", "a.txt/new"] { seen.push(t.s.start(a, &JobSpec { project: Some(p1.clone()), cwd: c.into(), ..spec(&["true"]) }).await); }
    let (o, _) = t.sh(a, "ls -A ~/aim | wc -l; rmdir ~/aim").await;
    t.is("a link or file in the way of the start folder is refused, nothing made outside", seen.iter().all(|r| matches!(r, Err(PsError::BadInput(_)))) && o.trim() == "0", format!("{seen:?} {o}"));
    t.put(a, &p1, good).await.unwrap();
    let (o, _) = t.sh(a, &format!("cd ~/projects/{}; ls -A . src; cat node_modules/x/k", p1.0)).await;
    t.is("placing again removes extra files and keeps node_modules", !o.contains("made.txt") && o.contains("node_modules") && o.trim_end().ends_with('k'), &o);
    let evil = format!("cd ~/projects/{}; mkdir -p ~/victim/deep; echo safe > ~/victim/deep/b.txt; echo safe > ~/victim/a.txt; rm -rf src a.txt run.sh; ln -s ~/victim src; ln -s /etc/passwd a.txt; ln -s /blobs run.sh; ln -s / rootlink; ln -s /var/lib/corevoy vl; mkfifo pipe; mkdir locked; touch locked/x locked/y; chmod 000 locked/y locked; ln ~/victim/a.txt hard", p1.0);
    t.sh(a, &evil).await;
    let m = timeout(Duration::from_secs(20), t.files(a, &p1)).await.unwrap();
    t.is("planted links are never listed or read", m.files.keys().all(|k| k == ".env" || k == "hard" || k.starts_with("locked")) && m.files.contains_key("locked/x") && m.files.contains_key("locked/y"), format!("files {:?}, left out {:?}", m.files.keys(), m.left_out));
    t.put(a, &p1, good).await.unwrap();
    let (o, _) = t.sh(a, &format!("cat ~/victim/deep/b.txt ~/victim/a.txt; cd ~/projects/{}; find . -not -path './node_modules*' | sort; test -L src || echo real; cat src/deep/b.txt", p1.0)).await;
    t.is("placing over planted links writes only inside the project", o.starts_with("safe\nsafe\n") && o.contains("real") && o.trim_end().ends_with("two") && !o.contains("rootlink") && !o.contains("pipe") && !o.contains("locked"), &o);
    t.sh(a, &format!("rm -rf ~/projects/{0}; ln -s /tmp ~/projects/{0}; echo keep > /tmp/keepme", p1.0)).await;
    let bad = t.s.manifest(a, &p1).await;
    t.put(a, &p1, good).await.unwrap();
    let (o, _) = t.sh(a, &format!("cat /tmp/keepme; test -L ~/projects/{0} || echo real; ls /tmp | grep -c a.txt", p1.0)).await;
    t.is("a project folder replaced by a link is refused, then replaced", bad.is_err() && o.contains("keep") && o.contains("real") && o.trim_end().ends_with('0'), format!("{bad:?} {o}"));
    let (o, _) = t.sh(a, &format!("rm -rf ~/projects; ln -s /home/dev/victim ~/projects; ls -la ~ | grep projects | cut -c1-10; echo {}", p1.0)).await;
    t.put(a, &p1, good).await.unwrap();
    let (o2, _) = t.sh(a, "ls ~/victim; test -L ~/projects || echo real").await;
    t.is("the folder of all projects replaced by a link is repaired", o.starts_with('l') && o2 == "a.txt\ndeep\nreal\n", &o2);
    t.py(a, &format!("import os\nos.chdir(os.path.expanduser('~/projects/{}'))\nfor i in range(20000):\n  os.mkdir('d'); os.chdir('d')\nprint('deep')", p1.0)).await;
    let i = Instant::now();
    let r = t.put(a, &p1, good).await;
    t.is("20,000 folders inside each other are deleted without trouble", r.is_ok(), format!("{r:?} in {:.1} s", i.elapsed().as_secs_f32()));
    let r = [t.s.get_blob(a, [7; 32]).await.map(|_| ()), t.s.place(a, &p1, &[0xff; 40]).await, t.s.put_blob(a, [7; 32], b"x".to_vec()).await, t.s.manifest(a, &ProjectId("../../../etc".into())).await.map(|_| ()), t.s.manifest(b, &p1).await.map(|_| ())];
    t.is("wrong hash, broken list, path as project id, project of another user: refused", r.iter().all(Result::is_err), format!("{r:?}"));

    // --- Sign-ins
    t.sh(a, "mkdir -p ~/.claude ~/.ssh ~/victim2/gh; echo t > ~/.claude/.credentials.json; echo t > ~/.claude.json; echo t > ~/.ssh/id; echo t > ~/.git-credentials; echo keep > ~/victim2/gh/x; ln -s ~/victim2 ~/.config; echo keep > ~/work.txt").await;
    t.s.wipe_secrets(a).await.unwrap();
    let (o, _) = t.sh(a, "ls -A ~ | tr '\\n' ' '; cat ~/victim2/gh/x").await;
    t.is("sign-ins are wiped, other files stay, links are not followed", ![".claude", ".ssh", ".git-credentials", ".config"].iter().any(|x| o.contains(x)) && o.contains("work.txt") && o.contains("keep"), &o);

    // --- Views
    let count = spec(&["bash", "-c", "for i in $(seq 1 60); do echo line $i; sleep 0.25; done"]);
    t.s.start(a, &count).await.unwrap();
    let mut p = t.s.attach(a, &count.id, 0).await.unwrap();
    let (first, ..) = read(&mut p, |o| o.lines().count() > 8).await;
    drop(p);
    // The whole Windows side goes away and comes back; also longer than WSL waits by itself.
    let old = t.s.clone();
    t.s = LocalSpaces::connect(&data()).await.unwrap();
    drop(old);
    let mut p = t.s.attach(a, &count.id, first.len() as u64).await.unwrap();
    let (rest, st, _) = read(&mut p, |_| false).await;
    let want: String = (1..=60).map(|i| format!("line {i}\n")).collect();
    t.is("a job goes on without viewers, and a new view continues at the exact byte", first.clone() + &rest == want && st == Some(JobState::Done { exit_code: 0 }), format!("{} + {} bytes, {st:?}", first.len(), rest.len()));
    let mut tty = spec(&["bash", "--norc"]);
    tty.interactive = true;
    t.s.start(a, &tty).await.unwrap();
    let mut p = t.s.attach(a, &tty.id, 0).await.unwrap();
    p.input.send(StreamFrame::Resize { cols: 101, rows: 33 }).await.unwrap();
    sleep(Duration::from_millis(700)).await;
    p.input.send(StreamFrame::In(b"tty; stty size; sleep 50\n".to_vec())).await.unwrap();
    let (o1, ..) = read(&mut p, |o| o.contains("33 101")).await;
    let i = Instant::now();
    p.input.send(StreamFrame::In(vec![3])).await.unwrap();
    p.input.send(StreamFrame::In(b"echo after; exit 7\n".to_vec())).await.unwrap();
    let (o2, st, _) = read(&mut p, |_| false).await;
    t.is("a real terminal: size, Ctrl+C, exit code", o1.contains("/dev/pts/") && o1.contains("33 101") && o2.contains("after") && st == Some(JobState::Done { exit_code: 7 }) && i.elapsed().as_secs() < 5, format!("{:?} {st:?}", o1.lines().last()));
    let (o, st) = t.job(a, spec(&["no-such-program"])).await;
    t.is("a missing program gives a clear end", matches!(st, JobState::Failed { exit_code: Some(127), .. }), format!("{o} {st:?}"));
    let loud = spec(&["bash", "-c", "yes 0123456789abcdef | head -c 60000000; echo END"]);
    let i = Instant::now();
    t.s.start(a, &loud).await.unwrap();
    while !t.s.status(a, &loud.id).await.unwrap().ended() { sleep(Duration::from_millis(200)).await; }
    let took = i.elapsed().as_secs_f32();
    let mut p = t.s.attach(a, &loud.id, 0).await.unwrap();
    let (o, _, skipped) = read(&mut p, |_| false).await;
    t.is("60 MB of output: at least the last 8 MiB are kept, the rest is counted", o.ends_with("END\n") && o.len() >= 8 << 20 && skipped + o.len() as u64 == 60_000_004, format!("kept {} bytes, skipped {skipped}, {took:.1} s", o.len()));

    // --- Tunnel
    let mut p = t.s.tunnel(b, &srv.id, 18080).await.unwrap();
    p.input.send(StreamFrame::In(b"GET / HTTP/1.0\r\n\r\n".to_vec())).await.unwrap();
    let (o, ..) = read(&mut p, |_| false).await;
    let no = [t.s.tunnel(b, &srv.id, 22).await.map(|_| ()), t.s.tunnel(a, &srv.id, 18080).await.map(|_| ()), t.s.attach(a, &srv.id, 0).await.map(|_| ()), t.s.stop(a, &srv.id).await];
    t.is("a tunnel reaches the own port only; jobs of others are not known", o.contains("200 OK") && matches!(no[0], Err(PsError::NotAllowed(_))) && no[1..].iter().all(|r| matches!(r, Err(PsError::NotFound(_)))), format!("{:?} {no:?}", o.lines().next()));

    // --- Speed
    let mut times = vec![];
    for _ in 0..6 { let i = Instant::now(); t.job(a, spec(&["true"])).await; times.push(i.elapsed().as_millis()); }
    println!("INFO | start of a job until its end is seen: {times:?} ms");
    let p5 = ProjectId(new_id());
    let files: Vec<(String, Vec<u8>)> = (0..5000).map(|i| (format!("d{}/f{i}.txt", i % 100), format!("file {i} {}", "x".repeat(i % 2000)).into_bytes())).collect();
    let mut m = Manifest::default();
    for (n, b) in &files { m.files.insert(n.clone(), FileMeta { hash: *blake3::hash(b).as_bytes(), size: b.len() as u64, exec: false, mtime: 0 }); }
    let i = Instant::now();
    let hashes: Vec<[u8; 32]> = m.files.values().map(|f| f.hash).collect();
    let miss = t.s.missing_blobs(a, &hashes).await.unwrap().len();
    let mut set = tokio::task::JoinSet::new();
    for part in files.chunks(313) { let (s, a, part) = (t.s.clone(), a.clone(), part.to_vec()); set.spawn(async move { for (_, b) in part { s.put_blob(&a, *blake3::hash(&b).as_bytes(), b).await.unwrap(); } }); }
    while let Some(r) = set.join_next().await { r.unwrap(); }
    let sent = i.elapsed().as_secs_f32();
    let i = Instant::now();
    t.s.place(a, &p5, &m.encode().unwrap()).await.unwrap();
    let placed = i.elapsed().as_secs_f32();
    let i = Instant::now();
    let same = t.files(a, &p5).await.files.iter().all(|(k, f)| m.files[k].hash == f.hash);
    let listed = i.elapsed().as_secs_f32();
    let i = Instant::now();
    t.s.place(a, &p5, &m.encode().unwrap()).await.unwrap();
    t.is("5,000 small files arrive complete", miss == 5000 && same, format!("copy {sent:.1} s, place {placed:.1} s, list {listed:.1} s, place again {:.1} s", i.elapsed().as_secs_f32()));
    let big = vec![5u8; 200 << 20];
    let h = *blake3::hash(&big).as_bytes();
    let i = Instant::now();
    t.s.put_blob(a, h, big).await.unwrap();
    let up = i.elapsed().as_secs_f32();
    let i = Instant::now();
    t.s.get_blob(a, h).await.unwrap();
    println!("INFO | one 200 MB file: in {up:.1} s, out {:.1} s", i.elapsed().as_secs_f32());
    let u = t.s.usage().await.unwrap();
    println!("INFO | use: {:?}", u.iter().filter(|x| x.0 == *a || x.0 == *b).map(|x| &x.1).collect::<Vec<_>>());
    println!("INFO | clean: {:?} bytes", t.s.clean().await);

    // --- Our Ubuntu is stopped from outside (what "wsl --shutdown" of the owner does to us)
    t.s.start(a, &{ let mut s = spec(&["sleep", "500"]); s.id = JobId("aaaaaaaaaaaaaaaa".into()); s }).await.unwrap();
    let dead = JobId("aaaaaaaaaaaaaaaa".into());
    let mut view = t.s.attach(a, &dead, 0).await.unwrap();
    wsl(&["--terminate", "Corevoy"]);
    let i = Instant::now();
    let (_, st, _) = read(&mut view, |_| false).await;
    let status = t.s.status(a, &dead).await;
    t.is("after a stop of our Ubuntu: it starts again, the job is Stopped, its view ends", matches!(st, Some(JobState::Stopped { .. })) && matches!(status, Ok(JobState::Stopped { .. })), format!("{:.1} s, {st:?}", i.elapsed().as_secs_f32()));
    let (o, _) = t.job(a, JobSpec { project: Some(p1.clone()), ..spec(&["cat", "a.txt"]) }).await;
    t.is("files are still there and jobs run again", o == "one", &o);
    let (o, _) = t.job(a, JobSpec { id: JobId(new_id()), ..j }).await;
    t.is("walls stand after the restart", !o.contains("CONNECTED"), &o);
}

/// Longer than WSL keeps an idle distribution, with nobody connected.
async fn alone(a: &PeerId) -> Option<String> {
    let slow = spec(&["bash", "-c", "sleep 50; echo survived"]);
    let s = LocalSpaces::connect(&data()).await.unwrap();
    s.start(a, &slow).await.unwrap();
    drop(s);
    sleep(Duration::from_secs(62)).await;
    let s = LocalSpaces::connect(&data()).await.unwrap();
    let mut p = s.attach(a, &slow.id, 0).await.unwrap();
    let (o, st, _) = read(&mut p, |_| false).await;
    let ok = o == "survived\n";
    println!("{} | a job survives 60 s without any Windows program connected | {} {st:?}", if ok { "PASS" } else { "FAIL" }, o.trim());
    (!ok).then(|| "alone".into())
}

/// Free use of the lent power, and trouble while programs run.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the installed distribution Corevoy"]
async fn daily() {
    let s = LocalSpaces::connect(&data()).await.unwrap();
    let a = PeerId(format!("{}{}", new_id(), new_id()));
    let mut t = T { s, bad: vec![] };
    let r = tokio::spawn({ let a = a.clone(); async move { free_use(&mut t, &a).await; trouble(&mut t, &a).await; t.bad } }).await;
    let s = LocalSpaces::connect(&data()).await.unwrap();
    println!("test space deleted: {:?}", s.forget(&a, None).await);
    let bad = r.unwrap();
    assert!(bad.is_empty(), "failed: {bad:?}");
}
/// Types `lines` into a terminal and reads until the program ends.
async fn typed(t: &T, u: &PeerId, s: JobSpec, lines: &str) -> (String, Option<JobState>) {
    let s = JobSpec { interactive: true, ..s };
    t.s.start(u, &s).await.unwrap();
    let mut p = t.s.attach(u, &s.id, 0).await.unwrap();
    p.input.send(StreamFrame::In(lines.as_bytes().to_vec())).await.unwrap();
    // Installers may be quiet for a while.
    let (mut out, mut st) = (vec![], None);
    while let Ok(Some(f)) = timeout(Duration::from_secs(400), p.output.recv()).await { match f { StreamFrame::Out(b) => out.extend(b), StreamFrame::State(s) => st = Some(s), _ => {} } }
    (String::from_utf8_lossy(&out).replace('\r', ""), st)
}
async fn free_use(t: &mut T, a: &PeerId) {
    t.s.ensure(a, &limits(4, 3072, 8192, true)).await.unwrap();
    let p = ProjectId(new_id());
    t.put(a, &p, &[("sub/x.txt", b"x", false)]).await.unwrap();
    let (o, st) = typed(t, a, spec(&["bash", "-l"]), "pwd; echo path $PATH; nosuchthing; exit\n").await;
    t.is("open terminal (bash -l) without a project starts in the home folder; a typing mistake is no failure", o.contains("/home/dev\n") && o.contains("path /home/dev/.local/bin:") && st == Some(JobState::Done { exit_code: 127 }), format!("{o} {st:?}"));
    let (o, st) = typed(t, a, JobSpec { project: Some(p.clone()), cwd: "sub".into(), ..spec(&["bash", "-l"]) }, "pwd; ls; exit 0\n").await;
    t.is("open terminal in a folder of a project", o.contains(&format!("/projects/{}/sub\n", p.0)) && o.contains("x.txt") && st == Some(JobState::Done { exit_code: 0 }), format!("{o} {st:?}"));
    let (o, _) = t.sh(a, "for i in node npm npx python python3 pip git git-lfs gcc g++ make cmake ninja gdb curl wget ssh rsync vim nano tmux htop tree jq rg sqlite3 zip unzip java go cargo rustc docker podman pnpm yarn; do command -v $i >/dev/null && echo -n \"$i \" || echo -n \"[no $i] \"; done; node -v; python3 -V; gcc -dumpversion; git --version").await;
    println!("INFO | tools: {}", o.replace('\n', " | "));
    let (o, st) = t.sh(a, "set -e; cd ~; mkdir -p w; cd w; printf '#include <stdio.h>\nint main(){puts(\"c ok\");}' > a.c; gcc a.c -o a; ./a; printf '#include <iostream>\nint main(){std::cout<<\"cpp ok\"<<std::endl;}' > b.cc; g++ b.cc -o b; ./b; git clone -q --depth 1 https://github.com/octocat/Hello-World h; ls h; pip install -q cowsay; python -c 'import cowsay; print(\"pip ok\")'; npm i -g --silent typescript; tsc -v; pnpm -v; yarn -v").await;
    t.is("compilers, git, pip and npm packages work without administrator rights", o.contains("c ok") && o.contains("cpp ok") && o.contains("README") && o.contains("pip ok") && st == JobState::Done { exit_code: 0 }, format!("{o} {st:?}"));
    let (o, st) = t.sh(a, "set -e; cd ~; curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal >/dev/null 2>&1; cargo new -q r; cd r; cargo run -q; curl -fsSL https://go.dev/dl/go1.25.0.linux-amd64.tar.gz | tar xz -C ~; ~/go/bin/go version").await;
    t.is("own downloads into the home folder run (Rust, Go)", o.contains("Hello, world!") && o.contains("go version") && st == JobState::Done { exit_code: 0 }, format!("{o} {st:?}"));
    let (o, st) = t.sh(a, "set -e; mkdir -p ~/pw; cd ~/pw; npm init -y >/dev/null; npm i --silent playwright; npx playwright install chromium-headless-shell >/dev/null 2>&1; node -e \"(async()=>{const b=await require('playwright').chromium.launch();const p=await b.newPage();await p.goto('data:text/html,<title>browser ok</title>');console.log(await p.title());await b.close()})()\"").await;
    t.is("browser tests (Playwright, Chromium) run", o.contains("browser ok") && st == JobState::Done { exit_code: 0 }, format!("{o} {st:?}"));

    // --- Databases for tests.
    let sql = r#"psql "$DATABASE_URL" -Atc"#;
    let (o, st) = t.sh(a, &format!("with-db postgres redis -- bash -c '{sql} \"create extension vector; create table t(n int); insert into t values (41); select n + 1 from t\"; redis-cli -u $REDIS_URL set k v; redis-cli -u $REDIS_URL get k; exit 7'")).await;
    t.is("Postgres (with vectors) and Redis run for one command, its exit code comes back", o.contains("42") && o.contains("OK\nv") && matches!(st, JobState::Done { exit_code: 7 } | JobState::Failed { exit_code: Some(7), .. }), format!("{o} {st:?}"));
    let (o, st) = t.sh(a, &format!("with-db postgres -- bash -c '{sql} \"select 1 from t\"'; pgrep -a 'postgres|redis' ; ls -d /tmp/with-db.*")).await;
    t.is("the next database is empty, nothing stays behind", o.contains("does not exist") && !o.contains("bin/postgres") && o.contains("No such file"), format!("{o} {st:?}"));
    let (o, st) = t.sh(a, &format!("set -e; with-db --keep s postgres -- bash -c '{sql} \"create table k(n int); insert into k values (5)\"'; with-db --keep s postgres -- bash -c '{sql} \"select n * 2 from k\"; with-db --keep s postgres -- true || echo busy; with-db postgres -- bash -c \"echo port \\$PGPORT\"'")).await;
    t.is("a kept database stays, cannot be used twice, and a second one takes another port", o.contains("10") && o.contains("busy") && o.contains("port 5433") && st == JobState::Done { exit_code: 0 }, format!("{o} {st:?}"));

    // --- Claude Code and Codex: nothing is there before the user says yes. No sign-in here.
    for (name, home) in [("claude", ".local/bin/claude"), ("codex", ".npm-global/bin/codex")] {
        let (o, st) = t.job(a, spec(&[name, "--version"])).await;
        t.is(&format!("{name} without a terminal, not installed: a clear message, no waiting"), o.contains("not installed in this space yet") && matches!(st, JobState::Failed { exit_code: Some(127), .. }), format!("{o} {st:?}"));
        let (o, st) = typed(t, a, spec(&[name, "--version"]), "n\n").await;
        let (o2, _) = t.sh(a, &format!("ls ~/{home}")).await;
        t.is(&format!("{name}: the user is asked, no means no"), o.contains("Install it now?") && o.contains("Nothing was installed") && o2.contains("No such file") && matches!(st, Some(JobState::Failed { exit_code: Some(127), .. })), format!("{o} {st:?}"));
        let (o, st) = typed(t, a, spec(&[name, "--version"]), "y\n").await;
        let last = o.trim_end().lines().last().unwrap_or_default().to_string();
        t.is(&format!("{name}: after yes the official installer runs and the program starts"), st == Some(JobState::Done { exit_code: 0 }), format!("{last} {st:?}"));
        let (o, st) = t.job(a, JobSpec { project: Some(p.clone()), ..spec(&[name, "--version"]) }).await;
        t.is(&format!("{name}: it is there for later jobs"), o.contains('.') && st == JobState::Done { exit_code: 0 }, format!("{o} {st:?}"));
    }
}
async fn trouble(t: &mut T, a: &PeerId) {
    let ok = async |t: &T| timeout(Duration::from_secs(60), t.sh(a, "echo fine")).await.is_ok_and(|(o, st)| o == "fine\n" && st == JobState::Done { exit_code: 0 });
    // The helper that Windows talks to dies. Jobs do not depend on it.
    let long = spec(&["bash", "-c", "for i in $(seq 25); do echo $i; sleep 1; done"]);
    t.s.start(a, &long).await.unwrap();
    let mut view = t.s.attach(a, &long.id, 0).await.unwrap();
    read(&mut view, |o| o.contains("3\n")).await;
    root("pkill -KILL -f '^/opt/corevoy/ps-guest serve$'");
    let i = Instant::now();
    let (_, st, _) = read(&mut view, |_| false).await;
    let again = ok(t).await;
    t.is("the helper is killed: an open view goes on to the end, the job is not hurt, new jobs start", st == Some(JobState::Done { exit_code: 0 }) && again, format!("{st:?} after {:.1} s, new job {again}", i.elapsed().as_secs_f32()));
    // The process that looks after one job dies.
    let long = spec(&["sleep", "600"]);
    t.s.start(a, &long).await.unwrap();
    let mut view = t.s.attach(a, &long.id, 0).await.unwrap();
    root(&format!("pkill -KILL -f 'ps-guest supervise .* {}$'", long.id.0));
    let i = Instant::now();
    let (_, st, _) = read(&mut view, |_| false).await;
    sleep(Duration::from_secs(1)).await;
    let (left, _) = t.sh(a, "ps aux | grep -c '[s]leep 600'").await;
    let again = ok(t).await;
    t.is("the keeper of one job is killed: the job ends with a message, nothing stays behind, new jobs start", st.as_ref().is_some_and(JobState::ended) && left.trim() == "0" && again && i.elapsed().as_secs() < 30, format!("{st:?}, left {}, {:.1} s", left.trim(), i.elapsed().as_secs_f32()));
    // The container of the space dies.
    let long = spec(&["sleep", "601"]);
    t.s.start(a, &long).await.unwrap();
    let mut view = t.s.attach(a, &long.id, 0).await.unwrap();
    root("systemctl kill --signal=KILL 'corevoy-box-*'");
    let i = Instant::now();
    let (_, st, _) = read(&mut view, |_| false).await;
    let again = ok(t).await;
    t.is("the container is killed: its job ends with a message, the next job opens the space again", st.as_ref().is_some_and(JobState::ended) && again && i.elapsed().as_secs() < 60, format!("{st:?}, {:.1} s", i.elapsed().as_secs_f32()));
    // Full disk.
    let (o, st) = t.sh(a, "cat /dev/zero > ~/fill; echo code $?; echo x > ~/more || echo cannot").await;
    let i = Instant::now();
    let again = ok(t).await;
    t.is("full disk: the program gets an error, the space stays usable", o.contains("No space left on device") && st.ended() && again, format!("{o} {st:?}, new job {again} in {:.1} s", i.elapsed().as_secs_f32()));
    t.sh(a, "rm -f ~/fill ~/more").await;
    // Memory.
    let (o, st) = t.py(a, "b=[]\nwhile True: b.append(bytearray(50<<20))").await;
    t.is("too much RAM: the job ends with a message, the next one runs", matches!(&st, JobState::Failed { message, .. } if message.contains("RAM")) && ok(t).await, format!("{o} {st:?}"));
    // Our Ubuntu is stopped from outside while a program runs.
    let long = spec(&["sleep", "602"]);
    t.s.start(a, &long).await.unwrap();
    let mut view = t.s.attach(a, &long.id, 0).await.unwrap();
    wsl(&["--terminate", "Corevoy"]);
    let i = Instant::now();
    let (_, st, _) = read(&mut view, |_| false).await;
    let again = ok(t).await;
    t.is("our Ubuntu is stopped from outside: the job is Stopped with a message, the next job runs", matches!(st, Some(JobState::Stopped { .. })) && again, format!("{st:?}, {:.1} s in all", i.elapsed().as_secs_f32()));
}

/// Deletes spaces that a broken test run left behind: COREVOY_FORGET="key key".
#[tokio::test(flavor = "multi_thread")]
#[ignore = "deletes the spaces named in COREVOY_FORGET"]
async fn forget() {
    let s = LocalSpaces::connect(&data()).await.unwrap();
    for k in std::env::var("COREVOY_FORGET").unwrap_or_default().split_whitespace() {
        println!("space deleted: {k} {:?}", s.forget(&PeerId(k.into()), None).await);
    }
    println!("left: {}", root("cat /var/lib/corevoy/users.json; ls /var/lib/corevoy/spaces /var/lib/corevoy/jobs"));
}

/// From the setup to the removal, in a distribution with another name, next to the real one:
///   COREVOY_TEST_DISTRO=CorevoyLife LOCALAPPDATA=<an empty folder> \
///   cargo test -p ps-box --features fake --test real -- --ignored --nocapture whole_life
/// Nothing may be left at the end. Takes about 20 minutes, 11 of them only waiting.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and removes a distribution of its own"]
async fn whole_life() {
    let name = distro();
    let home = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Corevoy");
    assert!(cfg!(feature = "fake") && name != "Corevoy" && !home.join("corevoy.exe").exists(), "this would delete the real one");
    let before = wsl(&["-l", "-q"]);
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    tokio::spawn(async move { while let Some((t, p)) = rx.recv().await { println!("{p:3} % {t}"); } });
    LocalSpaces::install(&data(), None, tx).await.unwrap();
    let s = LocalSpaces::connect(&data()).await.unwrap();
    s.ready().await.unwrap();
    let (a, b) = (PeerId(format!("{}{}", new_id(), new_id())), PeerId(format!("{}{}", new_id(), new_id())));
    let mut t = T { s, bad: vec![] };
    t.is("the download is deleted", !data().join("download").exists(), "");
    let look = "ls /var/lib/corevoy/spaces | wc -l; grep -c '/home/\\|/var/lib/corevoy' /etc/passwd; losetup -l -n -O BACK-MAJ:MIN | grep -c \"$(mountpoint -d /)\"; pgrep -c pasta; pgrep -c conmon; ls /var/lib/corevoy/jobs | wc -l; grep -c /var/lib/corevoy/ /proc/mounts";
    let empty = root(look);
    let disk = || root("df --output=used -B1M / | tail -1").trim().parse::<u64>().unwrap();
    let start = disk();
    for u in [&a, &b] {
        t.s.ensure(u, &limits(2, 1024, 4096, false)).await.unwrap();
        let (o, st) = t.sh(u, "head -c 600M /dev/urandom > ~/big; echo made").await;
        t.is("a job writes 600 MB", matches!(st, JobState::Done { .. }) && o.contains("made"), format!("{o} {st:?}"));
    }
    println!("in use: {} | disk {} -> {} MB", root(look).trim().replace('\n', " "), start, disk());
    let forgot = t.s.forget(&a, None).await;
    t.is("one space is deleted, the other stays", forgot.is_ok() && root("ls /var/lib/corevoy/spaces | wc -l").trim() == "1", format!("{forgot:?} | {}", root(look).trim()));
    t.is("its disk space is free again", disk() < start + 900, format!("{} MB", disk()));
    println!("waiting for the rest of the space without a job");
    sleep(Duration::from_secs(690)).await;
    let r = root("pgrep -c pasta; pgrep -c conmon; grep -c /var/lib/corevoy/ /proc/mounts; losetup -l -n -O BACK-MAJ:MIN | grep -c \"$(mountpoint -d /)\"").trim().replace('\n', " ");
    t.is("a space without a job takes no memory", r == "0 0 0 0", &r);
    let (o, st) = t.sh(&b, "stat -c %s ~/big").await;
    t.is("it comes back with its files", matches!(st, JobState::Done { .. }) && o.trim() == "629145600", format!("{o} {st:?}"));
    let jobs = t.s.jobs().await;
    println!("jobs known there: {jobs:?}");
    let forgot = t.s.forget(&b, None).await;
    t.is("nothing is left of both", forgot.is_ok() && root(look) == empty, format!("{forgot:?} | {} | before {}", root(look).trim(), empty.trim()));
    drop(t.s);
    println!("worth a stop: {:?}", LocalSpaces::wasteful().await);
    let i = Instant::now();
    let rest = LocalSpaces::rest().await;
    println!("rest: {rest:?} after {:.0} s (false = another Ubuntu runs)", i.elapsed().as_secs_f32());
    let bad = &mut t.bad;
    if rest.is_err() || wsl(&["-l", "--running", "-q"]).lines().any(|l| l.trim() == name) { bad.push("the Ubuntu still runs".into()); }
    LocalSpaces::connect(&data()).await.unwrap().ready().await.unwrap();
    println!("starts again after the rest");
    // A setup that was cut off leaves a half download.
    std::fs::create_dir_all(data().join("download")).unwrap();
    std::fs::write(data().join("download/x.part"), "x").unwrap();
    LocalSpaces::remove(&data()).await.unwrap();
    LocalSpaces::remove(&data()).await.unwrap();
    let after = wsl(&["-l", "-q"]);
    assert!(!after.lines().any(|l| l.trim() == name), "ours must go: {after}");
    assert!(before.lines().filter(|b| b.trim() != name).all(|b| after.lines().any(|a| a == b)), "the others must stay: {after}");
    let menu = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("Microsoft/Windows/Start Menu");
    assert!(!menu.join("Programs").join(&name).exists() && !menu.join(format!("{name}.lnk")).exists(), "left in the start menu");
    assert!(!home.join("wsl").exists() && !data().join("download").exists());
    assert!(t.bad.is_empty(), "failed: {:?}", t.bad);
}

/// The Ubuntu on another disk than our own data. With one disk only: put LOCALAPPDATA on a letter made
/// with `subst`, then C: is the other one. Needs a name of its own like `whole_life`:
///   COREVOY_TEST_DISTRO=CorevoyDisk COREVOY_TEST_DISK=C: LOCALAPPDATA=S:\\ ... -- --ignored --nocapture other_disk
#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and removes a distribution of its own on another disk"]
async fn other_disk() {
    let (name, disk) = (distro(), std::env::var("COREVOY_TEST_DISK").unwrap());
    let home = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Corevoy");
    assert!(cfg!(feature = "fake") && name != "Corevoy" && !home.join("corevoy.exe").exists(), "this would delete the real one");
    let setup = async |disk: Option<&str>| {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move { while let Some((t, p)) = rx.recv().await { println!("{p:3} % {t}"); } });
        LocalSpaces::install(&data(), disk, tx).await
    };
    setup(Some(&disk)).await.unwrap();
    let dir = ps_core::pc::space_dir().unwrap();
    let file = dir.join("ext4.vhdx");
    println!("folder: {}", dir.display());
    println!("{}", String::from_utf8_lossy(&Command::new("icacls.exe").arg(&dir).output().unwrap().stdout));
    let mut t = T { s: LocalSpaces::connect(&data()).await.unwrap(), bad: vec![] };
    t.s.ready().await.unwrap();
    t.is("it is on the chosen disk, not next to our data", dir.starts_with(format!("{disk}\\")) && file.exists() && !home.join("wsl").exists(), dir.display());
    let u = PeerId(format!("{}{}", new_id(), new_id()));
    t.s.ensure(&u, &limits(2, 1024, 4096, false)).await.unwrap();
    let (o, st) = t.sh(&u, "echo kept > ~/x; cat ~/x").await;
    t.is("a job runs there", matches!(st, JobState::Done { .. }) && o.trim() == "kept", format!("{o} {st:?}"));
    t.is("a second setup keeps it", setup(None).await.is_ok() && ps_core::pc::space_dir().unwrap() == dir, "");
    t.is("the disk is not called missing", LocalSpaces::away().is_none(), "");

    // As if the disk is not connected: the chosen place is on a letter that does not exist. The file itself
    // cannot be moved away, Windows holds it as long as any other Ubuntu runs.
    let (note, none) = (ps_core::pc::place_file().unwrap(), "Q:");
    assert!(!std::path::Path::new("Q:\\").exists(), "this test needs a free letter Q");
    let real = std::fs::read_to_string(&note).unwrap();
    wsl(&["--terminate", &name]);
    // Windows knows the place too, and both must say the same: else it would not be ours.
    let known = |to: &str| {
        let o = Command::new("powershell.exe").args(["-NoProfile", "-Command", "Get-ChildItem HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Lxss | Where-Object { $_.GetValue('DistributionName') -eq $env:CV_NAME } | ForEach-Object { Set-ItemProperty $_.PSPath BasePath $env:CV_TO }"])
            .env("CV_NAME", &name).env("CV_TO", to).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    known("Q:\\Corevoy");
    std::fs::write(&note, "Q:\\Corevoy").unwrap();
    let (away, con, again) = (LocalSpaces::away(), LocalSpaces::connect(&data()).await.err(), setup(None).await.err());
    std::fs::write(&note, real).unwrap();
    known(&dir.to_string_lossy());
    println!("missing: {away:?} | connect: {con:?} | setup: {again:?}");
    t.is("a missing disk is noticed", away.as_deref() == Some(none) && con.is_some() && again.is_some(), "");
    t.is("no second Ubuntu is made", file.exists() && !home.join("wsl").exists(), "");
    t.s = LocalSpaces::connect(&data()).await.unwrap();
    t.s.ready().await.unwrap();
    let (o, st) = t.sh(&u, "cat ~/x").await;
    t.is("it comes back with its files", matches!(st, JobState::Done { .. }) && o.trim() == "kept", format!("{o} {st:?}"));

    std::fs::write(dir.join("not-ours.txt"), "x").unwrap();
    LocalSpaces::remove(&data()).await.unwrap();
    t.is("only our files are deleted there", !file.exists() && dir.join("not-ours.txt").exists(), "");
    std::fs::remove_file(dir.join("not-ours.txt")).unwrap();
    std::fs::remove_dir(&dir).unwrap();
    t.is("the choice is forgotten", ps_core::pc::space_dir().unwrap() == home.join("wsl"), "");
    assert!(!wsl(&["-l", "-q"]).lines().any(|l| l.trim() == name), "ours must go");
    assert!(t.bad.is_empty(), "failed: {:?}", t.bad);
}

/// An Ubuntu from before the databases (setup 2) gets the new programs while its spaces stay, also
/// with a job in the middle. Needs a name of its own like `whole_life`, and deletes everything at the end.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs a distribution of its own twice"]
async fn newer() {
    let name = distro();
    let home = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Corevoy");
    assert!(cfg!(feature = "fake") && name != "Corevoy" && !home.join("corevoy.exe").exists(), "this would delete the real one");
    let install = || async {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        tokio::spawn(async move { while let Some((t, p)) = rx.recv().await { println!("{p:3} % {t}"); } });
        let i = Instant::now();
        LocalSpaces::install(&data(), None, tx).await.unwrap();
        println!("INFO | set up in {:.0} s, {} MB in use", i.elapsed().as_secs_f32(), root("df --output=used -B1M / | tail -1").trim());
        let s = LocalSpaces::connect(&data()).await.unwrap();
        s.ready().await.unwrap();
        s
    };
    let a = PeerId(format!("{}{}", new_id(), new_id()));
    let mut t = T { s: install().await, bad: vec![] };
    t.is("a new one is not old", !LocalSpaces::old(), "");
    drop(t.s);
    // As 0.1.3 left it: another base without databases, and the older number.
    let o = root("set -e; systemctl stop 'corevoy-box-*' || true; cd /opt/corevoy; mv base/$(readlink base/current) base/0123456789ab; ln -sfn 0123456789ab base/current; rm -rf base/current/usr/local/bin/with-db base/current/usr/lib/postgresql base/current/usr/bin/redis-server; echo -n 2 > setup; echo made old");
    println!("INFO | {}", o.trim());
    t.s = LocalSpaces::connect(&data()).await.unwrap();
    t.s.ready().await.unwrap();
    t.is("setup 2 works on and is known as old", LocalSpaces::old(), "");
    t.s.ensure(&a, &limits(2, 2048, 8192, true)).await.unwrap();
    let (o, st) = t.sh(&a, "echo mine > ~/x; with-db postgres -- true").await;
    t.is("no databases there yet", matches!(st, JobState::Done { exit_code: 127 } | JobState::Failed { exit_code: Some(127), .. }), format!("{o} {st:?}"));
    let long = spec(&["bash", "-c", "for i in $(seq 100000); do [ -e ~/end ] && break; sleep 1; done; cat ~/x; echo long one done"]);
    t.s.start(&a, &long).await.unwrap();
    drop(t.s);
    t.s = install().await;
    t.is("it is new now", !LocalSpaces::old(), "");
    let (o, st) = t.sh(&a, "touch ~/end; cat ~/x").await;
    t.is("the files of the space stay", o.trim() == "mine", format!("{o} {st:?}"));
    let mut p = t.s.attach(&a, &long.id, 0).await.unwrap();
    let (o, st, _) = read(&mut p, |_| false).await;
    t.is("a job that ran during the update ends well", o.contains("mine") && o.contains("long one done") && st == Some(JobState::Done { exit_code: 0 }), format!("{o} {st:?}"));
    sleep(Duration::from_secs(3)).await;
    drop(t.s);
    // Old bases are cleared when the private Ubuntu starts. Only the one of this test is stopped here.
    wsl(&["--terminate", &name]);
    t.s = LocalSpaces::connect(&data()).await.unwrap();
    t.s.ready().await.unwrap();
    t.is("the old base goes when no job stands on it", !root("ls /opt/corevoy/base").contains("0123456789ab"), root("ls /opt/corevoy/base"));
    free_use(&mut t, &a).await;
    println!("INFO | {} MB in use", root("df --output=used -B1M / | tail -1").trim());
    t.s.forget(&a, None).await.unwrap();
    drop(t.s);
    LocalSpaces::remove(&data()).await.unwrap();
    assert!(!wsl(&["-l", "-q"]).lines().any(|l| l.trim() == name));
    assert!(t.bad.is_empty(), "failed: {:?}", t.bad);
}
