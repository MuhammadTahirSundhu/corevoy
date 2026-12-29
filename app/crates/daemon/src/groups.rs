//! Groups, invites, approval, removal, second owner, recovery, and passes.
use crate::{app::App, state::*};
use ps_core::{api::*, audit::Kind, peer::*, trust::*, types::*};
use ps_net::{InviteKind, PairAnswer, PairEvent};
use std::{sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

fn bad<T>(m: &str) -> Result<T> {
    Err(PsError::BadInput(m.into()))
}
fn good_name(name: &str) -> Result<String> {
    let n = clean_name(name, 60);
    if n.is_empty() {
        return bad("Please type a name");
    }
    Ok(n)
}

impl State {
    fn group(&self, g: &GroupId) -> Result<&Roster> {
        self.trust.roster(g).ok_or_else(|| PsError::NotFound("This group is not known on this PC".into()))
    }
    fn need_owner(&self, g: &GroupId) -> Result<&Roster> {
        let r = self.group(g)?;
        if !r.is_owner(&self.me) {
            return Err(PsError::NotAllowed("Only an owner of the group can do this".into()));
        }
        Ok(r)
    }
    /// The time to sign a group with. If the clock was set back, members may have joined "in the
    /// future": the group cannot be older than its newest entry, or nobody could be removed.
    fn sign_now(&self, g: &GroupId) -> Time {
        let newest = self.trust.roster(g).and_then(|r| r.members.iter().map(|m| m.joined.max(m.removed.unwrap_or(0))).max());
        self.now().max(newest.unwrap_or(0))
    }
    fn edit(&mut self, g: &GroupId, e: &Edit) -> Result<Signed> {
        let now = self.sign_now(g);
        let s = self.trust.edit(&self.key, g, e, now)?;
        self.save_trust()?;
        Ok(s)
    }
    /// Another owner changed the group in the same moment and his version won: add my new
    /// members again.
    pub fn add_again(&mut self) {
        let now = self.now();
        self.intents.retain(|i| i.until > now);
        for i in self.intents.clone() {
            let known = self.trust.roster(&i.group).is_none_or(|r| r.members.iter().any(|m| m.peer == i.member.peer));
            if !known && self.need_owner(&i.group).is_ok() {
                let m = i.member;
                let _ = self.edit(&i.group, &Edit::Add { peer: m.peer, person: m.person, pc_name: m.pc_name, role: m.role });
            }
        }
    }
    /// Owners sign again long before the 24 hours end. Two owners do not do it twice. After the
    /// clock was set back the old end is too far ahead, and others would refuse it: sign again too.
    pub fn renew(&mut self) -> Result<bool> {
        let wrong = |r: &&Roster| {
            let end = self.sign_now(&r.group) + LEASE_SECS;
            r.valid_until < end - 3500 || r.valid_until > end + 60
        };
        let old: Vec<GroupId> = self.trust.groups().filter(|r| r.is_owner(&self.me)).filter(wrong).map(|r| r.group.clone()).collect();
        for g in &old {
            self.edit(g, &Edit::Renew)?;
        }
        Ok(!old.is_empty())
    }
}

pub async fn create(app: &Arc<App>, name: String, personal: bool) -> Result<GroupCreated> {
    let name = good_name(&name)?;
    let made = app
        .hub
        .with(move |s| {
            let (recovery_code, k) = new_recovery();
            let now = s.now();
            let r = new_group(&s.key, &name, personal, &s.meta.person, &s.meta.pc_name, &peer_id(&k), now);
            let id = s.trust.trust_group(&r, now)?;
            s.save_trust()?;
            s.log_me(Kind::Access, "Group created", &name, true, None)?;
            Ok(GroupCreated { id, recovery_code })
        })
        .await?;
    app.changed().await?;
    Ok(made)
}

pub async fn invite(app: &Arc<App>, group: GroupId) -> Result<InviteView> {
    let g = group.clone();
    let kind = app
        .hub
        .read(move |s| {
            let r = s.need_owner(&g)?;
            Ok(InviteKind::Group { name: r.name.clone(), personal: r.personal })
        })
        .await?;
    open_invite(app, kind, InviteFor::Group(group)).await
}

pub async fn create_pass(app: &Arc<App>, group: GroupId, sharer: PeerId, mut limit: Power, expires: Time) -> Result<InviteView> {
    limit.vram_mib = lendable_vram(limit.vram_mib);
    let (g, sh) = (group.clone(), sharer.clone());
    let kind = app
        .hub
        .read(move |s| {
            let r = s.group(&g)?;
            if r.active(&s.me).is_none() || r.active(&sh).is_none() {
                return Err(PsError::NotFound("This PC is not in the group".into()));
            }
            if limit.threads == 0 || limit.ram_mib == 0 {
                return bad("A pass needs at least 1 thread and some RAM");
            }
            if expires < s.now() + 60 || expires > s.now() + 90 * DAY {
                return bad("A pass can last from 1 minute to 90 days");
            }
            Ok(InviteKind::Pass { sharer_name: s.pc_name(&sh) })
        })
        .await?;
    open_invite(app, kind, InviteFor::Pass { group, sharer, limit, expires }).await
}

async fn open_invite(app: &Arc<App>, kind: InviteKind, what: InviteFor) -> Result<InviteView> {
    let v = app.net_ready().await?.invite(kind).await?;
    let v2 = v.clone();
    app.hub
        .with(move |s| {
            s.invite = Some((v2, what));
            s.log_me(Kind::Access, "Invite made", "", true, None)
        })
        .await?;
    Ok(v)
}
pub async fn cancel_invite(app: &Arc<App>) -> Result<()> {
    app.net_ready().await?.cancel_invite();
    app.hub
        .with(|s| {
            s.invite = None;
            Ok(())
        })
        .await
}

pub async fn join(app: &Arc<App>, code: String) -> Result<PairView> {
    if code.len() > 4096 {
        return bad("This is not a code or a link");
    }
    let r = app.net_ready().await?.join(code.trim()).await;
    let id = match r {
        Ok(id) => id,
        Err(e) => {
            let why = if matches!(e, PsError::WrongCode { .. }) { "Wrong code" } else { "" };
            app.hub.with(move |s| s.log_me(Kind::Access, "Join failed", why, false, None)).await?;
            return Err(e);
        }
    };
    // The words come as an event of the same moment.
    for _ in 0..50 {
        let i = id.clone();
        if let Some(v) = app.hub.read(move |s| Ok(s.pairs.get(&i).map(|p| p.view.clone()))).await? {
            return Ok(v);
        }
        sleep(Duration::from_millis(50)).await;
    }
    Err(PsError::NotReachable("The other PC stopped answering".into()))
}

fn set_pair(s: &mut State, id: &str, st: PairState) {
    if let Some(p) = s.pairs.get_mut(id) {
        p.view.state = st;
    }
}
pub async fn approve(app: &Arc<App>, pair: String, yes: bool) -> Result<()> {
    let id = pair.clone();
    let p = app.hub.read(move |s| s.pairs.get(&id).cloned().ok_or_else(|| PsError::NotFound("This request has ended".into()))).await?;
    if p.view.state != PairState::Compare {
        return bad("This request was answered already");
    }
    let id = pair.clone();
    if !yes {
        // "The words are different", on either side.
        let _ = app.net()?.answer(&pair, PairAnswer::Refuse).await;
        return app
            .hub
            .with(move |s| {
                set_pair(s, &id, PairState::Refused("You refused".into()));
                s.log_me(Kind::Access, "Join refused", &p.view.person, true, None)
            })
            .await;
    }
    let (true, Some(peer), Some(what)) = (p.view.mine_to_approve, p.peer.clone(), p.invite.clone()) else {
        return Err(PsError::NotAllowed("The other PC must approve this".into()));
    };
    let sharer_addr = match &what {
        InviteFor::Pass { sharer, .. } if *sharer == app.me => Some(app.net()?.my_addr()),
        InviteFor::Pass { sharer, .. } => app.net()?.addr_of(sharer),
        InviteFor::Group(_) => None,
    };
    let (rec, w) = (p.clone(), what.clone());
    let (roster, pass) = app.hub.with(move |s| s.grant(&rec, peer, w)).await?;
    app.changed().await?;
    let answer = PairAnswer::Approve { roster, pass: pass.clone(), sharer_addr };
    let sent = app.net()?.answer(&pair, answer).await;
    let peer = p.peer.ok_or_else(|| PsError::Internal("pairing without a PC".into()))?;
    if let Err(e) = sent {
        // It never arrived: take it back, so nobody holds a right that the owner does not see.
        app.hub
            .with(move |s| {
                match (what, pass.and_then(|p| open::<Pass>(D_PASS, &p).ok())) {
                    (InviteFor::Group(g), _) => {
                        s.intents.retain(|i| i.member.peer != peer);
                        s.edit(&g, &Edit::Remove { peer })?;
                    }
                    (_, Some(p)) => s.cancel(&p.id)?,
                    _ => {}
                }
                set_pair(s, &id, PairState::Refused("The connection was cut. Please try again".into()));
                Ok(())
            })
            .await?;
        app.changed().await?;
        return Err(e);
    }
    app.hub
        .with(move |s| {
            set_pair(s, &id, PairState::Approved);
            let what = if matches!(what, InviteFor::Group(_)) { "Joined the group" } else { "Pass given" };
            s.log(Kind::Access, &p.view.person, Some(&peer), what, "Approved here after comparing the words", true, None)
        })
        .await
}
impl State {
    /// The moment of approval: before this, the other PC has no right at all.
    fn grant(&mut self, p: &PairRec, peer: PeerId, what: InviteFor) -> Result<(Option<Signed>, Option<Signed>)> {
        let now = self.now();
        let (person, pc_name) = (p.view.person.clone(), p.view.pc_name.clone());
        match what {
            InviteFor::Group(g) => {
                let member = Member { peer: peer.clone(), person: person.clone(), pc_name: pc_name.clone(), role: Role::Member, joined: now, removed: None };
                let e = match self.group(&g)?.active(&peer) {
                    Some(_) => Edit::Renew,
                    None => Edit::Add { peer, person, pc_name, role: Role::Member },
                };
                let r = self.edit(&g, &e)?;
                self.intents.push(Intent { group: g, member, until: now + 3600 });
                self.save_trust()?;
                Ok((Some(r), None))
            }
            InviteFor::Pass { group, sharer, limit, expires } => {
                let p =
                    Pass { id: PassId(new_id()), group, giver: self.me.clone(), guest: peer, guest_name: person, sharer, limit, not_before: now, expires };
                let signed = sign(&self.key, D_PASS, &p);
                self.trust.put_pass(&signed, now)?;
                self.save_trust()?;
                Ok((None, Some(signed)))
            }
        }
    }
}

pub async fn pair_events(app: Arc<App>) -> Result<()> {
    let mut rx = app.net()?.pair_events();
    while let Some(e) = rx.recv().await {
        if let Err(e) = pair_event(&app, e).await {
            tracing::warn!("pairing: {e}");
        }
    }
    Ok(())
}
async fn pair_event(app: &Arc<App>, e: PairEvent) -> Result<()> {
    let view = |id: &str, words, person: &str, pc: &str, mine| PairView {
        id: id.into(),
        words,
        person: clean_name(person, 40),
        pc_name: clean_name(pc, 40),
        mine_to_approve: mine,
        state: PairState::Compare,
    };
    match e {
        PairEvent::Request { id, code, kind: _, peer, person, pc_name, words } => {
            let v = view(&id, words, &person, &pc_name, true);
            app.hub
                .with(move |s| {
                    let invite = s.take_invite(&code);
                    s.log(Kind::Access, &v.person, Some(&peer), "Asked to join", &v.pc_name, true, None)?;
                    let at = s.steady();
                    s.pairs.insert(id, PairRec { view: v, peer: Some(peer), invite, at });
                    Ok(())
                })
                .await
        }
        PairEvent::Compare { id, peer, person, pc_name, words } => {
            let v = view(&id, words, &person, &pc_name, false);
            app.hub
                .with(move |s| {
                    let at = s.steady();
                    s.pairs.insert(id, PairRec { view: v, peer: Some(peer), invite: None, at });
                    Ok(())
                })
                .await
        }
        PairEvent::Approved { id, peer, roster, pass, sharer_addr } => {
            let (i, p) = (id.clone(), peer.clone());
            let r = app.hub.with(move |s| s.approved(&i, &p, roster, pass)).await;
            if let (Ok(Some(sharer)), Some(a)) = (&r, sharer_addr) {
                app.net()?.remember(sharer, a.clone())?;
                let sharer = sharer.clone();
                app.hub
                    .with(move |s| {
                        s.peers.entry(sharer.clone()).or_default().rec.addr = a;
                        s.save_peer(&sharer)
                    })
                    .await?;
            }
            let end = match &r {
                Ok(_) => PairState::Approved,
                Err(e) => PairState::Refused(e.to_string()),
            };
            app.hub.with(move |s| s.pair_end(&id, end)).await?;
            app.changed().await?;
            r.map(|_| ())
        }
        PairEvent::Refused { id, reason } | PairEvent::Failed { id, reason } => {
            app.hub.with(move |s| s.pair_end(&id, PairState::Refused(clean_name(&reason, 200)))).await
        }
        PairEvent::InviteClosed { code, reason } => {
            app.hub
                .with(move |s| {
                    s.take_invite(&code);
                    s.log_app(Kind::Access, "Invite ended", &reason, true)
                })
                .await
        }
    }
}
impl State {
    /// Only the invite that is meant: news of an older one can arrive after a new one was made.
    fn take_invite(&mut self, code: &str) -> Option<InviteFor> {
        self.invite.take_if(|(v, _)| v.code == code).map(|(_, w)| w)
    }
    fn pair_end(&mut self, id: &str, st: PairState) -> Result<()> {
        if let Some(p) = self.pairs.get_mut(id).filter(|p| p.view.state != PairState::Approved) {
            p.view.state = st;
        }
        Ok(())
    }
    /// I was let in. Only takes what the PC with the compared words signed, and only if it is for
    /// me. Returns the sharer of a pass.
    fn approved(&mut self, id: &str, peer: &PeerId, roster: Option<Signed>, pass: Option<Signed>) -> Result<Option<PeerId>> {
        if !self.pairs.get(id).is_some_and(|p| p.peer.as_ref() == Some(peer) && p.view.state == PairState::Compare) {
            return bad("This pairing is not open");
        }
        let now = self.now();
        let mut sharer = None;
        if let Some(r) = roster {
            let x: Roster = open(D_ROSTER, &r)?;
            if r.signer != *peer || x.active(&self.me).is_none() {
                return bad("The group data is not for this PC");
            }
            // Signed a moment ago, so its end tells what time it is there.
            let ahead = x.valid_until as i64 - (now + LEASE_SECS) as i64;
            if ahead > crate::clock::MAX_DIFF || x.valid_until <= now {
                let name = self.pairs.get(id).map(|p| p.view.pc_name.clone()).unwrap_or_default();
                return bad(&crate::clock::differ(&name, ahead));
            }
            self.trust.trust_group(&r, now)?;
            self.log_me(Kind::Access, "Joined a group", &x.name, true, None)?;
        }
        if let Some(p) = pass {
            let x: Pass = open(D_PASS, &p)?;
            if p.signer != *peer {
                return bad("The pass is not from this PC");
            }
            let me = self.me.clone();
            self.trust.keep_own_pass(&p, &me, now)?;
            self.log_me(Kind::Access, "Got a pass", "", true, None)?;
            sharer = Some(x.sharer);
        }
        self.save_trust()?;
        Ok(sharer)
    }
    fn cancel(&mut self, pass: &PassId) -> Result<()> {
        let now = self.now();
        let c = sign(&self.key, D_CANCEL, &Cancel { pass: pass.clone(), at: now });
        self.trust.put_cancel(&c, now)?;
        self.save_trust()
    }
}

/// One change of a group by its owner, with its log entry.
pub async fn edit(app: &Arc<App>, group: GroupId, e: Edit, what: &'static str) -> Result<()> {
    let out = app
        .hub
        .with(move |s| {
            let who = match &e {
                Edit::Remove { peer } | Edit::Restore { peer } | Edit::SetOwner { peer, .. } => peer.clone(),
                _ => s.me.clone(),
            };
            if matches!(&e, Edit::Remove { peer } if *peer == s.me) {
                return bad("Use \"Leave group\" to go yourself");
            }
            let out = matches!(&e, Edit::Remove { .. }).then(|| who.clone());
            s.intents.retain(|i| i.member.peer != who);
            s.edit(&group, &e)?;
            let detail = format!("{} ({})", s.person_of(&who), s.pc_name(&who));
            s.log_me(Kind::Access, what, &detail, true, None)?;
            Ok(out)
        })
        .await?;
    app.changed().await?;
    if let Some(p) = out {
        // Told at once. If that PC is off now, it asks by itself later, see `sharer::hello`.
        let app2 = app.clone();
        app.spawn("tell removed", async move {
            let to = p.clone();
            let req = app2.hub.read(move |s| Ok(crate::sync::hello_request(s, &to))).await?;
            let _ = timeout(Duration::from_secs(8), app2.net()?.call(&p, req)).await;
            Ok(())
        });
    }
    Ok(())
}

pub async fn cancel_pass(app: &Arc<App>, pass: PassId) -> Result<()> {
    app.hub
        .with(move |s| {
            let known = s.passes().into_iter().find(|p| p.id == pass).ok_or_else(|| PsError::NotFound("This pass is not known".into()))?;
            s.cancel(&pass)?;
            s.log_me(Kind::Access, "Pass cancelled", &known.guest_name, true, None)
        })
        .await?;
    app.changed().await
}

pub async fn use_recovery(app: &Arc<App>, group: GroupId, code: String) -> Result<()> {
    app.hub
        .with(move |s| {
            let (now, me, person, pc) = (s.sign_now(&group), s.me.clone(), s.meta.person.clone(), s.meta.pc_name.clone());
            let r = s.trust.recover(&code, &group, &me, &person, &pc, now);
            s.log_me(Kind::Access, "Recovery code used", "", r.is_ok(), None)?;
            r?;
            s.save_trust()
        })
        .await?;
    app.changed().await
}

pub async fn leave(app: &Arc<App>, group: GroupId) -> Result<()> {
    let g = group.clone();
    // As an owner I can put myself out, if another owner stays.
    let (others, owner) = app
        .hub
        .read(move |s| {
            let r = s.group(&g)?;
            let others: Vec<Member> = r.members.iter().filter(|m| m.peer != s.me && m.removed.is_none()).cloned().collect();
            let owner = r.is_owner(&s.me);
            if owner && !others.is_empty() && !others.iter().any(|m| m.role == Role::Owner) {
                return bad("Make someone else an owner first");
            }
            Ok((others, owner))
        })
        .await?;
    // My copies and sign-ins on the others go now; who is off hears it from the group owner.
    let calls = others.iter().map(|m| {
        let (g, net) = (group.clone(), app.net());
        async move {
            let Ok(net) = net else { return };
            let t = Duration::from_secs(8);
            let _ = timeout(t, net.call(&m.peer, PeerRequest::Forget { project: None })).await;
            if !owner {
                let _ = timeout(t, net.call(&m.peer, PeerRequest::Leave { group: g })).await;
            }
        }
    });
    futures::future::join_all(calls).await;
    if owner && !others.is_empty() {
        let g = group.clone();
        app.hub
            .with(move |s| {
                let me = s.me.clone();
                s.edit(&g, &Edit::Remove { peer: me })
            })
            .await?;
        // Told to everybody now: after this the list is forgotten here. An error as the answer is
        // fine, because the list is taken before the access is checked.
        let tell = others.iter().map(|m| {
            let to = m.peer.clone();
            async move {
                let p = to.clone();
                let Ok(req) = app.hub.read(move |s| Ok(crate::sync::hello_request(s, &p))).await else { return };
                if let Ok(net) = app.net() {
                    let _ = timeout(Duration::from_secs(8), net.call(&to, req)).await;
                }
            }
        });
        futures::future::join_all(tell).await;
    }
    app.hub
        .with(move |s| {
            let name = s.group(&group)?.name.clone();
            s.trust.forget_group(&group);
            s.intents.retain(|i| i.group != group);
            s.save_trust()?;
            s.log_me(Kind::Access, "Left the group", &name, true, None)
        })
        .await?;
    app.changed().await
}

/// The caller leaves. Only an owner can write that down for everybody.
pub async fn member_left(app: &Arc<App>, from: &PeerId, group: GroupId) -> Result<()> {
    let p = from.clone();
    let changed = app
        .hub
        .with(move |s| {
            if s.need_owner(&group).is_err() || s.group(&group)?.active(&p).is_none() {
                return Ok(false);
            }
            let who = s.person_of(&p);
            s.intents.retain(|i| i.member.peer != p);
            s.edit(&group, &Edit::Remove { peer: p.clone() })?;
            s.log(Kind::Access, &who, Some(&p), "Left the group", "", true, None)?;
            Ok(true)
        })
        .await?;
    if changed {
        app.changed().await?;
    }
    Ok(())
}
