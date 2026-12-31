//! What the window shows. Built in the state thread, sent only when changed, at most 5 times a
//! second.
use crate::{app::App, state::*};
use ps_core::{api::*, peer::*, types::*};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::time::sleep;

pub async fn publish(app: Arc<App>) -> Result<()> {
    let mut last = blake3::hash(b"");
    loop {
        app.view_wake.notified().await;
        last = app
            .hub
            .read(move |s| {
                if !s.listening() {
                    return Ok(last);
                }
                let v = s.view();
                let h = blake3::hash(&serde_json::to_vec(&v).unwrap_or_default());
                if h != last {
                    s.send_all("state", &v);
                }
                Ok(h)
            })
            .await?;
        sleep(Duration::from_millis(200)).await;
    }
}

impl State {
    pub fn view(&self) -> StateView {
        let now = self.now();
        let groups = self
            .trust
            .groups()
            // Who was removed does not see the group any more.
            .filter(|r| r.active(&self.me).is_some())
            .map(|r| GroupView {
                id: r.group.clone(),
                name: r.name.clone(),
                personal: r.personal,
                i_am_owner: r.is_owner(&self.me),
                members: r.members.clone(),
                valid_until: r.valid_until,
            })
            .collect();
        let passes = self
            .trust
            .pass_list()
            .into_iter()
            .filter(|(p, _)| p.expires > now)
            .map(|(p, off)| PassView {
                giver: self.person_of(&p.giver),
                sharer_name: self.pc_name(&p.sharer),
                cancelled: off || (p.guest == self.me && self.peers.get(&p.sharer).is_some_and(|x| x.refused.is_some())),
                used: self.pass_used(p),
                pass: p.clone(),
            })
            .collect();
        StateView {
            me: self.me.clone(),
            person: self.meta.person.clone(),
            pc_name: self.meta.pc_name.clone(),
            version: VERSION.into(),
            direct: self.direct_view(),
            borrow: self.meta.borrow,
            lend: self.meta.lend,
            paused_until: self.meta.paused_until,
            paused: self.meta.paused,
            setup: self.setup.clone(),
            settings: self.meta.settings.clone(),
            policy: SharePolicy { enabled: self.meta.lend, ..self.meta.policy.clone() },
            groups,
            passes,
            // The invite clock is the real one, also in tests with a moved clock.
            invite: self.invite.as_ref().map(|(v, _)| v.clone()).filter(|v| v.link_expires > unix_now()),
            pairs: self.pairs.values().map(|p| p.view.clone()).collect(),
            pcs: self.pcs(),
            jobs: self.jobs_view(),
            projects: self.projects.values().map(|p| self.project_view(p)).collect(),
            conflicts: self.conflicts.len() as u32,
            alerts: self.alerts(),
            plan: PlanView {
                // No part of Corevoy costs money.
                kind: "testing".into(),
                trial_ends: None,
                team_allowed: true,
            },
            claude: ClaudeView { asked: self.meta.claude_asked, ..self.claude.clone() },
            agents: self.agents.clone(),
            week: self.week(),
        }
    }
    fn week(&self) -> Vec<WeekUse> {
        let monday = monday(self.now() / DAY);
        let mut v: Vec<WeekUse> = vec![];
        for u in self.meta.uses.iter().filter(|u| (monday..monday + 7).contains(&u.day)) {
            let i = v.iter().position(|w| w.peer == u.peer && w.gave == u.gave).unwrap_or_else(|| {
                v.push(WeekUse { peer: u.peer.clone(), name: String::new(), gave: u.gave, done: 0, failed: 0, cpu_secs: [0; 7] });
                v.len() - 1
            });
            let w = &mut v[i];
            w.name = u.name.clone();
            w.done += u.done;
            w.failed += u.failed;
            w.cpu_secs[(u.day - monday) as usize] += u.secs as u32;
        }
        v
    }
    fn pass_used(&self, p: &ps_core::trust::Pass) -> Power {
        if p.sharer == self.me {
            return self.book.used_by_guest(&p.giver, &p.guest);
        }
        let jobs = self.peers.get(&p.sharer).map(|x| x.jobs.as_slice()).unwrap_or_default();
        jobs.iter().filter(|j| j.user == p.guest).fold(Power::default(), |a, j| Power {
            threads: a.threads.saturating_add(j.power.threads),
            ram_mib: a.ram_mib.saturating_add(j.power.ram_mib),
            vram_mib: a.vram_mib.saturating_add(j.power.vram_mib),
            disk_mib: a.disk_mib.saturating_add(j.power.disk_mib),
        })
    }
    fn pcs(&self) -> Vec<PcView> {
        let used = self.book.used();
        let why = match () {
            () if !self.meta.lend => Some(crate::state::NOT_LENDING.to_string()),
            () if self.meta.paused => Some("Sharing is paused".into()),
            () if !self.spaces_ready => Some("This PC is getting ready".into()),
            () => self.why_not.clone(),
        };
        let me = PcView {
            peer: self.me.clone(),
            name: self.meta.pc_name.clone(),
            person: self.meta.person.clone(),
            mine: true,
            online: true,
            last_seen: None,
            facts: self.facts.clone(),
            offer: Offer { sharing: why.is_none(), why_not: why, limit: self.limit, free: sub(&self.limit, &used), internet: self.meta.policy.internet },
            jobs: self.shared_view(&self.me),
            link: None,
            why_off: None,
            agreed: true,
        };
        let others = self.known_peers().into_iter().map(|p| {
            let mut x = self.peers.get(&p).cloned().unwrap_or_default();
            if let Some(d) = x.clock_diff.filter(|_| x.online || x.refused.is_some()) {
                // The own reason of that PC stays first, or nobody sees that it just does not share.
                let clock = crate::clock::differ(&self.pc_name(&p), d);
                let own = x.offer.why_not.take().filter(|_| x.refused.is_none());
                x.offer.why_not = Some(own.map_or(clock.clone(), |w| format!("{w}. {clock}")));
            }
            PcView {
                name: self.pc_name(&p),
                person: self.person_of(&p),
                mine: self.my_own(&p),
                agreed: self.agreed(&p),
                online: x.online,
                last_seen: x.rec.last_seen,
                facts: x.rec.facts,
                offer: x.offer,
                jobs: x.jobs,
                link: x.link.filter(|_| x.online).map(|l| ps_core::api::LinkView { mbit: x.mbit, ..l }),
                why_off: x.why_off.filter(|_| !x.online),
                peer: p,
            }
        });
        std::iter::once(me).chain(others).collect()
    }
    fn jobs_view(&self) -> Vec<JobView> {
        let mut v: Vec<JobView> = self.jobs.values().filter(|j| j.parent.is_none()).map(|j| self.job_view(j)).collect();
        // Work of others on this PC: who and how much, not what.
        let recent = |s: &&Shared| s.running && (!s.state.ended() || s.ended.unwrap_or(0) + 3600 > self.now());
        v.extend(self.shared.values().filter(recent).map(|s| {
            let spec = JobSpec { name: String::new(), argv: vec![], env: vec![], cwd: String::new(), project: None, ports: vec![], ..s.spec.clone() };
            let mut user_name = self.person_of(&s.user);
            if let Some(g) = &s.giver {
                user_name = format!("{user_name} (pass from {})", self.person_of(g));
            }
            JobView {
                spec,
                user: s.user.clone(),
                user_name,
                sharer: Some(self.me.clone()),
                sharer_name: Some(self.meta.pc_name.clone()),
                state: s.state.clone(),
                created: s.created,
                started: s.started,
                ended: s.ended,
                ram_used_mib: s.ram_mib,
                sent_mb: 0.0,
                changed_files: 0,
                review_files: 0,
                local_ports: vec![],
                parts: None,
                start_sent: true,
                secs_left: None,
                cpu_secs: s.cpu_secs as u32,
            }
        }));
        v.sort_by(|a, b| b.created.cmp(&a.created).then(a.spec.id.cmp(&b.spec.id)));
        v
    }
    pub fn parts(&self, parent: &JobId) -> Vec<&Job> {
        self.jobs.values().filter(|c| c.parent.as_ref() == Some(parent)).collect()
    }
    fn job_view(&self, j: &Job) -> JobView {
        let id = &j.spec.id;
        let parts = if j.is_parent() { self.parts(id) } else { vec![] };
        let on = |j: &Job| j.sharer.clone().filter(|_| j.phase != Phase::Waiting);
        let working = parts.iter().filter(|c| c.phase != Phase::Ended);
        let mut sharers: Vec<PeerId> = working.chain(&parts).filter_map(|c| on(c)).chain(on(j)).collect();
        let mut seen = BTreeSet::new();
        sharers.retain(|p| seen.insert(p.clone()));
        let names: Vec<String> = sharers.iter().map(|p| self.pc_name(p)).collect();
        let done = parts.iter().filter(|c| matches!(c.state, JobState::Done { exit_code: 0 })).filter_map(|c| c.frames).map(|(a, b)| b - a + 1).sum();
        let review = |id: &JobId| self.reviews.get(id).map_or(0, |r| r.len() as u32);
        JobView {
            spec: j.spec.clone(),
            user: self.me.clone(),
            user_name: self.meta.person.clone(),
            sharer: sharers.first().cloned(),
            sharer_name: (!names.is_empty()).then(|| names.join(", ")),
            state: j.state.clone(),
            created: j.created,
            started: j.started,
            ended: j.ended,
            ram_used_mib: j.live.ram_mib.filter(|_| j.phase != Phase::Ended),
            sent_mb: j.sent_mb + parts.iter().map(|c| c.sent_mb).sum::<f32>(),
            changed_files: j.changed + parts.iter().map(|c| c.changed).sum::<u32>(),
            review_files: review(id) + parts.iter().map(|c| review(&c.spec.id)).sum::<u32>(),
            local_ports: j.live.ports.clone(),
            parts: j.frames.filter(|_| j.is_parent()).map(|(a, b)| (done, b - a + 1)),
            start_sent: j.start_sent || parts.iter().any(|c| c.start_sent),
            secs_left: j.live.secs_left.filter(|_| matches!(j.state, JobState::Copying { .. } | JobState::Returning)),
            cpu_secs: (j.cpu_secs + parts.iter().map(|c| c.cpu_secs).sum::<f32>()) as u32,
        }
    }
    fn project_view(&self, p: &Project) -> ProjectView {
        let monday = monday(self.now() / DAY);
        let mut week = [0u32; 7];
        for (d, secs) in p.cpu_days.iter().filter(|(d, _)| (monday..monday + 7).contains(d)) {
            week[(d - monday) as usize] += *secs as u32;
        }
        ProjectView {
            id: p.id.clone(),
            name: p.name.clone(),
            path: p.path.to_string_lossy().into_owned(),
            tool: p.tool,
            test_command: p.test_command.clone(),
            copy_env: p.copy_env,
            has_env: p.has_env,
            size_mb: p.size_mb,
            files: p.files,
            copies: p.copies.clone(),
            week_cpu_secs: week,
            last_run: p.last_run,
            conflicts: self.conflicts.values().filter(|c| c.project == p.id).count() as u32,
        }
    }

