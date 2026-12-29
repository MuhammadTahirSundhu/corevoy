//! The owner's side: measuring this PC and moving the limit.
use crate::{
    app::{blocking, App},
    state::*,
};
use ps_core::{api::*, audit::Kind, policy::HostNow, types::*};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};

const HOT_C: f32 = 92.0;
const COOL_C: f32 = 82.0;

/// Numbers from a file instead of the real ones, for tests of heat, battery and so on:
/// `{"hour": 3, "metrics": {...}, "facts": {...}, "clock": -3600}`.
fn fake_host(app: &App, m: PcMetrics, f: &mut PcFacts, hour: &mut u8, clock: &mut crate::clock::Clock) -> PcMetrics {
    let Some(p) = &app.cfg.fake_host else { return m };
    let Some(over) = std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { return m };
    let merge = |v: serde_json::Result<serde_json::Value>, key: &str| {
        let mut v = v.ok()?;
        v.as_object_mut()?.extend(over.get(key)?.as_object()?.clone());
        Some(v)
    };
    clock.move_by(over.get("clock").and_then(|c| c.as_i64()).unwrap_or(0));
    if let Some(h) = over.get("hour").and_then(|h| h.as_u64()) {
        *hour = h as u8;
    }
    if let Some(n) = merge(serde_json::to_value(&*f), "facts").and_then(|v| serde_json::from_value(v).ok()) {
        *f = n;
    }
    merge(serde_json::to_value(&m), "metrics").and_then(|v| serde_json::from_value(v).ok()).unwrap_or(m)
}

/// What the log was told last, so it gets every new reason, but sizes at most once a minute.
#[derive(Default)]
struct Told {
    last: Option<(u32, Option<String>)>,
    at: Time,
}

/// Reads the numbers of this PC and moves the limit. Every second only while someone looks or
/// works here.
pub async fn run(app: Arc<App>) -> Result<()> {
    let mut meter = blocking(|| Ok(ps_metrics::Meter::new())).await?;
    let mut last = Instant::now();
    let mut told = Told::default();
    loop {
        let m;
        (m, meter) = blocking(move || Ok((meter.read(), meter))).await?;
        let dt = std::mem::replace(&mut last, Instant::now()).elapsed().as_secs_f32();
        let app2 = app.clone();
        let (pause, moved);
        (pause, moved, told) = app
            .hub
            .read(move |s| {
                let (mut hour, _) = crate::os::local_hour_day();
                let mut facts = s.facts.clone();
                let m = fake_host(&app2, m, &mut facts, &mut hour, &mut s.clock);
                let (pause, moved) = s.measured(m, facts, hour, dt, &mut told)?;
                Ok((pause, moved, told))
            })
            .await?;
        if let Err(e) = crate::spaces::apply(&app).await {
            tracing::warn!("limits could not be set: {e}");
        }
        if moved {
            app.trust_rev.send_modify(|v| *v += 1);
        }
        let _ = timeout(Duration::from_millis(pause), app.limit_wake.notified()).await;
        // Several changes at once count as one.
        sleep(Duration::from_millis(50)).await;
    }
}

impl State {
    /// Returns how long to wait until the next time, in ms, and if the limit moved.
    fn measured(&mut self, mut m: PcMetrics, facts: PcFacts, hour: u8, dt: f32, told: &mut Told) -> Result<(u64, bool)> {
        if self.book.used() != Power::default() {
            (m.cpu_shared_pct, m.ram_shared_mib) = (self.metrics.cpu_shared_pct, self.metrics.ram_shared_mib);
        }
        (self.metrics, self.facts) = (m, facts);
        let hot = self.metrics.cpu_c.is_some_and(|c| c >= if self.hot { COOL_C } else { HOT_C });
        if hot != self.hot {
            (self.hot, self.dirty) = (hot, true);
        }
        if self.meta.paused && self.meta.paused_until.is_some_and(|t| t <= self.now()) {
            (self.meta.paused, self.meta.paused_until, self.dirty) = (false, None, true);
            self.save_meta()?;
            self.log_app(Kind::Power, "Pause ended", "", true)?;
        }
        let mut policy = self.meta.policy.clone();
        policy.enabled = self.meta.lend;
        let now = HostNow { facts: self.facts.clone(), metrics: self.metrics.clone(), local_hour: hour, cpu_hot: hot };
        let (limit, why) = self.auto.step(&policy, &now, &self.book.used(), dt);
        let moved = limit != self.limit || why != self.why_not;
        if moved {
            (self.limit, self.why_not, self.dirty) = (limit, why.clone(), true);
        }
        let new_reason = told.last.as_ref().is_none_or(|t| t.1 != why);
        let new_size = told.last.as_ref().is_none_or(|t| t.0 != limit.threads);
        if self.meta.lend && (new_reason || (new_size && self.steady() >= told.at + 60)) {
            let what = if policy.mode == ShareMode::Automatic { "Automatic limit changed" } else { "Limit changed" };
            let detail = format!("{} threads, {} MiB RAM. {}", limit.threads, limit.ram_mib, why.clone().unwrap_or_default());
            self.log_app(Kind::Power, what, detail.trim(), true)?;
            *told = Told { last: Some((limit.threads, why)), at: self.steady() };
        }
        if self.listening() {
            let mut pcs = vec![(self.me.clone(), self.metrics.clone())];
            pcs.extend(self.peers.iter().filter(|(_, p)| p.online).filter_map(|(k, p)| Some((k.clone(), p.metrics.clone()?))));
            self.send_all("metrics", &MetricsEvent { pcs });
        }
        let working = self.shared.values().any(|x| !x.state.ended());
        let pause = match () {
            () if self.listening() || self.watchers > 0 || working => 1000,
            () if self.meta.lend => 5000,
            () => 30_000,
        };
        Ok((pause, moved))
    }
}
