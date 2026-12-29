//! Answers the service of the PC over stdin and stdout (on a Linux PC both are our socket).
use super::{jobs, setup, space::Spaces, sys::*};
use ps_core::{peer::StreamFrame, types::*};
use ps_guest::{mux::{Mux, Stream}, proto::{Msg, Req, Resp, MAX_BLOB, MAX_MANIFEST, VERSION}};
use std::{fs::File, net::{Ipv4Addr, Ipv6Addr, SocketAddr}, os::fd::AsFd, sync::Arc, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream};

pub async fn run() -> Result<()> {
    if !rustix::process::geteuid().is_root() { return Err(PsError::NotAllowed("Only root can run this.".into())); }
    let build = blake3::hash(&std::fs::read("/proc/self/exe").map_err(int)?).to_hex().to_string();
    let (mux, mut reqs) = Mux::start(tokio::io::stdin(), tokio::io::stdout());
    let ready = setup::version();
    // The walls stand before the first request, or nothing is served.
    let sp = if (ps_guest::proto::OLDEST_SETUP..=ps_guest::proto::SETUP_VERSION).contains(&ready) { Some(Spaces::open().await?) } else { None };
    if let Some(s) = sp.clone() {
        tokio::spawn(async move {
            // Someone else may flush the shared firewall: it must be back within seconds.
            let mut n = 0u64;
            loop {
                n += 1;
                tokio::time::sleep(Duration::from_secs(5)).await;
                if let Err(e) = s.walls().await { eprintln!("the network walls could not be checked: {e}"); }
                if n.is_multiple_of(4) { s.rest().await; }
            }
        });
    }
    loop {
        let next = tokio::select! { r = reqs.recv() => r, () = mux.ended() => None };
        let Some((req, st)) = next else { return Ok(()) };
        let (sp, build) = (sp.clone(), build.clone());
        tokio::spawn(async move {
            let tx = st.tx.clone();
            let r = match (req, sp) {
                (Req::Hello { block }, sp) => async {
                    if let Some(s) = sp { s.block(block).await?; }
                    st.tx.reply(Ok(Resp::Hello { version: VERSION, build, setup: ready })).await
                }.await,
                (req, Some(s)) => answer(s, req, st).await,
                _ => Err(PsError::NotReady("The place for closed spaces is not prepared yet.".into())),
            };
            if let Err(e) = r { let _ = tx.reply(Err(e)).await; }
        });
    }
}

async fn answer(s: Arc<Spaces>, req: Req, st: Stream) -> Result<()> {
    let r = match req {
        Req::Ensure { user, limits } => { s.ensure(&user, limits).await?; Resp::Ok }
        Req::SetLimits { user, limits } => { s.set_limits(&user, limits).await?; Resp::Ok }
        Req::SetTotal { total } => { s.set_total(&total).await?; Resp::Ok }
        Req::PutBlob { len, .. } if len > MAX_BLOB => return Err(PsError::BadInput("A file is larger than 2 GB.".into())),
        Req::Place { len, .. } if len > MAX_MANIFEST => return Err(PsError::BadInput("The list of files is too large.".into())),
        Req::Missing { ref user, .. } | Req::PutBlob { ref user, .. } | Req::GetBlob { ref user, .. } | Req::WipeSecrets { ref user } => return files(&s, &user.clone(), req, st).await,
        Req::Place { ref user, ref project, .. } | Req::Manifest { ref user, ref project } => { ps_guest::check::project(project)?; return files(&s, &user.clone(), req, st).await }
        Req::Forget { user, project: None } => { s.forget(&user).await?; Resp::Ok }
        Req::Forget { ref user, project: Some(ref p) } => {
            ps_guest::check::project(p)?;
            let Ok(sp) = s.get(user).await else { return st.tx.reply(Ok(Resp::Ok)).await };
            for j in jobs::all(&sp) {
                if j.meta().is_ok_and(|m| m.project.as_ref() == Some(p)) { jobs::stop(&j).await?; let _ = std::fs::remove_dir_all(&j.dir); }
            }
            return files(&s, &user.clone(), req, st).await;
        }
        Req::Start { user, spec } => {
            ps_guest::check::spec(&spec)?;
            let sp = s.ready(&user).await?;
            // Empty folders are not in the list of files, so the folder may be missing.
            if let Some(project) = spec.project.clone() { folder(&s, &user, project, spec.cwd.clone()).await?; }
            s.walls().await?;
            jobs::start(&sp, &spec).await?;
            keep_alive();
            Resp::Ok
        }
        Req::Attach { user, job, from } => return jobs::attach(jobs::get(&s.get(&user).await?, &job)?, from, st).await,
        Req::Stop { user, job } => { jobs::stop(&jobs::get(&s.get(&user).await?, &job)?).await?; Resp::Ok }
        Req::Status { user, job } => Resp::Status(jobs::get(&s.get(&user).await?, &job)?.state()?),
        Req::Tunnel { user, job, port } => return tunnel(&s, &user, &job, port, st).await,
        Req::Usage => Resp::Usage(s.usage().await),
        Req::Jobs => Resp::Jobs(s.running().await),
        Req::Clean => Resp::Freed(s.clean().await?),
        Req::Hello { .. } => Resp::Ok,
        Req::Folder { .. } => return Err(PsError::BadInput("Not for this program.".into())),
    };
    st.tx.reply(Ok(r)).await
}
async fn files(s: &Spaces, user: &PeerId, req: Req, st: Stream) -> Result<()> { jobs::pass(&s.files(user).await?, req, st).await }

