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
