#![no_std]
#![forbid(unsafe_code)]

use libmeros::{
    MerosError, Multiplicity::ExactlyOne, ObjectId, Provenance::Declared, RoleJoinExt, RoleTarget,
    Store,
};

fn notes() -> Result<Store, MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    let note = RoleTarget::Data("note".into());
    db.register_schema(
        "cites",
        [("from", note.clone(), ExactlyOne), ("to", note, ExactlyOne)],
    )?;
    Ok(db)
}

#[test]
fn parallel_citations_keep_independent_ids() -> Result<(), MerosError> {
    let mut db = notes()?;
    let a = db.insert("Design", Declared)?;
    let b = db.insert("Evidence", Declared)?;
    let roles = [("from", a), ("to", b)];
    let first = db.insert_relation("cites", &roles, Declared)?.object_id();
    let second = db.insert_relation("cites", &roles, Declared)?.object_id();

    assert_ne!(first, second);
    assert!(db.involving_role("cites", "from", a)?.eq([first, second]));
    assert!(db.involving_role("cites", "to", b)?.eq([first, second]));
    assert!(db.bindings_of(second)?.eq(roles));
    Ok(())
}

#[test]
fn reverse_lookup_preserves_direction_and_multiplicity() -> Result<(), MerosError> {
    let mut db = notes()?;
    let a = db.insert("Design", Declared)?;
    let b = db.insert("Evidence", Declared)?;
    let c = db.insert("Review", Declared)?;
    for (from, to) in [(a, b), (b, a), (c, b), (a, b)] {
        db.insert_relation("cites", &[("from", from), ("to", to)], Declared)?;
    }
    let links = [b].into_iter().role_join(&db, "cites", "to", "from")?;
    assert!(links.eq([(b, a), (b, c), (b, a)]));
    let sources = [b].into_iter().role_join(&db, "cites", "to", "from")?;
    let mut titles = sources.map(|(_, source)| db.get::<&str>(source).copied());
    assert_eq!(titles.next().transpose()?, Some("Design"));
    assert_eq!(titles.next().transpose()?, Some("Review"));
    assert_eq!(titles.next().transpose()?, Some("Design"));
    assert!(titles.next().is_none());
    Ok(())
}

#[test]
fn failed_batch_rolls_back_then_retry_commits_once() -> Result<(), MerosError> {
    let mut db = notes()?;
    let target = db.insert("Evidence", Declared)?;
    let group = db.create_scope([target], Declared)?.object_id();
    let missing = ObjectId::from_raw(999).unwrap();
    let before = db.revision();
    let mut abandoned = None;
    let failed = db.transaction(|tx| {
        let a = tx.insert("Draft", Declared)?;
        let link = tx.insert_relation("cites", &[("from", a), ("to", target)], Declared)?;
        abandoned = Some((a, link.object_id()));
        tx.add_member(group, a)?;
        tx.insert_relation("cites", &[("from", a), ("to", missing)], Declared)?;
        Ok(())
    });
    assert_eq!(failed, Err(MerosError::NotFound(missing)));
    assert_eq!(db.revision(), before);
    let (old_a, old_link) = abandoned.unwrap();
    assert!(!db.exists(old_a) && !db.exists(old_link));
    assert!(db.members(group)?.eq([target]));
    assert_eq!(db.involving_role("cites", "to", target)?.count(), 0);

    let (a, link) = db.transaction(|tx| {
        let a = tx.insert("Draft", Declared)?;
        tx.add_member(group, a)?;
        let link = tx.insert_relation("cites", &[("from", a), ("to", target)], Declared)?;
        Ok((a, link.object_id()))
    })?;
    assert_eq!(db.revision().as_u64(), before.as_u64() + 1);
    assert!(!db.exists(old_a) && !db.exists(old_link));
    assert!(db.contains_member(group, a)?);
    assert!(db.involving_role("cites", "to", target)?.eq([link]));
    Ok(())
}

