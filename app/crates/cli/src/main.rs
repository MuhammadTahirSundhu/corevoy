//! `voy.exe`: the command line of Corevoy.
use clap::{Args, Parser, Subcommand, ValueEnum};
use ps_cli::{client::{Client, Event}, direct::{self, What}, run::{self, find_pc, message, CALL}, setup, term, view, EXIT_OURS};
use ps_core::{api::*, audit, types::*};
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(name = "voy", version, about = "Corevoy: use the power of your other PCs, and share the power of this one.",
    after_help = "Exit codes: of `run` and `attach` the one of the command; 125 = Corevoy itself could not do it; 130 = stopped with Ctrl+C; 2 = wrong use.\nExamples:\n  voy run -- npm test\n  voy run --on \"Office PC\" --threads 8 --ram 12 -- cargo build\n  voy open claude --on \"Office PC\"\n  voy direct \"Office PC\" -- git status")]
struct Cli {
    /// Which background program to talk to (for tests)
    #[arg(long, global = true, default_value = "main", env = "COREVOY_INSTANCE", hide = true)]
    instance: String,
    /// Print JSON for other programs
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// Show in short what this PC gives and uses
    Status,
    /// Show all PCs: what they use now and what you can borrow
    Pcs,
    /// Show the jobs that run now
    Jobs { /** Also show jobs that ended */ #[arg(long)] all: bool },
    /// Run a command on another PC; its output and exit code come back here
    Run(RunArgs),
    /// Open the terminal of a running job. Ctrl+] leaves it
    Attach { /** Start of the job's id, from `voy jobs`. Not needed if only one job runs */ job: Option<String> },
    /// Start Claude or Codex on another PC, inside a closed space, and open it here
    Open { tool: Tool, #[command(flatten)] place: Place,
        /// Open the last conversation of this folder on that PC again, for example after that PC was restarted
        #[arg(long = "continue")] go_on: bool,
        /// Open this port of its programs as localhost on this PC, for example --port 3000 for a dev server
        #[arg(long = "port", value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))] ports: Vec<u16> },
    /// Use all of another PC of yours, like SSH: a terminal, or one command, or a file. Works only after you turned it on at that PC
    ///
    /// There is no closed space and there are no limits: it works with the real files of that PC. Both PCs write it into their log.
    Direct(DirectArgs),
    /// Say once that the owner of a PC may read what you send there: project files and AI sign-ins
    Trust { /** Name of the PC (or the start of its id) */ pc: String, /** Take it back: no more files go there */ #[arg(long)] undo: bool },
    /// Stop a job
    Stop { /** Start of the job's id. Not needed if only one of your jobs runs */ job: Option<String>, /** Stop all your jobs */ #[arg(long, conflicts_with = "job")] all: bool },
    /// Share the power of this PC, or stop sharing
    Share { #[command(subcommand)] what: Share },
    /// Show who did what on this PC
    Log { /** How many entries */ #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=1000))] limit: u32, /** Only this kind */ #[arg(long)] kind: Option<LogKind>, /** Check that nobody changed the log */ #[arg(long)] check: bool },
    /// Let an open Claude Code session send heavy commands to other PCs
    Hook { #[command(subcommand)] what: Hook },
    /// Let the coding agents of this PC (Claude Code, Codex, Cursor, ...) find and use Corevoy, or not
    Agents { #[command(subcommand)] what: Agents },
    /// Called by coding agents: tools for the power of your other PCs (Model Context Protocol)
    #[command(hide = true)] Mcp,
}
#[derive(Subcommand)]
enum Agents { /** They find it */ On, /** Take it out of all of them; open ones are refused */ Off, /** Show the agents that were found */ Status, /** For the uninstaller: only takes the entries out */ #[command(hide = true)] Clean }
#[derive(Args)]
struct Place {
    /// Name of the PC (or the start of its id). Without it the best PC is taken
    #[arg(long, value_name = "PC")] on: Option<String>,
    /// Folder of the project; it is added to Corevoy if it is new. Without it: the folder you are in
    #[arg(long, value_name = "DIR")] project: Option<PathBuf>,
}
#[derive(Args)]
struct RunArgs {
    #[command(flatten)] place: Place,
    /// Do not copy any files
    #[arg(long, conflicts_with = "project")] no_project: bool,
    /// Processor threads to reserve
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1024))] threads: Option<u32>,
    /// RAM to reserve, in GB
    #[arg(long, value_name = "GB", value_parser = gb)] ram: Option<f32>,
    /// Open this port of the program as localhost on this PC, for example --port 3000 for a dev server. Can be given more than once
    #[arg(long = "port", value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))] ports: Vec<u16>,
    /// Used by the Claude Code hook, only for commands that the hook moves: runs here if no other PC was asked to start it
    #[arg(long, hide = true)] hook: bool,
    /// The command and its arguments
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true, value_name = "COMMAND")] command: Vec<String>,
}
#[derive(Args)]
struct DirectArgs {
    /// Name of your other PC (or the start of its id)
    pc: String,
    /// Folder there to start in. Without it: your home folder there
    #[arg(long, value_name = "DIR")] folder: Option<String>,
    /// Bring this file here (whole path on that PC)
    #[arg(long, value_name = "FILE", conflicts_with_all = ["send", "command", "folder"])] get: Option<String>,
    /// Send this file of this PC there; needs --to
    #[arg(long, value_name = "FILE", requires = "to", conflicts_with_all = ["command", "folder"])] send: Option<PathBuf>,
    /// Folder for the file. With --get it is a folder here; without it: Downloads
    #[arg(long, value_name = "DIR", conflicts_with_all = ["command", "folder"])] to: Option<String>,
    /// With --send: replace a file with the same name
    #[arg(long, requires = "send")] replace: bool,
    /// The command, for the shell of that PC (PowerShell on Windows). Without it a terminal opens
    #[arg(last = true, value_name = "COMMAND")] command: Vec<String>,
}
fn gb(s: &str) -> std::result::Result<f32, String> { s.parse::<f32>().ok().filter(|v| (0.25..=4096.0).contains(v)).ok_or_else(|| "give a number of GB, for example 4".into()) }
#[derive(Clone, Copy, ValueEnum)]
enum Tool { Claude, Codex }
#[derive(Clone, Copy, ValueEnum)]
enum LogKind { Access, Job, Power, File, Problem }
#[derive(Subcommand)]
enum Share {
    /// Others may use this PC, within your limit
    On,
    /// Nobody may use this PC; running jobs of others are stopped
    Off { /** Let running jobs end first */ #[arg(long)] finish: bool },
    /// Set the most that others may use
    Limit {
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1024))] threads: Option<u32>,
        /// In GB
        #[arg(long, value_name = "GB", value_parser = gb)] ram: Option<f32>,
        /// Processor of the graphics card, in percent
        #[arg(long, value_name = "PERCENT", value_parser = clap::value_parser!(u8).range(0..=100))] gpu: Option<u8>,
        /// Give less by itself while you work, and more when you are away
        #[arg(long)] automatic: bool,
    },
}
#[derive(Subcommand)]
enum Hook {
    /// Called by Claude Code itself: reads its message from the standard input
    #[command(hide = true)] Claude,
    /// Called by Claude Code when a session starts and at each prompt
    #[command(hide = true)] Session,
    /// Turn it on for a project. Changes only .claude/settings.local.json there
    ///
    /// A command that one of your deny or ask rules for Bash or PowerShell names is never sent away. Corevoy
    /// reads these rules from the settings files and the policies of your organization. It cannot see rules that
    /// exist only in one session (claude --settings, --disallowedTools, or set for the session with /permissions):
    /// write such rules into a settings file.
    Enable { #[arg(long, value_name = "DIR", default_value = ".")] project: PathBuf },
    /// Turn it off again; your other settings stay
    Disable { #[arg(long, value_name = "DIR", default_value = ".")] project: PathBuf },
    /// Is it on for a project?
    Status { #[arg(long, value_name = "DIR", default_value = ".")] project: PathBuf },
}

fn main() {
    let cli = Cli::parse();
    let hook = matches!(cli.cmd, Cmd::Hook { what: Hook::Claude | Hook::Session });
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => { if !hook { eprintln!("voy: {e}"); } std::process::exit(if hook { 0 } else { EXIT_OURS }) }
    };
    let (json, code) = (cli.json, rt.block_on(go(cli)));
    let code = code.unwrap_or_else(|e| {
        if json { println!("{}", json!({ "error": e, "message": message(&e) })); } else { eprintln!("voy: {}", message(&e)); }
        EXIT_OURS
    });
    // Not `return`: a thread may still wait for keys.
    std::process::exit(code)
}
fn print(json: bool, v: impl serde::Serialize, text: impl FnOnce() -> String) -> Result<i32> {
    use std::io::Write;
    let t = if json { serde_json::to_string(&v).map_err(|e| PsError::Internal(e.to_string()))? } else { text() };
    // `| head` may have closed the pipe: no reason to fail loudly.
    let _ = writeln!(std::io::stdout(), "{t}");
    Ok(0)
}
/// Job by the start of its id; None = the only one that fits.
fn pick<'a>(s: &'a StateView, id: Option<&str>, fits: impl Fn(&JobView) -> bool) -> Result<&'a JobView> {
    let v: Vec<&JobView> = s.jobs.iter().filter(|j| match id { Some(i) => j.spec.id.0.starts_with(&i.to_lowercase()), None => fits(j) }).collect();
    match v[..] {
        [j] => Ok(j),
        [] => Err(PsError::NotFound(if id.is_some() { "no job with this id; see `voy jobs --all`" } else { "no job runs now" }.into())),
        _ => Err(PsError::BadInput("more than one job fits; give more of its id, see `voy jobs`".into())),
    }
}

async fn go(cli: Cli) -> Result<i32> {
    let (instance, json) = (cli.instance.as_str(), cli.json);
    let connect = || Client::connect(instance, Duration::from_secs(2));
    match cli.cmd {
        Cmd::Hook { what } => hook(instance, json, what).await,
        Cmd::Mcp => ps_cli::mcp::serve(instance).await,
        Cmd::Agents { what } => agents(instance, json, what).await,
        Cmd::Run(a) => Ok(run::run(instance, run::Opts { on: a.place.on, project: a.place.project, no_project: a.no_project, threads: a.threads, ram_gb: a.ram, ports: a.ports, hook: a.hook, json, argv: a.command }).await),
        Cmd::Status => { let s: StateView = connect().await?.call(&Request::GetState, CALL).await?; print(json, &s, || view::status(&s)) }
        Cmd::Jobs { all } => {
            let s: StateView = connect().await?.call(&Request::GetState, CALL).await?;
            let v: Vec<&JobView> = s.jobs.iter().filter(|j| all || !j.state.ended()).collect();
            print(json, &v, || view::jobs(&s, all))
        }
        Cmd::Pcs => {
            let mut c = connect().await?;
            let s: StateView = c.call(&Request::Subscribe, CALL).await?;
            // Live numbers come once a second.
            let live = tokio::time::timeout(Duration::from_millis(1500), async { loop { match c.event().await { Ok(Event::Metrics(m)) => break m, Ok(_) => {} Err(_) => std::future::pending().await } } }).await.unwrap_or(MetricsEvent { pcs: vec![] });
            print(json, json!({ "pcs": s.pcs, "metrics": live.pcs }), || view::pcs(&s, &live))
        }
        Cmd::Attach { job } => {
            let mut c = connect().await?;
            let s: StateView = c.call(&Request::GetState, CALL).await?;
            let id = pick(&s, job.as_deref(), |j| !j.state.ended() && j.user == s.me)?.spec.id.clone();
            Ok(term::attach(&mut c, &id).await)
        }
        Cmd::Open { tool, place, go_on, ports } => {
            let mut c = connect().await?;
            let s: StateView = c.call(&Request::Subscribe, CALL).await?;
            let (name, tool) = match tool { Tool::Claude => ("claude", AiTool::Claude), Tool::Codex => ("codex", AiTool::Codex) };
            let sharer = place.on.as_deref().map(|n| find_pc(&s, n)).transpose()?;
            let (project, cwd) = run::project(&mut c, &s, place.project.as_deref()).await?;
            let id: JobId = c.call(&Request::StartJob { name: name.into(), kind: JobKind::Agent, project: Some(project), argv: tool.argv(go_on), need: None, sharer, interactive: true, tool: Some(tool), ports, frames: None, cwd: Some(cwd).filter(|c| !c.is_empty()), with_client: None }, Duration::from_secs(60)).await?;
            if json { return print(true, json!({ "job": id }), String::new); }
            term::wait_running(&mut c, &id).await?;
            let mut c = connect().await?; // a fresh connection, without the events of the start
            Ok(term::attach(&mut c, &id).await)
        }
        Cmd::Direct(a) => {
            let what = match (a.get, a.send, a.to) {
                (Some(path), _, to) => What::Get { path, to: to.map(PathBuf::from) },
                (_, Some(path), Some(to)) => What::Send { path, to, replace: a.replace },
                (None, None, Some(_)) => return Err(PsError::BadInput("--to goes with --get or --send".into())),
                _ if a.command.is_empty() => What::Terminal,
                _ => What::Command(a.command),
            };
            direct::direct(connect().await?, &a.pc, a.folder, what, json).await
        }
        Cmd::Trust { pc, undo } => {
            let mut c = connect().await?;
            let s: StateView = c.call(&Request::GetState, CALL).await?;
            let peer = find_pc(&s, &pc)?;
            c.call::<serde_json::Value>(&Request::AgreePc { peer: peer.clone(), yes: !undo }, CALL).await?;
            print(json, json!({ "pc": peer, "agreed": !undo }), || if undo { format!("No more files go to \"{}\". Delete what is there in the Corevoy window.", view::clean(&pc)) } else { format!("Files may go to \"{}\" now. Its owner can read them. Take it back with: voy trust \"{0}\" --undo", view::clean(&pc)) })
        }
        Cmd::Stop { job, all } => {
            let mut c = connect().await?;
            let s: StateView = c.call(&Request::GetState, CALL).await?;
            let mine = |j: &JobView| !j.state.ended() && j.user == s.me;
            let v: Vec<JobId> = if all { s.jobs.iter().filter(|j| mine(j)).map(|j| j.spec.id.clone()).collect() } else { vec![pick(&s, job.as_deref(), mine)?.spec.id.clone()] };
            for id in &v { c.call::<Value>(&Request::StopJob { job: id.clone() }, CALL).await?; }
            print(json, json!({ "stopped": v }), || format!("Stopped: {}", v.iter().map(|i| i.0.chars().take(8).collect()).collect::<Vec<String>>().join(", ")))
        }
        Cmd::Share { what } => share(connect().await?, json, what).await,
        Cmd::Log { limit, kind, check } => {
            let mut c = connect().await?;
            if check {
                let r: AuditCheck = c.call(&Request::CheckAudit, Duration::from_secs(60)).await?;
                print(json, &r, || match r.first_bad { None if r.ok => format!("The log is complete and unchanged ({} entries).", r.entries), Some(n) => format!("The log was changed at entry {n}."), None => "The log was changed.".into() })?;
                return Ok(i32::from(!r.ok));
            }
            let kind = kind.map(|k| match k { LogKind::Access => audit::Kind::Access, LogKind::Job => audit::Kind::Job, LogKind::Power => audit::Kind::Power, LogKind::File => audit::Kind::File, LogKind::Problem => audit::Kind::Problem });
            let v: Vec<audit::Entry> = c.call(&Request::ListAudit { kind, before: None, limit }, CALL).await?;
            print(json, &v, || view::log(&v))
        }
    }
}

async fn share(mut c: Client, json: bool, what: Share) -> Result<i32> {
    let s: StateView = c.call(&Request::GetState, CALL).await?;
    let mut p = s.policy.clone();
    match what {
        Share::On => {
            if !s.lend { c.call::<Value>(&Request::SetRoles { borrow: s.borrow, lend: true }, CALL).await?; }
            p.enabled = true;
            c.call::<Value>(&Request::SetPolicy { policy: p }, CALL).await?;
            if s.paused { c.call::<Value>(&Request::Resume, CALL).await?; }
        }
        Share::Off { finish } => {
            // Pause ends or keeps the jobs of others as asked; then sharing is really off.
            c.call::<Value>(&Request::Pause { finish, until: None }, CALL).await?;
            if !finish { p.enabled = false; c.call::<Value>(&Request::SetPolicy { policy: p }, CALL).await?; }
        }
        Share::Limit { threads, ram, gpu, automatic } => {
            if threads.is_none() && ram.is_none() && gpu.is_none() && !automatic { return Err(PsError::BadInput("give at least one of --threads, --ram, --gpu, --automatic".into())); }
            if let Some(t) = threads { p.max.threads = t; }
            if let Some(r) = ram { p.max.ram_mib = (r * 1024.0) as u64; }
            if let Some(g) = gpu { p.gpu_pct = g; }
            p.mode = if automatic { ShareMode::Automatic } else { ShareMode::Fixed };
            c.call::<Value>(&Request::SetPolicy { policy: p }, CALL).await?;
        }
    }
    let s: StateView = c.call(&Request::GetState, CALL).await?;
    print(json, json!({ "lend": s.lend, "paused": s.paused, "policy": s.policy }), || view::status(&s))
}

async fn agents(instance: &str, json: bool, what: Agents) -> Result<i32> {
    if matches!(what, Agents::Clean) {
        let v = ps_cli::agents::Home::of_user().map(|h| ps_cli::agents::sync(&h, None)).unwrap_or_default();
        return print(json, &v, || "Corevoy is taken out of the coding agents.".into());
    }
    let mut c = Client::connect(instance, Duration::from_secs(2)).await?;
    let mut s: StateView = c.call(&Request::GetState, CALL).await?;
    if !matches!(what, Agents::Status) {
        s.settings.agents = matches!(what, Agents::On);
        c.call::<Value>(&Request::SetSettings { settings: s.settings }, Duration::from_secs(30)).await?;
        s = c.call(&Request::GetState, CALL).await?;
    }
    print(json, json!({ "on": s.settings.agents, "agents": s.agents }), || {
        let rows = s.agents.iter().map(|a| format!("\n  {}: {}", a.name, match &a.problem { Some(p) => view::clean(p), None if a.added => "finds Corevoy".into(), None => "does not find Corevoy".into() }));
        format!("Coding agents: {}{}", if s.settings.agents { "on" } else { "off" }, if s.agents.is_empty() { "\n  none found on this PC".into() } else { rows.collect::<String>() })
    })
}
async fn hook(instance: &str, json: bool, what: Hook) -> Result<i32> {
    match what {
        Hook::Claude | Hook::Session => {
            use std::io::{Read, Write};
            let mut text = String::new();
            // Any problem: say nothing, so Claude Code goes on as without us.
            if std::io::stdin().take(8 << 20).read_to_string(&mut text).is_ok() {
                let a = if matches!(what, Hook::Session) { ps_cli::hook::session(&text, instance).await } else { ps_cli::hook::claude(&text, instance).await };
                if let Some(a) = a { let _ = writeln!(std::io::stdout(), "{a}"); }
            }
            Ok(0)
        }
        Hook::Enable { project } => {
            let exe = std::env::current_exe().map_err(|e| PsError::Internal(e.to_string()))?;
            setup::enable(&project, &exe, instance)?;
            // The hook speaks only in projects that Corevoy knows.
            let known = match Client::connect(instance, Duration::from_secs(1)).await {
                Ok(mut c) => c.call::<StateView>(&Request::GetState, CALL).await.ok().map(|s| ps_cli::project_of(&s.projects, &project).is_some()),
                Err(_) => None,
            };
            print(json, json!({ "on": true, "project_known": known }), || format!("On for this project. An open Claude Code session sees it after some seconds, without a restart.\nDo not commit .claude/settings.local.json: it holds a path of this PC.{}",
                match known { Some(true) => "", Some(false) => "\nThis folder is not yet a project in Corevoy: add it in the window, else nothing is sent.", None => "\nCorevoy is not running now; until it runs, all commands stay on this PC." }))
        }
        Hook::Disable { project } => { setup::disable(&project)?; print(json, json!({ "on": false }), || "Off for this project.".into()) }
        Hook::Status { project } => { let on = setup::is_on(&project); print(json, json!({ "on": on }), || if on { "On for this project." } else { "Off for this project." }.into()) }
    }
}
