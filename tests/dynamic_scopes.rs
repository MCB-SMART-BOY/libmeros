//! A computed membership edge contributes to reads but never blocks deletion.
use libmeros::composition::{CapabilityProvider, ObjectRead, REQUIRED_PROFILES};
use libmeros::{
    AlgebraicAnnotation::Transitive, MerosError, Multiplicity::ExactlyOne, ObjectId,
    Provenance::Declared, RoleTarget, Store,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

fn above_one(db: &Store, id: ObjectId) -> bool {
    db.get::<u8>(id).is_ok_and(|&v| v > 1)
}

#[test]
fn only_effective_writes_invalidate_both_cached_views() -> Result<(), MerosError> {
    let mut db = Store::new();
    assert_eq!(db.revision().as_u64(), 0);
    db.register_type::<u8>("tag")?;
    let a = db.insert(1u8, Declared)?;
    let b = db.insert(2u8, Declared)?;
    let scans = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let counts = scans.clone();
    let all = db
        .create_dynamic_scope(move |_, _| {
            counts[0].fetch_add(1, Relaxed);
            true
        })
        .object_id();
    let counts = scans.clone();
    let active = db
        .create_dynamic_scope(move |s, id| {
            counts[1].fetch_add(1, Relaxed);
            s.schema("pair").is_some() && above_one(s, id)
        })
        .object_id();

    // Registration, two inserts and two predicate declarations each advance once.
    let mut revision = 5;
    let mut cold = true;
    let mut check = |s: &Store, changed: bool, expected: &[ObjectId]| {
        revision += u64::from(changed);
        let live = s.object_ids();
        let visits = if cold || changed { live.len() } else { 0 };
        cold = false;
        for _ in 0..2 {
            assert!(s.members(all).unwrap().eq(live.iter().copied()));
            assert!(s.view(all).unwrap().iter().eq(live.iter().copied()));
            assert!(s.view(active).unwrap().iter().eq(expected.iter().copied()));
            assert_eq!(s.contains_member(active, b).unwrap(), expected.contains(&b));
        }
        assert_eq!(s.snapshot().revision().as_u64(), revision);
        assert_eq!(s.revision().as_u64(), revision);
        for count in scans.iter() {
            assert_eq!(count.swap(0, Relaxed), visits, "revision {revision}");
        }
    };
    check(&db, false, &[]);
    db.register_type::<u8>("tag")?;
    assert!(matches!(
        db.register_type::<u8>("other"),
        Err(MerosError::TypeConflict { .. })
    ));
    assert!(matches!(
        db.register_type::<i8>("tag"),
        Err(MerosError::KeyConflict { .. })
    ));
    assert!(matches!(
        db.register_type::<i8>(""),
        Err(MerosError::EmptyKey(_))
    ));
    check(&db, false, &[]);
    db.register_type::<i8>("other")?;
    check(&db, true, &[]);
    let roles = || {
        [
            ("src", RoleTarget::Any, ExactlyOne),
            ("dst", RoleTarget::Any, ExactlyOne),
        ]
    };
    let transitive = |dst: &str| Transitive {
        r_from: "src".into(),
        r_to: dst.into(),
    };
    db.register_schema("pair", roles())?;
    check(&db, true, &[b]);
    assert!(matches!(
        db.register_schema("pair", roles()),
        Err(MerosError::SchemaExists(_))
    ));
    assert!(matches!(
        db.register_schema("", roles()),
        Err(MerosError::EmptyKey(_))
    ));
    assert!(matches!(
        db.declare_algebra("absent", transitive("dst")),
        Err(MerosError::SchemaNotFound(_))
    ));
    assert!(matches!(
        db.declare_algebra("pair", transitive("unknown")),
        Err(MerosError::UnknownRole { .. })
    ));
    check(&db, false, &[b]);
    db.declare_algebra("pair", transitive("dst"))?;
    check(&db, true, &[b]);
    assert!(matches!(
        db.declare_algebra("pair", transitive("dst")),
        Err(MerosError::IncompatibleAnnotation { .. })
    ));
    check(&db, false, &[b]);

    let c = db.insert(3u8, Declared)?;
    assert_eq!(c.as_raw(), active.as_raw() + 1);
    check(&db, true, &[b, c]);
    db.update_payload(a, 4u8, Declared)?;
    check(&db, true, &[a, b, c]);
    db.remove(c)?;
    check(&db, true, &[a, b]);
    let group = db.create_scope([a], Declared)?.object_id();
    check(&db, true, &[a, b]);
    db.add_member(group, b)?;
    check(&db, true, &[a, b]);
    db.transaction(|tx| tx.add_member(group, b))?;
    db.add_member(group, b)?;
    db.remove_member(group, all)?;
    assert_eq!(db.add_member(group, c), Err(MerosError::NotFound(c)));
    check(&db, false, &[a, b]);
    db.remove_member(group, b)?;
    check(&db, true, &[a, b]);
    db.insert_relation("pair", &[("src", a), ("dst", b)], Declared)?;
    check(&db, true, &[a, b]);
    db.transaction(|tx| tx.update_payload(b, 0u8, Declared))?;
    check(&db, true, &[a]);
    Ok(())
}

#[test]
fn a_dynamic_scope_is_an_object_with_read_only_membership() -> Result<(), MerosError> {
    assert!(!REQUIRED_PROFILES.contains(&"scope.dynamic"));
    assert!(!REQUIRED_PROFILES.contains(&"transaction.base"));
    assert!(Store::capability().profiles.contains(&"scope.dynamic"));
    let mut db = Store::new();
    db.register_type::<u8>("tag")?;
    let a = db.insert(1u8, Declared)?;
    let b = db.insert(2u8, Declared)?;
    let c = db.insert(3u8, Declared)?;
    let d = db.create_dynamic_scope(above_one).object_id();
    assert!(db.is_scope(d) && !db.is_relation(d));
    assert_eq!(db.as_scope(d).unwrap().object_id(), d);
    assert_eq!(db.type_key(d), None);
    assert_eq!(db.provenance_of(d), Some(Declared));
    assert_eq!(db.get::<u8>(d), Err(MerosError::NotADataObject(d)));
    assert_eq!(
        db.add_member(d, a),
        Err(MerosError::PredicateDefinedMembership(d))
    );
    assert_eq!(
        db.remove_member(d, b),
        Err(MerosError::PredicateDefinedMembership(d))
    );

    let bc = db.create_scope([b, c], Declared)?.object_id();
    let ab = db.create_scope([a, b], Declared)?.object_id();
    let other = db
        .create_dynamic_scope(move |s, id| {
            s.type_key(id) == Some("tag") && s.view(bc).unwrap().iter().any(|member| member == id)
        })
        .object_id();
    assert_ne!(other, d);
    for same in [bc, other] {
        assert!(db.is_subset(same, d)? && db.is_subset(d, same)?);
        assert!(db.same_members(d, same)?);
    }
    assert!(!db.is_subset(ab, d)? && !db.same_members(d, ab)?);
    assert!(db.contains_member(d, b)? && !db.contains_member(d, a)?);
    db.remove_member(bc, b)?;
    assert!(db.members(other)?.eq([c]));
    for small in [other, bc] {
        assert!(db.is_subset(small, d)?);
        assert!(!db.same_members(d, small)? && !db.same_members(small, d)?);
    }

    let outer = db.create_scope([], Declared)?.object_id();
    db.add_member(outer, d)?;
    let holder = db.create_scope([d], Declared)?.object_id();
    assert_eq!(db.reachable(outer)?, [d, b, c].into());
    assert_eq!(
        db.remove(d),
        Err(MerosError::Referenced {
            object: d,
            blockers: vec![outer, holder]
        })
    );
    db.transaction(|tx| tx.delete_batch([outer, d, holder]))?;
    assert!([outer, d, holder].into_iter().all(|id| !db.exists(id)));

    let key = db.register_schema("base", [("r", RoleTarget::Any, ExactlyOne)])?;
    db.register_schema("ref", [("r", RoleTarget::RelationOf(key), ExactlyOne)])?;
    let base = db
        .insert_relation("base", &[("r", other)], Declared)?
        .object_id();
    let reference = db
        .insert_relation("ref", &[("r", base)], Declared)?
        .object_id();
    for (object, blocker) in [(other, base), (base, reference)] {
        assert_eq!(
            db.remove(object),
            Err(MerosError::Referenced {
                object,
                blockers: vec![blocker]
            })
        );
    }
    db.transaction(|tx| tx.delete_batch([other, base, reference]))?;
    assert!(
        [other, base, reference]
            .into_iter()
            .all(|id| !db.exists(id))
    );
    Ok(())
}

#[test]
fn membership_cycles_terminate_and_computed_edges_do_not_block_removal() -> Result<(), MerosError> {
    let mut db = Store::new();
    let s = db.create_scope([], Declared)?.object_id();
    let d = db.create_dynamic_scope(move |_, id| id == s).object_id();
    db.add_member(s, d)?;
    assert_eq!(db.reachable(s)?, [s, d].into());
    assert_eq!(
        db.remove(d),
        Err(MerosError::Referenced {
            object: d,
            blockers: vec![s]
        })
    );
    db.remove(s)?;
    assert!(db.view(d)?.is_empty());
    Ok(())
}

#[test]
fn creation_rolls_back_without_reusing_identity() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<u8>("tag")?;
    let b = db.insert(2u8, Declared)?;
    let rev = db.revision();
    let mut tx = db.begin_transaction();
    let gone = tx.create_dynamic_scope(above_one)?.object_id();
    assert!(tx.members(gone)?.eq([b]));
    drop(tx);
    assert!(!db.exists(gone));
    assert_eq!(db.revision(), rev);
    let live = db
        .transaction(|tx| tx.create_dynamic_scope(above_one))?
        .object_id();
    assert!(live > gone);
    let mut tx = db.begin_transaction();
    let err = MerosError::NotFound(gone);
    assert_eq!(tx.remove(gone), Err(err.clone()));
    assert_eq!(tx.create_dynamic_scope(above_one), Err(err));
    drop(tx);
    assert_eq!(db.revision().as_u64(), rev.as_u64() + 1);
    assert!(db.members(live)?.eq([b]));
    let extra = db.insert(3u8, Declared)?;
    assert!(db.members(live)?.eq([b, extra]));
    Ok(())
}