async fn folder(s: &Spaces, user: &PeerId, project: ProjectId, cwd: String) -> Result<()> {
    let mut st = s.files(user).await?.open(Req::Folder { user: user.clone(), project, cwd })?;
    match tokio::time::timeout(Duration::from_secs(60), st.rx.recv()).await { Ok(Some(Msg::Reply(r))) => r.map(|_| ()), _ => Err(int("The file helper does not answer.")) }
}

fn keep_alive() {
    use std::process::{Command, Stdio};
    let r = Command::new(SELF).arg("keepalive").env_clear().current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    // Waits in a thread so that no dead process stays behind.
    match r { Ok(mut c) => { std::thread::spawn(move || c.wait()); } Err(e) => eprintln!("keepalive: {e}") }
}

/// A connection to a port inside the user's own container, and to nothing else: the socket is
/// made in the network namespace of that container.
async fn tunnel(s: &Spaces, user: &PeerId, job: &JobId, port: u16, mut st: Stream) -> Result<()> {
    let sp = s.get(user).await?;
    let j = jobs::get(&sp, job)?;
    if !j.meta()?.ports.contains(&port) { return Err(PsError::NotAllowed("This port was not asked for when the job started.".into())); }
    if j.state()?.ended() { return Err(PsError::NotFound("The job has ended.".into())); }
    let ns = File::open(format!("/proc/{}/ns/net", sp.init()?)).map_err(int)?;
    if same(&ns, &File::open("/proc/self/ns/net").map_err(int)?)? { return Err(int("The space has no network of its own.")); }
    let c = tokio::task::spawn_blocking(move || connect(&ns, port)).await.map_err(int)??;
    c.set_nonblocking(true).map_err(int)?;
    let c = TcpStream::from_std(c).map_err(int)?;
    let _ = c.set_nodelay(true);
    let (mut r, mut w) = c.into_split();
    st.tx.reply(Ok(Resp::Ok)).await?;
    let up = tokio::spawn(async move {
        while let Some(m) = st.rx.recv().await {
            match m { Msg::Frame(StreamFrame::In(b)) => if w.write_all(&b).await.is_err() { break }, Msg::Frame(StreamFrame::InEnd) => { let _ = w.shutdown().await; } _ => {} }
        }
    });
    let mut b = vec![0u8; 32 << 10];
    loop {
        let n = tokio::select! { n = r.read(&mut b) => n, () = st.tx.closed() => break };
        match n { Ok(n @ 1..) => if st.tx.send(Msg::Frame(StreamFrame::Out(b[..n].to_vec()))).await.is_err() { break }, _ => { let _ = st.tx.send(Msg::Frame(StreamFrame::Exit(0))).await; break } }
    }
    up.abort();
    Ok(())
}
fn same(a: &File, b: &File) -> Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (a.metadata().map_err(int)?, b.metadata().map_err(int)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}
/// On a thread of its own that ends afterwards, so no other work ever runs in that namespace.
fn connect(ns: &File, port: u16) -> Result<std::net::TcpStream> {
    std::thread::scope(|t| t.spawn(|| {
        rustix::thread::move_into_link_name_space(ns.as_fd(), Some(rustix::thread::LinkNameSpaceType::Network)).map_err(int)?;
        for a in [SocketAddr::from((Ipv4Addr::LOCALHOST, port)), SocketAddr::from((Ipv6Addr::LOCALHOST, port))] {
            if let Ok(c) = std::net::TcpStream::connect_timeout(&a, Duration::from_secs(5)) { return Ok(c); }
        }
        Err(PsError::NotReachable(format!("Nothing answers on port {port} in the space.")))
    }).join().map_err(|_| int("the connection thread failed"))?)
}
