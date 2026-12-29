use super::*;
use proptest::prelude::*;
const T: Time = 1_800_000_000;
fn key(n: u8) -> SigningKey { SigningKey::from_bytes(&[n; 32]) }
fn id(n: u8) -> PeerId { peer_id(&key(n)) }
fn add(n: u8, role: Role) -> Edit { Edit::Add { peer: id(n), person: format!("P{n}"), pc_name: format!("PC{n}"), role } }
/// Group of owner 1 with members 2 and 3; 200 is the recovery key.
fn book() -> (TrustBook, GroupId) {
    let mut b = TrustBook::new();
    let g = b.trust_group(&new_group(&key(1), "Team", false, "P1", "PC1", &id(200), T), T).unwrap();
    b.edit(&key(1), &g, &add(2, Role::Member), T).unwrap();
    b.edit(&key(1), &g, &add(3, Role::Member), T).unwrap();
    (b, g)
}
fn next(b: &TrustBook, g: &GroupId, f: impl FnOnce(&mut Roster)) -> Roster { let mut r = b.roster(g).unwrap().clone(); r.version += 1; f(&mut r); r }
fn pass(g: &GroupId, giver: u8, guest: u8, sharer: u8) -> Pass {
    Pass { id: PassId("p1".into()), group: g.clone(), giver: id(giver), guest: id(guest), guest_name: "Guest".into(), sharer: id(sharer), limit: Power { threads: 2, ..Default::default() }, not_before: T, expires: T + 3600 }
}
fn cancel(by: u8) -> Signed { sign(&key(by), D_CANCEL, &Cancel { pass: PassId("p1".into()), at: T }) }
fn is_member(a: Result<Access>) -> bool { matches!(a, Ok(Access::Member { role: Role::Member, .. })) }
fn not_allowed<X>(r: Result<X>) -> bool { matches!(r, Err(PsError::NotAllowed(_))) }

