use super::*;
use proptest::prelude::*;
fn id(n: u8) -> PeerId { PeerId(hex::encode([n; 32])) }
fn job(n: u32) -> JobId { JobId(format!("{n:032x}")) }
fn pw(threads: u32, ram_mib: u64) -> Power { Power { threads, ram_mib, vram_mib: 0, disk_mib: 0 } }
fn host(cpu: f32, shared: f32) -> HostNow {
    HostNow { facts: PcFacts { cores: 8, threads: 16, ram_mib: 32_768, vram_mib: Some(8192), disk_total_mb: 500_000, ..Default::default() },
        metrics: PcMetrics { at: 1, cpu_pct: cpu, cpu_shared_pct: shared, ram_used_mib: 8192, disk_free_mb: 200_000, ..Default::default() }, local_hour: 12, cpu_hot: false }
}
fn policy() -> SharePolicy { SharePolicy { enabled: true, max: Power { threads: 10, ram_mib: 16_384, vram_mib: 4096, disk_mib: 20_480 }, gpu_pct: 50, ..Default::default() } }

#[test]
fn lendable_reasons() {
    let (p, r) = (policy(), Power::default());
    assert_eq!(lendable(&p, &host(0.0, 0.0), &r), (p.max, None));
    let why = |p: &SharePolicy, h: &HostNow| lendable(p, h, &r).1.unwrap();
    assert_eq!(why(&SharePolicy { enabled: false, ..policy() }, &host(0.0, 0.0)), "Sharing is off");
    let mut h = host(0.0, 0.0); h.metrics.on_battery = true;
    assert_eq!(why(&p, &h), "This PC runs on battery");
    assert_eq!(lendable(&SharePolicy { only_plugged_in: false, ..policy() }, &h, &r).1, None);
    let mut h = host(0.0, 0.0); h.cpu_hot = true;
    assert_eq!(why(&p, &h), "The processor is too hot");
    let mut hours = vec![true; 24]; hours[12] = false;
    assert_eq!(why(&SharePolicy { hours, ..policy() }, &host(0.0, 0.0)), "Outside the allowed hours");
    let mut h = host(0.0, 0.0); h.metrics.disk_free_mb = 14_999;
    assert_eq!(why(&p, &h), "Not enough free disk space");
    assert_eq!(why(&p, &host(100.0, 0.0)), "The owner is using this PC");
    let mut h = host(0.0, 0.0); h.metrics.ram_used_mib = 32_700;
    assert_eq!(why(&p, &h), "No free RAM on this PC now");
    let mut h = host(0.0, 0.0); h.facts = PcFacts::default();
    assert!(lendable(&p, &h, &r).1.is_some());
}
#[test]
fn running_jobs_keep_ram_but_not_threads() {
    let res = Power { threads: 6, ram_mib: 9000, vram_mib: 1000, disk_mib: 500 };
    let mut h = host(100.0, 0.0); h.cpu_hot = true;
    let (l, why) = lendable(&policy(), &h, &res);
    assert_eq!(l, Power { threads: 1, ..res });
    assert!(why.is_some());
    // Jobs of others are not the owner's use.
    assert_eq!(lendable(&policy(), &host(60.0, 60.0), &res).0.threads, 10);
    assert_eq!(lendable(&policy(), &host(60.0, 0.0), &res).0.threads, 5);
}
#[test]
fn automatic_shrinks_at_once_and_grows_slowly() {
    let (p, r) = (policy(), pw(4, 6000));
    let mut a = AutoLimit::new();
    let calm = host(0.0, 0.0);
    assert_eq!(a.step(&p, &calm, &r, 1.0).0, p.max);
    let (l, _) = a.step(&p, &host(80.0, 0.0), &r, 1.0);
    assert_eq!(l.threads, 2);
    assert!(l.ram_mib >= 6000);
    // One short peak: the power is back right after it.
    assert!(a.step(&p, &calm, &r, 1.0).0.threads >= 9);
    // The owner goes on working: afterwards it grows step by step.
    for _ in 0..20 { a.step(&p, &host(80.0, 0.0), &r, 1.0); }
    let mut before = a.step(&p, &calm, &r, 1.0).0.threads;
    assert!(before <= 3);
    for _ in 0..10 { let t = a.step(&p, &calm, &r, 1.0).0.threads; assert!(t >= before && t <= before + 1); before = t; }
    assert!(before < 10);
    for _ in 0..30 { a.step(&p, &calm, &r, 1.0); }
    assert_eq!(a.step(&p, &calm, &r, f32::NAN).0, p.max);
    // Fully busy: jobs crawl on one thread, no new ones.
    let (l, why) = a.step(&p, &host(100.0, 0.0), &r, 1.0);
    assert_eq!((l.threads, l.ram_mib >= 6000), (1, true));
    assert!(why.is_some());
    // A new limit by the owner counts at once.
    let p2 = SharePolicy { max: Power { threads: 4, ..p.max }, ..p.clone() };
    assert_eq!(a.step(&p2, &calm, &r, 1.0).0.threads, 4);
}
/// A laptop in normal use: about 30 %, a peak every few seconds, RAM that moves a little.
#[test]
fn a_pc_in_normal_use_goes_on_lending() {
    let p = SharePolicy { max: Power { threads: 4, ram_mib: 4096, vram_mib: 0, disk_mib: 20_480 }, ..policy() };
    let (none, mut a, mut open) = (Power::default(), AutoLimit::new(), 0);
    let mut h = host(100.0, 0.0);
    h.facts.threads = 12; h.facts.ram_mib = 16_055;
    // The start of the app itself makes the PC busy.
    for _ in 0..8 { assert_eq!(a.step(&p, &h, &none, 1.0).0.threads, 0); }
    let mut seen = vec![];
    for t in 0..120u64 {
        h.metrics.cpu_pct = if t % 7 == 0 { 85.0 } else { 20.0 + (t * 13 % 25) as f32 };
        h.metrics.ram_used_mib = 11_400 + t * 37 % 150;
        let (l, why) = a.step(&p, &h, &none, 1.0);
        if t >= 40 && l.threads >= 2 && l.ram_mib >= 2048 && why.is_none() { open += 1; }
        seen.push((l.threads, l.ram_mib, why));
    }
    assert!(open >= 65, "only {open} of 80 seconds: {seen:?}");
}
#[test]
fn fixed_mode_keeps_threads_but_not_the_reserve() {
    let p = SharePolicy { mode: ShareMode::Fixed, reserve_ram_mib: 20_000, ..policy() };
    let (l, why) = AutoLimit::new().step(&p, &host(90.0, 0.0), &Power::default(), 1.0);
    assert_eq!((l.threads, l.ram_mib, why), (10, 12_768, None));
}
#[test]
fn best_pc_choice() {
    let offer = |limit: Power, free: Power| Offer { sharing: true, why_not: None, limit, free, internet: true };
    let need = pw(2, 2000);
    let a = (id(1), offer(pw(8, 8000), pw(4, 8000)));
    let b = (id(2), offer(pw(8, 8000), pw(8, 8000)));
    assert_eq!(best_pc(&need, &[a.clone(), b.clone()], &[]), Some(id(2)));
    assert_eq!(best_pc(&need, &[a.clone(), b.clone()], &[id(1)]), Some(id(2)));
    let c = (id(3), offer(pw(8, 8000), pw(8, 7800)));
    assert_eq!(best_pc(&need, &[b.clone(), c], &[id(3)]), Some(id(3)));
    assert_eq!(best_pc(&pw(9, 100), &[a, b.clone()], &[]), None);
    assert_eq!(best_pc(&need, &[(id(2), Offer { why_not: Some("x".into()), ..b.1 })], &[]), None);
}
#[test]
fn guests_count_for_the_giver() {
    let mut r = Reservations::new();
    let (limit, cap) = (pw(16, 32_000), pw(4, 8000));
    let pass = Pass { id: PassId("a".into()), group: GroupId("g".into()), giver: id(1), guest: id(9), guest_name: "G".into(), sharer: id(2), limit: pw(2, 4000), not_before: 0, expires: 9 };
    r.reserve_guest(&job(1), &pass, &pw(2, 4000), &limit, Some(&cap), 0).unwrap();
    assert!(matches!(r.reserve_guest(&job(2), &pass, &pw(1, 100), &limit, Some(&cap), 0), Err(PsError::NoRoom(_))));
    assert_eq!((r.used_by(&id(1)), r.used_by(&id(9))), (pw(2, 4000), Power::default()));
    r.reserve(&job(3), &id(1), None, &pw(2, 4000), &limit, Some(&cap), 0).unwrap();
    assert!(matches!(r.reserve(&job(4), &id(1), None, &pw(1, 1), &limit, Some(&cap), 0), Err(PsError::NoRoom(_))));
}
#[test]
fn reservation_life() {
    let mut r = Reservations::new();
    let l = pw(4, 4000);
    assert_eq!(r.reserve(&job(1), &id(1), None, &pw(4, 4000), &l, None, 100).unwrap(), 160);
    assert_eq!(r.reserve(&job(1), &id(1), None, &pw(4, 4000), &l, None, 110).unwrap(), 170);
    assert!(matches!(r.reserve(&job(1), &id(2), None, &pw(4, 4000), &l, None, 110), Err(PsError::NotAllowed(_))));
    assert!(r.reserve(&job(1), &id(1), None, &pw(1, 4000), &l, None, 110).is_err());
    assert!(r.reserve(&job(2), &id(1), None, &pw(0, 0), &l, None, 110).is_err());
    assert!(matches!(r.confirm(&job(1), 170), Err(PsError::Expired(_))));
    r.reserve(&job(2), &id(2), None, &pw(4, 4000), &l, None, 170).unwrap();
    assert_eq!(r.touch(&job(2), 200).unwrap(), 260);
    r.confirm(&job(2), 259).unwrap();
    assert!(r.expire(9999).is_empty());
    assert!(r.reserve(&job(3), &id(2), None, &Power { threads: u32::MAX, ram_mib: u64::MAX, vram_mib: 0, disk_mib: 0 }, &l, None, 0).is_err());
    assert!(r.release(&job(2)) && !r.release(&job(2)));
    assert_eq!(r.used(), Power::default());
}
#[test]
fn requests_at_the_same_moment() {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    let (r, ok) = (std::sync::Mutex::new(Reservations::new()), AtomicU32::new(0));
    std::thread::scope(|s| for t in 0..32u8 {
        let (r, ok) = (&r, &ok);
        s.spawn(move || for j in 0..20u32 {
            if r.lock().unwrap().reserve(&job(u32::from(t) * 100 + j), &id(t), None, &pw(1, 100), &pw(7, 100_000), None, 5).is_ok() { ok.fetch_add(1, SeqCst); }
        });
    });
    assert_eq!(ok.load(SeqCst), 7);
}
#[test]
fn weights() {
    let p = SharePolicy { weights: vec![(id(1), 10), (id(2), 0)], ..policy() };
    assert_eq!(fair_weights(&p, &[id(1), id(2), id(3)]), vec![(id(1), 10), (id(2), 1), (id(3), 5)]);
    assert_eq!(fair_parts(12, &[(id(1), 99, 10), (id(2), 99, 5)]), vec![(id(1), 8), (id(2), 4)]);
    assert_eq!(fair_parts(12, &[(id(1), 1, 10), (id(2), 99, 5)]), vec![(id(1), 1), (id(2), 11)]);
    assert_eq!(fair_parts(u32::MAX, &[(id(1), 3, 1)]), vec![(id(1), 3)]);
}
proptest! {
    #[test]
    fn never_above_the_limit(ops in prop::collection::vec((0u8..5, 0u32..12, 1u8..5, prop::option::of(1u8..5), 0u32..6, 0u64..5000, 0u64..90), 1..80)) {
        let limit = Power { threads: 9, ram_mib: 9000, vram_mib: 0, disk_mib: 0 };
        let cap = pw(5, 6000);
        let (mut r, mut now) = (Reservations::new(), 0);
        for (op, j, u, g, t, m, dt) in ops {
            now += dt;
            match op {
                0..=2 => { let _ = r.reserve(&job(j), &id(u), g.map(id).as_ref(), &pw(t, m), &limit, Some(&cap), now); }
                3 => { r.release(&job(j)); }
                _ => { let _ = r.confirm(&job(j), now); }
            }
            prop_assert!(fits(&r.used(), &limit));
            for p in 1..5 { prop_assert!(fits(&r.used_by(&id(p)), &cap)); }
        }
    }
    #[test]
    fn limit_is_safe(shared in 0f32..100.0, used in 0u64..40_000, ram_shared in 0u64..20_000, rt in 0u32..10, rr in 0u64..16_000, steps in prop::collection::vec((0f32..100.0, 0f32..6.0), 1..40)) {
        let (p, res) = (policy(), pw(rt, rr));
        let mut h = host(0.0, shared);
        h.metrics.ram_used_mib = used; h.metrics.ram_shared_mib = ram_shared;
        let mut a = AutoLimit::new();
        for (c, dt) in steps {
            h.metrics.cpu_pct = c;
            let goal = lendable(&p, &h, &res).0;
            let (l, _) = a.step(&p, &h, &res, dt);
            prop_assert!(l.threads <= goal.threads.max(1) && l.threads <= p.max.threads);
            prop_assert!(l.ram_mib >= res.ram_mib && l.ram_mib <= (h.facts.ram_mib - p.reserve_ram_mib).max(res.ram_mib));
        }
    }
    #[test]
    fn parts_add_up(total in 0u32..200, wants in prop::collection::vec((0u32..60, 0u8..12), 0..8)) {
        let w: Vec<_> = wants.iter().enumerate().map(|(i, (n, k))| (id(i as u8), *n, *k)).collect();
        let got = fair_parts(total, &w);
        prop_assert_eq!(got.iter().map(|g| g.1).sum::<u32>(), total.min(w.iter().map(|x| x.1).sum()));
        for (g, w) in got.iter().zip(&w) { prop_assert!(g.1 <= w.1); }
    }
}