    fn alerts(&self) -> Vec<Alert> {
        let (now, steady) = (self.now(), self.steady());
        let mut v = vec![];
        for p in self.pairs.values().filter(|p| p.view.mine_to_approve && p.view.state == PairState::Compare) {
            v.push(Alert::JoinRequest { pair: p.view.id.clone(), name: p.view.person.clone() });
        }
        if !self.conflicts.is_empty() {
            v.push(Alert::Conflict { count: self.conflicts.len() as u32 });
        }
        for (id, r) in self.reviews.iter().filter(|(_, r)| !r.is_empty()) {
            let job = self.jobs.get(id).and_then(|j| j.parent.clone()).unwrap_or_else(|| id.clone());
            v.push(Alert::ReviewFiles { job, count: r.len() as u32 });
        }
        for p in self.sharers() {
            let Some(x) = self.peers.get(&p) else { continue };
            let mine = || self.jobs.values().filter(|j| j.sharer.as_ref() == Some(&p));
            let jobs = mine().filter(|j| j.live.reconnecting || (j.lost && !j.local)).count() as u32;
            let name = self.pc_name(&p);
            if jobs > 0 && x.lost_since.is_some_and(|t| t + 60 < steady) {
                v.push(Alert::PcOff { peer: p, name, jobs });
            } else if mine().any(|j| j.live.reconnecting) {
                v.push(Alert::Reconnecting { peer: p, name });
            }
        }
        for p in self.known_peers() {
            if let Some(d) = self.peers.get(&p).filter(|x| x.online || x.refused.is_some()).and_then(|x| x.clock_diff) {
                let secs = d.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
                v.push(Alert::ClockWrong { name: self.pc_name(&p), peer: p, secs });
            }
        }
        if self.meta.lend {
            if self.metrics.disk_free_mb > 0 && self.metrics.disk_free_mb < self.meta.policy.min_disk_free_mb {
                v.push(Alert::DiskLow { free_mb: self.metrics.disk_free_mb });
            }
            if let Some(cpu_c) = self.metrics.cpu_c.filter(|_| self.hot) {
                v.push(Alert::Hot { cpu_c });
            }
            if self.metrics.on_battery && self.meta.policy.only_plugged_in {
                v.push(Alert::OnBattery);
            }
            if self.meta.policy.mode == ShareMode::Automatic && self.why_not.as_ref().is_some_and(|w| w.starts_with("The owner")) {
                v.push(Alert::OwnerBusy);
            }
            if self.restart_planned {
                v.push(Alert::RestartPlanned { at: None });
            }
            if matches!(&self.setup, SetupView::Failed { message } if message.contains("stopped")) {
                v.push(Alert::WslStopped);
            }
            for (p, r) in &self.spaces {
                if let Some(since) = r.busy_since.filter(|s| s + 6 * 3600 < steady) {
                    v.push(Alert::Nonstop { peer: p.clone(), name: r.person.clone(), hours: (steady - since) as f32 / 3600.0 });
                }
            }
        }
        for r in self.trust.groups().filter(|r| r.members.len() > 1 && r.active(&self.me).is_some() && r.valid_until < now + 4 * 3600 && !r.is_owner(&self.me)) {
            v.push(Alert::LeaseOld { group: r.group.clone() });
        }
        if self.log_bad || self.peers.values().any(|p| p.rec.log_differs) {
            v.push(Alert::LogChanged);
        }
        v
    }
}

/// The day number of the Monday of that week. 1970-01-01 was a Thursday.
fn monday(day: u64) -> u64 {
    day - (day + 3) % 7
}
