//! Snapshots anchor reads. Set algebra itself is tested in set_laws.
use libmeros::composition::{
    MerosError, Multiplicity::*, ObjectId, Provenance::Declared, RoleJoinExt, RoleTarget::Any,
    ScopeView, Store,
};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

fn store() -> Store {
    let mut db = Store::new();
    db.register_type::<u8>("tag").unwrap();
    db
}

#[test]
fn snapshots_observe_own_writes_but_revision_only_moves_at_commit() -> Result<(), MerosError> {
    let mut db = store();
    let base = db.insert(1u8, Declared)?;
    let rev = db.revision();
    for commit in [false, true] {
        let mut tx = db.begin_transaction();
        let id = tx.insert(2u8, Declared)?;
        let snap = tx.snapshot();
        assert_eq!(snap.get::<u8>(base)?, &1);
        assert_eq!(snap.get::<u8>(id)?, &2);
        assert_eq!(snap.type_key(id), Some("tag"));
        assert_eq!(snap.revision(), rev);
        if commit {
            tx.commit()?;
        } else {
            drop(tx);
        }
        let fresh = db.snapshot();
        assert_eq!(fresh.revision(), db.revision());
        assert_eq!(fresh.revision().as_u64(), rev.as_u64() + u64::from(commit));
        assert_eq!(fresh.exists(id), commit);
    }
    Ok(())
}

#[test]
fn a_new_chain_recomputes_but_a_stored_predicate_only_reruns_after_mutation()
-> Result<(), MerosError> {
    let mut db = store();
    let a = db.insert(1u8, Declared)?;
    let b = db.insert(2u8, Declared)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&calls);
    let dynamic = db
        .create_dynamic_scope(move |db, id| {
            hits.fetch_add(1, Relaxed);
            db.get::<u8>(id).is_ok_and(|&n| n > 1)
        })
        .object_id();
    let pulls = Cell::new(0);
    let read = |db: &Store| -> Result<Vec<_>, MerosError> {
        let snap = db.snapshot();
        let chain = snap
            .members(dynamic)?
            .inspect(|_| pulls.set(pulls.get() + 1));
        Ok(chain.collect())
    };
    let revision = db.revision();
    assert_eq!(read(&db)?, [b]);
    let cold = calls.load(Relaxed);
    assert!(cold > 0);
    assert_eq!(read(&db)?, [b]);
    assert_eq!(calls.load(Relaxed), cold);
    assert_eq!(pulls.get(), 2);
    assert_eq!(db.revision(), revision);
    db.update_payload(a, 3u8, Declared)?;
    assert_eq!(read(&db)?, [a, b]);
    assert!(calls.load(Relaxed) > cold);
    Ok(())
}

#[test]
fn join_matches_ordered_expansion_without_eager_reads_or_deduplication() -> Result<(), MerosError> {
    let mut db = store();
    db.register_schema("pair", [("x", Any, ExactlyOne), ("y", Any, ZeroOrMore)])?;
    let a = db.insert(1u8, Declared)?;
    let b = db.insert(2u8, Declared)?;
    let c = db.insert(3u8, Declared)?;
    let dead = ObjectId::from_raw(99).unwrap();
    let rows = [(a, vec![c, b]), (b, vec![a]), (a, vec![]), (a, vec![c])];
    for (x, ys) in &rows {
        let mut row = vec![("x", *x)];
        row.extend(ys.iter().map(|&y| ("y", y)));
        db.insert_relation("pair", &row, Declared)?;
    }
    let snap = db.snapshot();
    let rev = db.revision();
    // Ordered nested loops give the oracle, independently of the role index.
    let left = [dead, b, c, a, b];
    let mut expected = Vec::new();
    for x in left {
        for (s, ys) in &rows {
            if *s == x {
                expected.extend(ys.iter().map(|&y| (x, y)));
            }
        }
    }
    let pulls = Cell::new(0);
    let mut joined = left
        .into_iter()
        .inspect(|_| pulls.set(pulls.get() + 1))
        .role_join(&snap, "pair", "x", "y")?;
    assert_eq!(pulls.get(), 0);
    assert_eq!(joined.next(), Some(expected[0]));
    assert_eq!(pulls.get(), 2);
    assert!(joined.eq(expected.iter().copied().skip(1)));
    assert!(
        left.into_iter()
            .role_join(&db, "pair", "x", "y")?
            .eq(expected)
    );
    assert_eq!(db.revision(), rev);
    assert!(matches!(
        std::iter::empty().role_join(&snap, "missing", "x", "y"),
        Err(MerosError::SchemaNotFound(_))
    ));
    for (from, to) in [("bad", "y"), ("x", "bad")] {
        assert!(matches!(
            std::iter::empty().role_join(&snap, "pair", from, to),
            Err(MerosError::UnknownRole { .. })
        ));
    }
    Ok(())
}

#[test]
fn collecting_deduplicates_and_only_materializing_allocates_an_identity() -> Result<(), MerosError>
{
    let mut db = store();
    let a = db.insert(1u8, Declared)?;
    let inner = db.create_scope([], Declared)?.object_id();
    let first = db.snapshot();
    let rev = first.revision();
    let view = [inner, a, inner].into_iter().collect::<ScopeView>();
    assert!(view.iter().eq([a, inner]));
    assert_eq!(db.revision(), rev);
    let scope = view.materialize(&mut db, Declared)?.object_id();
    assert_eq!(scope.as_raw(), inner.as_raw() + 1);
    let snap = db.snapshot();
    assert_eq!(snap.revision().as_u64(), rev.as_u64() + 1);
    assert!(snap.view(scope)?.same_members(&db.snapshot().view(scope)?));
    let values = snap.members(scope)?.map(|id| snap.get::<u8>(id).copied());
    assert!(values.eq([Ok(1), Err(MerosError::NotADataObject(inner))]));
    Ok(())
}
