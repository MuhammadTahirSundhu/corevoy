//! Prints facts and three readings, with the time each reading takes.
#[cfg(windows)]
fn main() {
    println!("{:#?}\n{:#?}\nWSL {:?}, restart waits: {}, idle {} s", ps_metrics::facts(), ps_metrics::check_pc(), ps_metrics::wsl_version(), ps_metrics::restart_planned(), ps_metrics::idle_secs());
    let mut m = ps_metrics::Meter::new();
    for _ in 0..std::env::args().nth(1).and_then(|n| n.parse().ok()).unwrap_or(3) {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let t = std::time::Instant::now();
        let r = m.read();
        println!("{:.1} ms {r:?}", t.elapsed().as_secs_f32() * 1000.0);
    }
}
#[cfg(not(windows))]
fn main() {}
