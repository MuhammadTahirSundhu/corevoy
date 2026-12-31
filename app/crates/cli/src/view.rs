//! Text output of `voy`. RAM in GB of 1024 MB as Windows shows it, disk in GB of 1000 MB.
use ps_core::{api::*, audit::Entry, types::*};
use std::time::{SystemTime, UNIX_EPOCH};

/// Text from other PCs must not control the terminal.
pub fn clean(s: &str) -> String { s.chars().filter(|c| !c.is_control()).take(400).collect() }
pub fn now() -> Time { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
fn ram(mib: u64) -> String { format!("{:.1} GB", mib as f64 / 1024.0) }
fn disk(mb: u64) -> String { format!("{:.0} GB", mb as f64 / 1000.0) }
fn power(p: &Power) -> String {
    let mut s = format!("{} threads, {} RAM", p.threads, ram(p.ram_mib));
    if p.vram_mib > 0 { s += &format!(", {} VRAM", ram(p.vram_mib)); }
    s
}
pub fn ago(t: Time) -> String {
    let d = now().saturating_sub(t);
    match d { 0..=59 => format!("{d} s"), 60..=3599 => format!("{} min", d / 60), 3600..=86_399 => format!("{} h", d / 3600), _ => format!("{} days", d / 86_400) }
}
fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let w: Vec<usize> = (0..head.len()).map(|i| rows.iter().map(|r| r[i].chars().count()).chain([head[i].len()]).max().unwrap_or(0)).collect();
    let line = |c: Vec<&str>| c.iter().zip(&w).map(|(t, w)| format!("{t:<w$}")).collect::<Vec<_>>().join("  ").trim_end().to_string();
    std::iter::once(line(head.to_vec())).chain(rows.iter().map(|r| line(r.iter().map(String::as_str).collect()))).collect::<Vec<_>>().join("\n")
}
pub fn state_text(s: &JobState) -> String {
    match s {
        JobState::Waiting { reason } => format!("waiting: {}", clean(reason)),
        JobState::Copying { sent_mb, total_mb } => format!("copying {sent_mb} of {total_mb} MB"),
        JobState::Running => "running".into(), JobState::Returning => "bringing files back".into(),
        JobState::Done { exit_code } => format!("done (exit code {exit_code})"),
        JobState::Failed { exit_code, message } => format!("failed{}: {}", exit_code.map_or(String::new(), |c| format!(" (exit code {c})")), clean(message)),
        JobState::Stopped { message } => format!("stopped: {}", clean(message)),
    }
}
pub fn status(s: &StateView) -> String {
    let p = &s.policy;
    let share = if !s.lend { "off (this PC only borrows)".into() } else if s.paused { "paused".into() } else if !p.enabled { "off".into() } else {
        format!("on, {} {}, {} RAM always stay yours", if p.mode == ShareMode::Automatic { "automatic, at most" } else { "limit" }, power(&p.max), ram(p.reserve_ram_mib)) };
    let on = s.pcs.iter().filter(|p| p.peer != s.me && p.online).count();
    // Names, not only numbers: it must be clear who gives and who uses.
    let list = |v: Vec<String>, empty: &str| if v.is_empty() { empty.to_string() } else { v.join("; ") };
    let using = list(s.jobs.iter().filter(|j| j.user == s.me && j.sharer.as_ref() != Some(&s.me) && !j.state.ended())
        .map(|j| match &j.sharer_name { Some(n) => format!("{} of {}", power(&j.spec.need), clean(n)), None => format!("a job waits for {}", power(&j.spec.need)) }).collect(), "nothing now");
    let giving = list(s.pcs.iter().filter(|p| p.peer == s.me).flat_map(|p| &p.jobs).filter(|j| j.user != s.me && !j.state.ended())
        .map(|j| format!("{} uses {}", clean(&j.person), power(&j.power))).collect(), "nobody now");
    let mut t = format!("{} ({})\nYour PC gives power:  {share}\nWho uses this PC:     {giving}\nYou use other PCs:    {using}\nOther PCs connected:  {on} of {}",
        clean(&s.pc_name), clean(&s.person), s.pcs.iter().filter(|p| p.peer != s.me).count());
    if let Some(a) = &s.direct.allowed {
        let name = s.pcs.iter().find(|p| p.peer == a.peer).map_or("another PC".into(), |p| clean(&p.name));
        let n = s.direct.uses.iter().filter(|u| u.here && u.ended.is_none()).count();
        t += &format!("\nUse of this whole PC:  allowed for {name}{}, {}", if a.agents { " and its AI agents" } else { "" }, if n > 0 { "in use now" } else { "not in use now" });
    }
    if s.conflicts > 0 { t += &format!("\nFiles changed on both PCs: {}", s.conflicts); }
    match &s.setup {
        SetupView::DiskAway { disk } if s.lend => t += &format!("\nDisk {} with the private Ubuntu is not here. Connect or unlock it. Nothing is deleted.", clean(disk)),
        SetupView::Ready { .. } => {}
        _ if s.lend => t += "\nThe closed space for sharing is not ready; open the Corevoy window.",
        _ => {}
    }
    t
}
pub fn pcs(s: &StateView, live: &MetricsEvent) -> String {
    let rows: Vec<Vec<String>> = s.pcs.iter().map(|p| {
        let m = live.pcs.iter().find(|(id, _)| *id == p.peer).map(|(_, m)| m).filter(|_| p.online || p.peer == s.me);
        let f = &p.facts;
        let none = || "-".to_string();
        vec![
            format!("{}{}", clean(&p.name), if p.peer == s.me { " (this PC)" } else { "" }), clean(&p.person), p.peer.0.chars().take(8).collect(),
            if p.peer == s.me || p.online { "on".into() } else { p.last_seen.map_or("off".into(), |t| format!("off for {}", ago(t))) },
            m.map_or_else(none, |m| format!("{:.0} % of {} threads", m.cpu_pct, f.threads)),
            m.map_or_else(none, |m| format!("{} of {}", ram(m.ram_used_mib), ram(f.ram_mib))),
            m.and_then(|m| m.gpu_pct).map_or_else(none, |g| format!("{g:.0} %")),
            m.map_or_else(none, |m| format!("{} free", disk(m.disk_free_mb))),
            if p.offer.sharing { power(&p.offer.free) } else { p.offer.why_not.as_deref().map_or("nothing".into(), |w| format!("nothing: {}", clean(w))) },
        ]
    }).collect();
    table(&["PC", "PERSON", "ID", "STATE", "PROCESSOR", "RAM USED", "GPU", "DISK", "FREE TO BORROW"], &rows)
}
pub fn jobs(s: &StateView, all: bool) -> String {
    let rows: Vec<Vec<String>> = s.jobs.iter().filter(|j| all || !j.state.ended()).map(|j| vec![
        j.spec.id.0.chars().take(8).collect(), clean(&j.spec.name), clean(&j.user_name), clean(j.sharer_name.as_deref().unwrap_or("-")), power(&j.spec.need), j.started.map_or("-".into(), ago), state_text(&j.state),
    ]).collect();
    if rows.is_empty() { return if all { "No jobs.".into() } else { "No job runs now. `voy jobs --all` shows older ones.".into() }; }
    table(&["JOB", "NAME", "USED BY", "RUNS ON", "POWER", "STARTED", "STATE"], &rows)
}
pub fn log(v: &[Entry]) -> String {
    if v.is_empty() { return "The log is empty.".into(); }
    let rows: Vec<Vec<String>> = v.iter().map(|e| vec![e.seq.to_string(), format!("{} ago", ago(e.at)), clean(&e.who), clean(&e.what), clean(&e.detail), if e.ok { "ok" } else { "refused or failed" }.into()]).collect();
    table(&["NR", "WHEN", "WHO", "WHAT", "DETAIL", "RESULT"], &rows)
}