#[test]
fn signatures() {
    let c = Cancel { pass: PassId("p1".into()), at: 1 };
    let s = sign(&key(1), D_CANCEL, &c);
    assert_eq!(s, sign(&key(1), D_CANCEL, &c));
    assert_eq!(open::<Cancel>(D_CANCEL, &s).unwrap(), c);
    assert!(not_allowed(open::<Cancel>(D_PASS, &s)));
    let change = |f: &dyn Fn(&mut Signed)| { let mut x = s.clone(); f(&mut x); open::<Cancel>(D_CANCEL, &x).is_err() };
    assert!(change(&|x| x.bytes[1] ^= 1));
    assert!(change(&|x| x.sig[5] ^= 1));
    assert!(change(&|x| x.sig.truncate(63)));
    assert!(change(&|x| x.sig.clear()));
    assert!(change(&|x| x.signer = id(2)));
    assert!(change(&|x| x.signer = PeerId("00".repeat(32))));
    assert!(change(&|x| x.signer = PeerId(x.signer.0.to_uppercase())));
    assert!(change(&|x| x.signer = PeerId("zz".into())));
    // Signed correctly, but not readable or with extra bytes.
    let raw = |bytes: Vec<u8>| { let sig = key(1).sign(&covered(D_CANCEL, &bytes)).to_bytes().to_vec(); Signed { signer: id(1), bytes, sig } };
    assert!(open::<Cancel>(D_CANCEL, &raw(vec![])).is_err());
    assert!(open::<Cancel>(D_CANCEL, &raw(vec![0xff; 40])).is_err());
    assert!(open::<Cancel>(D_CANCEL, &raw([s.bytes.clone(), vec![0]].concat())).is_err());
    assert!(open::<Cancel>(D_CANCEL, &raw(vec![0; MAX_SIGNED + 1])).is_err());
}
#[test]
fn members_and_lease() {
    let (b, g) = book();
    assert!(is_member(b.access(&id(3), &id(2), T)));
    assert!(matches!(b.access(&id(2), &id(1), T), Ok(Access::Member { role: Role::Owner, .. })));
    assert!(not_allowed(b.access(&id(3), &id(4), T)));
    assert!(not_allowed(b.access(&id(4), &id(2), T)));
    assert!(is_member(b.access(&id(3), &id(2), T + LEASE_SECS - 1)));
    assert!(matches!(b.access(&id(3), &id(2), T + LEASE_SECS), Err(PsError::Expired(_))));
    assert!(b.access(&id(3), &id(1), T + 10 * LEASE_SECS).is_ok());
    let mut b = b;
    b.edit(&key(1), &g, &Edit::Renew, T + LEASE_SECS).unwrap();
    assert!(is_member(b.access(&id(3), &id(2), T + LEASE_SECS)));
}
#[test]
fn only_owners_change_the_group() {
    let (mut b, g) = book();
    assert!(not_allowed(b.edit(&key(2), &g, &Edit::Renew, T)));
    let r = next(&b, &g, |r| r.members[1].role = Role::Owner);
    assert!(not_allowed(b.put_roster(&sign(&key(2), D_ROSTER, &r), T))); // makes himself owner
    assert!(not_allowed(b.put_roster(&sign(&key(9), D_ROSTER, &r), T)));
    assert!(b.put_roster(&sign(&key(1), D_ROSTER, &r), T).unwrap());
    b.edit(&key(2), &g, &Edit::SetOwner { peer: id(1), owner: false }, T).unwrap();
    assert!(not_allowed(b.edit(&key(1), &g, &Edit::Renew, T)));
    assert!(b.edit(&key(2), &g, &Edit::SetOwner { peer: id(2), owner: false }, T).is_err());
    assert!(b.edit(&key(2), &g, &Edit::Remove { peer: id(2) }, T).is_err());
}
#[test]
fn hostile_rosters() {
    let (mut b, g) = book();
    let mut refuse = |f: &dyn Fn(&mut Roster)| { let r = next(&b, &g, f); let x = b.put_roster(&sign(&key(1), D_ROSTER, &r), T); assert!(x.is_err(), "{x:?}"); };
    refuse(&|r| r.valid_until = T + 48 * 3600);
    refuse(&|r| r.version = u64::MAX);
    refuse(&|r| r.members.clear());
    refuse(&|r| r.members[0].role = Role::Member);
    refuse(&|r| r.members.push(r.members[1].clone()));
    refuse(&|r| r.members[1].peer = PeerId("../x".into()));
    refuse(&|r| r.members[1].joined = u64::MAX);
    refuse(&|r| r.members[1].removed = Some(u64::MAX));
    refuse(&|r| r.members[1].person = "a\nb".into());
    refuse(&|r| r.name = "x".repeat(300));
    refuse(&|r| r.group = GroupId("other".into()));
    refuse(&|r| r.recovery_key = PeerId(String::new()));
    refuse(&|r| for n in 0..600u16 { let mut m = r.members[1].clone(); m.peer = peer_id(&SigningKey::from_bytes(blake3::hash(&n.to_le_bytes()).as_bytes())); r.members.push(m); });
    // An unknown group is never taken by put_roster; trust_group needs an owner's signature.
    let mut empty = TrustBook::new();
    let s = b.rosters().pop().unwrap();
    assert!(not_allowed(empty.put_roster(&s, T)));
    assert!(not_allowed(empty.trust_group(&sign(&key(2), D_ROSTER, b.roster(&g).unwrap()), T)));
    empty.trust_group(&s, T).unwrap();
}
#[test]
fn stale_never_wins() {
    let (mut b, g) = book();
    let old = b.rosters().pop().unwrap();
    b.edit(&key(1), &g, &Edit::Remove { peer: id(2) }, T + 5).unwrap();
    assert!(!b.put_roster(&old, T + 6).unwrap());
    assert!(!b.put_roster(&old, T + 6).unwrap());
    assert!(not_allowed(b.access(&id(3), &id(2), T + 6)));
}
#[test]
fn removal_survives_two_owners_at_once() {
    let (mut a, g) = book();
    a.edit(&key(1), &g, &Edit::SetOwner { peer: id(2), owner: true }, T).unwrap();
    let mut b = a.clone();
    let mut c = a.clone(); // a PC that hears both
    let removed = a.edit(&key(1), &g, &Edit::Remove { peer: id(3) }, T + 10).unwrap();
    let renewed: Vec<_> = (0..3).map(|i| b.edit(&key(2), &g, &Edit::Renew, T + 11 + i).unwrap()).collect();
    for s in [&removed].into_iter().chain(&renewed) { let _ = c.put_roster(s, T + 20); }
    assert!(not_allowed(c.access(&id(1), &id(3), T + 20)));
    // The other order: newer versions first, the removal is older than what is held.
    assert!(b.put_roster(&removed, T + 20).unwrap());
    assert!(not_allowed(b.access(&id(1), &id(3), T + 20)));
    // The next version of that owner carries it to everyone.
    let s = b.edit(&key(2), &g, &Edit::Renew, T + 21).unwrap();
    assert!(open::<Roster>(D_ROSTER, &s).unwrap().active(&id(3)).is_none());
    // Only an owner's restore brings him back.
    b.edit(&key(2), &g, &Edit::Restore { peer: id(3) }, T + 5).unwrap();
    assert!(is_member(b.access(&id(1), &id(3), T + 22)));
    // An old removal does not count again.
    assert!(!b.put_roster(&removed, T + 23).unwrap());
    assert!(is_member(b.access(&id(1), &id(3), T + 23)));
}
#[test]
fn same_version_gives_the_same_winner() {
    let (mut a, g) = book();
    a.edit(&key(1), &g, &Edit::SetOwner { peer: id(2), owner: true }, T).unwrap();
    let mut x = a.clone();
    let mut y = a.clone();
    let s1 = x.edit(&key(1), &g, &Edit::Rename { name: "One".into() }, T).unwrap();
    let s2 = y.edit(&key(2), &g, &Edit::Rename { name: "Two".into() }, T).unwrap();
    x.put_roster(&s2, T).unwrap();
    y.put_roster(&s1, T).unwrap();
    assert_eq!(x.roster(&g), y.roster(&g));
    // A removed owner cannot use the tie to come back.
    let mut z = a.clone();
    z.edit(&key(1), &g, &Edit::Remove { peer: id(2) }, T).unwrap();
    for n in 0..20 { let r = next(&a, &g, |r| r.name = format!("n{n}")); assert!(not_allowed(z.put_roster(&sign(&key(2), D_ROSTER, &r), T))); }
}
#[test]
fn a_pc_that_was_away_follows_the_owners() {
    let (mut b, g) = book();
    let away = b.clone();
    b.edit(&key(1), &g, &Edit::SetOwner { peer: id(2), owner: true }, T + 1).unwrap();
    b.edit(&key(2), &g, &Edit::Remove { peer: id(1) }, T + 2).unwrap();
    b.edit(&key(2), &g, &add(4, Role::Owner), T + 3).unwrap();
    b.edit(&key(4), &g, &Edit::Remove { peer: id(2) }, T + 4).unwrap();
    for i in 0..5 { b.edit(&key(4), &g, &Edit::Renew, T + 5 + i).unwrap(); }
    let mut late = away.clone();
    for s in b.rosters() { late.put_roster(&s, T + 20).unwrap(); }
    assert_eq!(late.roster(&g), b.roster(&g));
    // Without the steps the newest one alone must be refused.
    let mut alone = away;
    assert!(not_allowed(alone.put_roster(b.rosters().last().unwrap(), T + 20)));
}
#[test]
fn recovery_adds_one_owner_only() {
    let (code, k) = new_recovery();
    let mut b = TrustBook::new();
    let g = b.trust_group(&new_group(&key(1), "T", false, "P1", "PC1", &peer_id(&k), T), T).unwrap();
    b.edit(&key(1), &g, &add(2, Role::Member), T).unwrap();
    let away = b.clone();
    let refuse = |f: &dyn Fn(&mut Roster)| { let mut b = away.clone(); let r = next(&b, &g, f); let x = b.put_roster(&sign(&k, D_ROSTER, &r), T); assert!(x.is_err(), "{x:?}"); };
    let new = |n: u8, role| Member { peer: id(n), person: "N".into(), pc_name: "N".into(), role, joined: T, removed: None };
    refuse(&|_| {});
    refuse(&|r| r.members.push(new(5, Role::Member)));
    refuse(&|r| { r.members.push(new(5, Role::Owner)); r.members.push(new(6, Role::Owner)); });
    refuse(&|r| { r.members.push(new(5, Role::Owner)); r.members[0].removed = Some(T); });
    refuse(&|r| { r.members.push(new(5, Role::Owner)); r.members.remove(1); });
    refuse(&|r| { r.members.push(new(5, Role::Owner)); r.name = "X".into(); });
    refuse(&|r| { r.members.push(new(5, Role::Owner)); r.recovery_key = id(5); });
    assert!(b.recover(&new_recovery().0, &g, &id(5), "N", "N", T).is_err());
    b.recover(&code, &g, &id(5), "N", "N", T + 9 * LEASE_SECS).unwrap();
    b.edit(&key(5), &g, &Edit::Remove { peer: id(1) }, T + 9 * LEASE_SECS).unwrap();
    // The way through the recovery step works for a PC that was away.
    let mut late = away.clone();
    for s in b.rosters() { late.put_roster(&s, T + 9 * LEASE_SECS).unwrap(); }
    assert_eq!(late.roster(&g), b.roster(&g));
    // A member of today can be made owner; a removed one cannot use the code.
    let mut m = away.clone();
    m.recover(&code, &g, &id(2), "", "", T).unwrap();
    let mut m = away;
    m.edit(&key(1), &g, &Edit::Remove { peer: id(2) }, T).unwrap();
    assert!(not_allowed(m.recover(&code, &g, &id(2), "", "", T)));
}
#[test]
fn recovery_code_text() {
    for _ in 0..50 {
        let (code, k) = new_recovery();
        assert_eq!(code.len(), 39);
        assert_eq!(recovery_key(&code).unwrap().to_bytes(), k.to_bytes());
        assert_eq!(recovery_key(&code.to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l")).unwrap().to_bytes(), k.to_bytes());
        let chars: Vec<char> = code.replace('-', "").chars().collect();
        for i in 0..chars.len() {
            let mut x = chars.clone();
            x[i] = if x[i] == '7' { '8' } else { '7' };
            assert!(recovery_key(&x.iter().collect::<String>()).is_err());
            if i > 0 && chars[i] != chars[i - 1] { let mut x = chars.clone(); x.swap(i, i - 1); assert!(recovery_key(&x.iter().collect::<String>()).is_err()); }
        }
    }
    for c in ["", "ABCD", "UUUU-UUUU", &"A".repeat(5000), "\u{e9}"] { assert!(recovery_key(c).is_err()); }
}
#[test]
fn passes() {
    let (b, g) = book();
    let with = |p: &Pass, by: u8| { let mut b = b.clone(); b.put_pass(&sign(&key(by), D_PASS, p), T).map(|_| b) };
    let good = with(&pass(&g, 2, 9, 3), 2).unwrap();
    assert!(matches!(good.access(&id(3), &id(9), T), Ok(Access::Guest { giver_person, .. }) if giver_person == "P2"));
    assert!(good.access(&id(1), &id(9), T).is_err()); // only on this sharer
    assert!(matches!(good.access(&id(3), &id(9), T + 3600), Err(PsError::Expired(_))));
    assert!(matches!(good.access(&id(3), &id(9), T - 1), Err(PsError::NotReady(_))));
    // Refused: guest passes on, wrong signer, unknown group, guest in the group.
    assert!(not_allowed(good.clone().put_pass(&sign(&key(9), D_PASS, &Pass { id: PassId("p2".into()), ..pass(&g, 9, 10, 3) }), T)));
    assert!(with(&pass(&g, 2, 9, 3), 9).is_err());
    assert!(with(&pass(&GroupId("zz".into()), 2, 9, 3), 2).is_err());
    assert!(with(&pass(&g, 2, 1, 3), 2).is_err());
    assert!(with(&pass(&g, 2, 2, 3), 2).is_err());
    assert!(with(&Pass { expires: T, ..pass(&g, 2, 9, 3) }, 2).is_err());
    assert!(with(&Pass { expires: u64::MAX, ..pass(&g, 2, 9, 3) }, 2).is_err());
    assert!(with(&Pass { id: PassId("../x".into()), ..pass(&g, 2, 9, 3) }, 2).is_err());
    // Ends with its giver, with his lease, and when the guest becomes a removed member.
    let mut x = good.clone();
    x.edit(&key(1), &g, &Edit::Remove { peer: id(2) }, T).unwrap();
    assert!(not_allowed(x.access(&id(3), &id(9), T)));
    let mut long = with(&Pass { expires: T + 5 * LEASE_SECS, ..pass(&g, 2, 9, 3) }, 2).unwrap();
    assert!(matches!(long.access(&id(3), &id(9), T + LEASE_SECS), Err(PsError::Expired(_))));
    long.edit(&key(1), &g, &add(9, Role::Member), T).unwrap();
    assert!(is_member(long.access(&id(3), &id(9), T)));
    long.edit(&key(1), &g, &Edit::Remove { peer: id(9) }, T).unwrap();
    assert!(not_allowed(long.access(&id(3), &id(9), T)));
    // The same number with other content is refused; the guest keeps his own pass without rights.
    assert!(good.clone().put_pass(&sign(&key(2), D_PASS, &Pass { expires: T + 9999, ..pass(&g, 2, 9, 3) }), T).is_err());
    let mut own = TrustBook::new();
    let s = sign(&key(2), D_PASS, &pass(&g, 2, 9, 3));
    assert!(own.keep_own_pass(&s, &id(9), T).unwrap());
    assert!(own.keep_own_pass(&s, &id(8), T).is_err());
    assert!(own.access(&id(3), &id(9), T).is_err());
}
#[test]
fn cancels() {
    let (mut b, g) = book();
    b.edit(&key(1), &g, &add(4, Role::Member), T).unwrap();
    let p = sign(&key(2), D_PASS, &pass(&g, 2, 9, 3));
    for by in [2, 3, 1] {
        let mut x = b.clone();
        x.put_pass(&p, T).unwrap();
        assert!(x.put_cancel(&cancel(by), T).unwrap());
        assert!(!x.put_cancel(&cancel(by), T).unwrap());
        assert!(not_allowed(x.access(&id(3), &id(9), T)));
        // Before the pass.
        let mut x = b.clone();
        x.put_cancel(&cancel(by), T).unwrap();
        x.put_pass(&p, T).unwrap();
        assert!(not_allowed(x.access(&id(3), &id(9), T)));
    }
    // The guest, another member or a stranger cannot cancel.
    let mut x = b.clone();
    x.put_pass(&p, T).unwrap();
    for by in [9, 4, 50] { assert!(not_allowed(x.put_cancel(&cancel(by), T))); }
    assert!(x.access(&id(3), &id(9), T).is_ok());
    let mut x = b.clone();
    x.put_cancel(&cancel(4), T).unwrap();
    assert!(not_allowed(x.put_cancel(&cancel(50), T)));
    x.put_pass(&p, T).unwrap();
    assert!(x.access(&id(3), &id(9), T).is_ok());
    // An owner's cancel stays after he is no owner any more, also from the database.
    x.put_cancel(&cancel(1), T).unwrap();
    x.edit(&key(1), &g, &Edit::SetOwner { peer: id(4), owner: true }, T).unwrap();
    x.edit(&key(4), &g, &Edit::SetOwner { peer: id(1), owner: false }, T).unwrap();
    let x: TrustBook = serde_json::from_str(&serde_json::to_string(&x).unwrap()).unwrap();
    assert!(not_allowed(x.access(&id(3), &id(9), T)));
}
#[test]
fn strongest_right_wins() {
    let (mut b, _) = book();
    let g2 = b.trust_group(&new_group(&key(3), "Mine", true, "P3", "PC3", &id(201), T), T).unwrap();
    b.put_pass(&sign(&key(3), D_PASS, &pass(&g2, 3, 2, 3)), T).unwrap();
    assert!(is_member(b.access(&id(3), &id(2), T))); // member beats guest
    b.edit(&key(3), &g2, &add(1, Role::Member), T).unwrap();
    assert!(matches!(b.access(&id(3), &id(1), T), Ok(Access::Member { role: Role::Owner, .. })));
    b.forget_group(&g2);
    assert!(b.roster(&g2).is_none() && b.passes().is_empty());
}
#[test]
fn database_round_trip() {
    let (mut b, g) = book();
    b.put_pass(&sign(&key(2), D_PASS, &pass(&g, 2, 9, 3)), T).unwrap();
    b.edit(&key(1), &g, &Edit::Remove { peer: id(3) }, T).unwrap();
    let c: TrustBook = postcard::from_bytes(&postcard::to_stdvec(&b).unwrap()).unwrap();
    assert_eq!((c.rosters(), c.passes(), c.roster(&g)), (b.rosters(), b.passes(), b.roster(&g)));
    let text = serde_json::to_string(&b).unwrap();
    assert_eq!(serde_json::from_str::<TrustBook>(&text).unwrap().roster(&g), b.roster(&g));
}
#[test]
fn speed() {
    let (mut b, g) = book();
    for n in 10..110 { b.edit(&key(1), &g, &add(n, Role::Member), T).unwrap(); }
    b.put_pass(&sign(&key(2), D_PASS, &pass(&g, 2, 9, 3)), T).unwrap();
    let t = std::time::Instant::now();
    for _ in 0..1000 { b.access(&id(3), &id(9), T).unwrap(); }
    println!("access, 103 members, with making both ids: {:?} each", t.elapsed() / 1000);
}
proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    /// Whatever arrives, in any order: nobody but owners changes the group, versions never go
    /// back, a removed PC stays out until an owner restores it.
    #[test]
    fn roster_rules(ops in prop::collection::vec((0u8..6, 1u8..7, 1u8..7), 1..25), order in any::<u64>()) {
        let (mut b, g) = book();
        let mut sent = b.rosters();
        for (i, (op, by, who)) in ops.iter().enumerate() {
            let t = T + i as u64;
            let before = b.roster(&g).unwrap().clone();
            let e = match op { 0 => add(*who, Role::Member), 1 => Edit::Remove { peer: id(*who) }, 2 => Edit::Restore { peer: id(*who) }, 3 => Edit::SetOwner { peer: id(*who), owner: true }, 4 => Edit::SetOwner { peer: id(*who), owner: false }, _ => Edit::Renew };
            // A forged version by anyone, made without the helper.
            let forged = next(&b, &g, |r| r.members.retain(|m| m.peer != id(*who) || m.role == Role::Owner));
            if !before.is_owner(&id(*by)) { prop_assert!(b.put_roster(&sign(&key(*by), D_ROSTER, &forged), t).is_err()); }
            match b.edit(&key(*by), &g, &e, t) {
                Ok(s) => { prop_assert!(before.is_owner(&id(*by))); sent.push(s); }
                Err(_) => prop_assert_eq!(b.roster(&g).unwrap(), &before),
            }
            let after = b.roster(&g).unwrap();
            prop_assert!(after.version >= before.version);
            for m in &before.members { if m.removed.is_some() && after.active(&m.peer).is_some() { let ok = before.is_owner(&id(*by)) && matches!(e, Edit::Restore { .. } | Edit::Add { .. }); prop_assert!(ok); } }
        }
        // Replaying every message in another order changes nothing.
        let end = b.roster(&g).unwrap().clone();
        for i in 0..sent.len() { let s = &sent[(i as u64).wrapping_mul(order | 1) as usize % sent.len()]; let _ = b.put_roster(s, T + 100); }
        prop_assert_eq!(b.roster(&g).unwrap(), &end);
    }
    #[test]
    fn random_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        let s = |d| { let sig = key(1).sign(&covered(d, &bytes)).to_bytes().to_vec(); Signed { signer: id(1), bytes: bytes.clone(), sig } };
        let (mut b, _) = book();
        let _ = b.put_roster(&s(D_ROSTER), T); let _ = b.trust_group(&s(D_ROSTER), T);
        let _ = b.put_pass(&s(D_PASS), T); let _ = b.put_cancel(&s(D_CANCEL), T);
    }
}