fn waits(u: u8, next: Power, threads: u32, since: Time) -> Waiting { Waiting { user: id(u), part_of: id(u), next, threads, since } }
#[test]
fn alone_everything_is_free() {
    let (p, limit) = (policy(), pw(8, 8000));
    let mut r = Reservations::new();
    assert_eq!(r.room(&id(1), &p, &limit, &[]), limit);
    r.reserve(&job(1), &id(1), None, &pw(5, 3000), &limit, None, 0).unwrap();
    assert_eq!(r.room(&id(1), &p, &limit, &[]), pw(3, 5000));
    // The own waiting jobs take nothing away.
    assert_eq!(r.room(&id(1), &p, &limit, &[waits(1, pw(4, 1000), 40, 1)]), pw(3, 5000));
}
#[test]
fn somebody_new_gets_in_up_to_the_fair_part() {
    let (p, limit) = (policy(), pw(8, 8000));
    let mut r = Reservations::new();
    for n in 0..4 { r.reserve(&job(n), &id(1), None, &pw(2, 1000), &limit, None, 0).unwrap(); }
    // All threads are promised. The second person starts at once, up to half.
    assert_eq!(r.room(&id(1), &p, &limit, &[]).threads, 0);
    assert_eq!(r.room(&id(2), &p, &limit, &[]), pw(8, 4000));
    r.reserve(&job(9), &id(2), None, &pw(2, 1000), &pw(16, 8000), None, 0).unwrap();
    assert_eq!(r.room(&id(2), &p, &limit, &[]).threads, 2);
    // The first has his part and more: nothing new until something ends.
    assert_eq!(r.room(&id(1), &p, &limit, &[waits(1, pw(2, 1000), 2, 1)]).threads, 0);
    // "Less" for the second means a smaller part.
    let less = SharePolicy { weights: vec![(id(2), 2), (id(1), 8)], ..policy() };
    assert_eq!(r.room(&id(2), &less, &limit, &[]).threads, 0);
}
#[test]
fn ram_goes_in_turns() {
    let (p, limit) = (policy(), pw(8, 8000));
    let mut r = Reservations::new();
    for n in 0..3 { r.reserve(&job(n), &id(1), None, &pw(1, 2000), &limit, None, 0).unwrap(); }
    // 2000 are free and both wait: the second person has nothing yet and goes first.
    let both = [waits(1, pw(1, 2000), 2, 1), waits(2, pw(1, 2000), 2, 50)];
    assert_eq!(r.room(&id(1), &p, &limit, &both).ram_mib, 0);
    assert_eq!(r.room(&id(2), &p, &limit, &both).ram_mib, 2000);
    assert_eq!(r.before(&id(1), &p, &limit, &both).iter().map(|w| w.user.clone()).collect::<Vec<_>>(), vec![id(2)]);
    // The same for both: who waits longer.
    let r = Reservations::new();
    assert_eq!(r.room(&id(2), &p, &limit, &both).ram_mib, 6000);
    assert_eq!(r.room(&id(1), &p, &limit, &both).ram_mib, 8000);
    // Who asks for more than there is keeps nobody out.
    assert_eq!(r.room(&id(1), &p, &limit, &[waits(2, pw(1, 9000), 1, 0)]), limit);
}
proptest! {
    #[test]
    fn room_keeps_ram_safe_and_never_blocks_all(
        jobs in prop::collection::vec((1u8..5, 1u32..5, 1u64..3000), 0..8),
        wait in prop::collection::vec((1u8..5, 1u32..9, 1u64..3000, 1u32..30, 0u64..9), 0..6),
        w in 0u8..12,
    ) {
        let limit = pw(8, 8000);
        let p = SharePolicy { weights: vec![(id(1), w)], ..policy() };
        let mut r = Reservations::new();
        for (n, (u, t, m)) in jobs.iter().enumerate() { let _ = r.reserve(&job(n as u32), &id(*u), None, &pw(*t, *m), &pw(100, 8000), None, 0); }
        let waiting: Vec<Waiting> = wait.iter().map(|(u, t, m, all, s)| waits(*u, pw(*t, *m), *all, *s)).collect();
        for u in 1..5 {
            let free = r.room(&id(u), &p, &limit, &waiting);
            prop_assert!(free.ram_mib + r.used().ram_mib <= limit.ram_mib);
            prop_assert!(free.threads <= limit.threads);
        }
        // Somebody of those who wait is always the next one: nothing is kept from him.
        if !waiting.is_empty() {
            prop_assert!(waiting.iter().any(|w| r.before(&w.part_of, &p, &limit, &waiting).is_empty()));
        }
    }
}
