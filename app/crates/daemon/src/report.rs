//! "Copy report": facts that help to find a fault, without names, paths, addresses or work.
use crate::{app::App, logfile, state::*};
use ps_core::{audit::Kind, types::*};
use std::{fmt::Write, sync::Arc};

pub async fn make(app: &Arc<App>) -> Result<String> {
    let dir = app.cfg.data.join("log");
    app.hub
        .read(move |s| {
            let mut t = String::new();
            let f = &s.facts;
            let _ = writeln!(t, "Corevoy {VERSION}");
            let _ = writeln!(t, "PC: {} threads, {} MiB RAM, {} MB disk free", f.threads, f.ram_mib, s.metrics.disk_free_mb);
            let _ = writeln!(t, "Use power: {}, share power: {}, paused: {}", s.meta.borrow, s.meta.lend, s.meta.paused);
            let _ = writeln!(t, "Place for spaces ready: {}, limit: {:?}, reason: {:?}", s.spaces_ready, s.limit, s.why_not);
            let _ = writeln!(t, "Groups: {}, other PCs: {}, on: {}", s.trust.groups().count(), s.known_peers().len(), s.peers.values().filter(|p| p.online).count());
            let _ = writeln!(t, "My jobs: {}, jobs of others: {}, projects: {}", s.jobs.len(), s.shared.len(), s.projects.len());
            for j in s.jobs.values().filter(|j| j.phase != Phase::Ended || matches!(j.state, JobState::Failed { .. })).take(20) {
                let _ = writeln!(t, "Job {}: {:?}, {:?}", short(&j.spec.id.0), j.spec.kind, j.phase);
            }
            let _ = writeln!(t, "\nLast problems:");
            for e in s.store.audit_page(Some(Kind::Problem), None, 20)? {
                let _ = writeln!(t, "{} {}", e.at, e.what);
            }
            let _ = writeln!(t, "\nTechnical log:\n{}", logfile::last_lines(&dir, 200));
            Ok(clean(&t, &secrets(s)))
        })
        .await
}
fn short(id: &str) -> &str {
    id.get(..6).unwrap_or("?")
}
/// Everything of this PC that must not be in the text.
fn secrets(s: &State) -> Vec<(String, &'static str)> {
    let mut v = vec![(s.meta.person.clone(), "<person>"), (s.meta.pc_name.clone(), "<pc>")];
    for var in ["USERPROFILE", "USERNAME", "COMPUTERNAME", "HOME", "USER"] {
        v.extend(std::env::var(var).ok().map(|x| (x, "<me>")));
    }
    for p in s.projects.values() {
        v.push((p.path.to_string_lossy().into_owned(), "<project>"));
        v.push((p.name.clone(), "<project>"));
    }
    for p in s.known_peers() {
        v.push((s.person_of(&p), "<person>"));
        v.push((s.pc_name(&p), "<pc>"));
    }
    v.extend(s.trust.groups().map(|r| (r.name.clone(), "<group>")));
    v.extend(s.jobs.values().map(|j| (j.spec.name.clone(), "<job>")));
    v.retain(|(x, _)| x.chars().count() >= 3);
    // Long ones first, so a name inside a path does not leave the rest of the path.
    v.sort_by_key(|(x, _)| std::cmp::Reverse(x.len()));
    v
}
/// Removes the given texts, then everything that looks like an address, a mail address or a key.
fn clean(text: &str, secrets: &[(String, &'static str)]) -> String {
    let mut t = text.to_string();
    for (s, with) in secrets {
        t = replace_any_case(&t, s, with);
    }
    let sep = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | ',' | '=' | '<' | '>' | '[' | ']' | '{' | '}' | ';');
    let mut out = String::with_capacity(t.len());
    for piece in t.split_inclusive(sep) {
        let word = piece.trim_end_matches(sep);
        out.push_str(replace_word(word).unwrap_or(word));
        out.push_str(&piece[word.len()..]);
    }
    out
}
fn replace_word(w: &str) -> Option<&'static str> {
    let core = w.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?'));
    let is_ip = |x: &str| x.parse::<std::net::IpAddr>().is_ok() || x.parse::<std::net::SocketAddr>().is_ok();
    let ip = is_ip(core) || is_ip(w);
    let hex = core.len() >= 16 && core.bytes().all(|b| b.is_ascii_hexdigit());
    let path = core.contains(":\\") || core.contains(":/") || core.starts_with("\\\\");
    let secret = core.len() >= 24 && core.bytes().any(|b| b.is_ascii_digit()) && core.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+/=".contains(&b));
    match () {
        () if ip => Some("<address>"),
        () if core.contains('@') => Some("<mail>"),
        () if path => Some("<path>"),
        () if hex || secret || core.starts_with("sk-") => Some("<number>"),
        () => None,
    }
}
fn replace_any_case(text: &str, what: &str, with: &str) -> String {
    let (low, find) = (text.to_ascii_lowercase(), what.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(i) = low[at..].find(&find) {
        out.push_str(&text[at..at + i]);
        out.push_str(with);
        at += i + find.len();
    }
    out + &text[at..]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn nothing_private_is_left() {
        let t = "Ann at C:\\Users\\ann\\shop said hi from 192.168.1.5:443 [::1] ann@x.org key sk-ant-REDACTED id 0123456789abcdef0123 ok 5 threads";
        let c = clean(t, &[("C:\\Users\\ann\\shop".into(), "<project>"), ("Ann".into(), "<person>")]);
        for bad in ["nn", "shop", "192", "::1", "x.org", "sk-ant", "0123"] {
            assert!(!c.contains(bad), "{bad} in {c}");
        }
        assert!(c.ends_with("ok 5 threads"));
    }
}