#[test]
fn direct_members_differ_from_recursive_reachability() -> Result<(), MerosError> {
    let mut db = notes()?;
    let a = db.insert("Design", Declared)?;
    let b = db.insert("Evidence", Declared)?;
    let link = db
        .insert_relation("cites", &[("from", a), ("to", b)], Declared)?
        .object_id();
    let child = db.create_scope([a, link], Declared)?.object_id();
    let copy = db.create_scope([link, a], Declared)?.object_id();
    let parent = db.create_scope([child], Declared)?.object_id();
    assert_ne!(child, copy);
    assert!(db.same_members(child, copy)?);
    assert!(db.members(parent)?.eq([child]));
    assert!(!db.contains_member(parent, a)?);
    assert_eq!(db.reachable(parent)?, [child, a, link].into());
    db.add_member(child, parent)?;
    let reachable = db.reachable(parent)?;
    assert_eq!(reachable, [child, parent, a, link].into());
    assert!(!reachable.contains(&b));
    Ok(())
}

#[test]
fn membership_matches_the_current_view_during_a_handoff() -> Result<(), MerosError> {
    use libmeros::composition::{BoundStore, ScopeRead, StoreId, StoreSnapshot};

    let mut db = notes()?;
    let a = db.insert("A", Declared)?;
    let b = db.insert("B", Declared)?;
    let direct = db.create_scope([a], Declared)?.object_id();
    let derived = db
        .create_dynamic_scope(move |view, id| view.contains_member(direct, id).unwrap())
        .object_id();
    let missing = ObjectId::from_raw(999).unwrap();
    // Use the trait, including on Store, so an inherent method cannot mask a
    // different read path through a snapshot or transaction.
    fn check(view: &impl ScopeRead, scopes: [ObjectId; 2], current: ObjectId, other: ObjectId) {
        let missing = ObjectId::from_raw(999).unwrap();
        for scope in scopes {
            assert_eq!(view.contains_member(scope, current), Ok(true));
            assert_eq!(view.contains_member(scope, other), Ok(false));
            assert_eq!(view.contains_member(scope, missing), Ok(false));
        }
        assert_eq!(
            view.contains_member(current, other),
            Err(MerosError::NotAScope(current))
        );
        assert_eq!(
            view.contains_member(missing, current),
            Err(MerosError::NotFound(missing))
        );
    }
    let scopes = [direct, derived];
    check(&db, scopes, a, b);
    let mut db = BoundStore::bind(StoreId::new(b"test").unwrap(), db);
    let before = db.revision();
    let cancelled = db.transaction(|tx| {
        tx.remove_member(direct, a)?;
        tx.add_member(direct, b)?;
        check(tx, scopes, b, a);
        check(&StoreSnapshot::new(tx), scopes, b, a);
        tx.add_member(direct, missing)
    });
    assert_eq!(cancelled, Err(MerosError::NotFound(missing)));
    assert_eq!(db.revision(), before);
    check(&db, scopes, a, b);
    check(&StoreSnapshot::new(&db), scopes, a, b);
    db.transaction(|tx| {
        tx.remove_member(direct, a)?;
        tx.add_member(direct, b)
    })?;
    assert_eq!(db.revision(), before.after_one_advance());
    check(&db, scopes, b, a);
    Ok(())
}

#[test]
fn malformed_citations_leave_the_store_unchanged() -> Result<(), MerosError> {
    let mut db = notes()?;
    let a = db.insert("Design", Declared)?;
    let group = db.create_scope([a], Declared)?.object_id();
    let b = db.insert("Evidence", Declared)?;
    let before = db.revision();
    assert!(matches!(
        db.insert_relation("cites", &[("from", a)], Declared),
        Err(MerosError::MissingRole { schema, role }) if schema == "cites" && role == "to"
    ));
    assert!(matches!(
        db.insert_relation("cites", &[("from", a), ("to", group)], Declared),
        Err(MerosError::TypeMismatch { .. })
    ));
    assert_eq!(db.revision(), before);
    assert!(matches!(
        db.insert_relation("cites", &[("from", a), ("to", a), ("to", b)], Declared),
        Err(MerosError::MultiplicityViolation { actual: 2, .. })
    ));
    assert_eq!(db.revision(), before);
    assert_eq!(db.relations_of("cites")?.count(), 0);
    Ok(())
}

#[test]
fn empty_involvement_still_requires_a_registered_schema() -> Result<(), MerosError> {
    use libmeros::composition::{IndexedQuery, QueryEngine};

    let db = notes()?;
    assert_eq!(
        IndexedQuery.involving_any(&db, "unknown", &[]),
        Err(MerosError::SchemaNotFound("unknown".into()))
    );
    assert!(IndexedQuery.involving_any(&db, "cites", &[])?.is_empty());
    Ok(())
}
