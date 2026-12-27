//! Transactional reads see staged changes without publishing or evicting a
//! committed resolution. A predicate counter distinguishes a hit from a scan.
use libmeros::composition::ObjectRead;
use libmeros::{MerosError, ObjectId, Provenance::Declared, Store};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering::Relaxed},
};

#[derive(Clone, Copy, Debug)]
enum Exit {
    Commit,
    Drop,
    Rollback,
    Abort,
    Unwind,
}

#[test]
fn transaction_cache_matrix() -> Result<(), MerosError> {
    for warm in [false, true] {
        for exit in [
            Exit::Commit,
            Exit::Drop,
            Exit::Rollback,
            Exit::Abort,
            Exit::Unwind,
        ] {
            let mut db = Store::new();
            db.register_type::<u8>("tag")?;
            let a = db.insert(1u8, Declared)?;
            let b = db.insert(2u8, Declared)?;
            let hits = Arc::new(AtomicUsize::new(0));
            let calls = hits.clone();
            let d = db
                .create_dynamic_scope(move |s, id| {
                    calls.fetch_add(1, Relaxed);
                    s.get::<u8>(id).is_ok_and(|&v| v > 1)
                })
                .object_id();
            let rev = db.revision();
            let check = |s: &Store, expected: &[ObjectId], scan: bool| {
                assert!(
                    s.members(d).unwrap().eq(expected.iter().copied()),
                    "{exit:?}, warm={warm}"
                );
                assert_eq!(
                    hits.swap(0, Relaxed),
                    if scan { s.object_ids().len() } else { 0 },
                    "{exit:?}, warm={warm}"
                );
            };
            if warm {
                check(&db, &[b], true);
            }
            let mut tx = db.begin_transaction();
            check(&tx, &[b], true);
            let c = tx.insert(3u8, Declared)?;
            check(&tx, &[b, c], true);
            let snap = tx.snapshot();
            assert_eq!(snap.revision(), rev);
            assert!(snap.members(d)?.eq([b, c]));
            assert_eq!(hits.swap(0, Relaxed), tx.object_ids().len());
            tx.update_payload(c, 0u8, Declared)?;
            check(&tx, &[b], true);
            tx.update_payload(a, 4u8, Declared)?;
            check(&tx, &[a, b], true);
            tx.remove(b)?;
            check(&tx, &[a], true);
            assert_eq!(tx.revision(), rev);
            match exit {
                Exit::Commit => tx.commit()?,
                Exit::Drop => drop(tx),
                Exit::Rollback => {
                    tx.rollback();
                    check(&tx, &[b], true);
                    let next = tx.insert(5u8, Declared)?;
                    assert!(next > c);
                    check(&tx, &[b, next], true);
                    drop(tx);
                }
                Exit::Abort => {
                    assert_eq!(tx.remove(b), Err(MerosError::NotFound(b)));
                    check(&tx, &[a], true);
                    assert_eq!(tx.commit(), Err(MerosError::NotFound(b)));
                }
                Exit::Unwind => {
                    let error = catch_unwind(AssertUnwindSafe(move || {
                        let _guard = tx;
                        panic!("abort test");
                    }))
                    .unwrap_err();
                    assert_eq!(error.downcast_ref::<&str>(), Some(&"abort test"));
                }
            }
            let committed = matches!(exit, Exit::Commit);
            assert_eq!(db.revision().as_u64(), rev.as_u64() + u64::from(committed));
            assert_eq!(db.exists(c), committed);
            assert_eq!(db.exists(b), !committed);
            let result = if committed { a } else { b };
            check(&db, &[result], committed || !warm);
            check(&db, &[result], false);
            db.transaction(|_| Ok(()))?; // every exit released the active marker
            check(&db, &[result], false);
        }
    }
    Ok(())
}

#[test]
fn nested_transaction_reads_never_seed_shared_cache_entries() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<u8>("tag")?;
    let a = db.insert(1u8, Declared)?;
    let hits = Arc::new(AtomicUsize::new(0));
    let calls = hits.clone();
    let inner = db
        .create_dynamic_scope(move |s, id| {
            calls.fetch_add(1, Relaxed);
            s.get::<u8>(id).is_ok()
        })
        .object_id();
    let outer = db
        .create_dynamic_scope(move |s, id| s.contains_member(inner, id).unwrap())
        .object_id();
    let rev = db.revision();
    db.transaction(|tx| {
        assert!(tx.members(outer)?.eq([a]));
        Ok(())
    })?;
    assert!(hits.swap(0, Relaxed) > 0);
    assert_eq!(db.revision(), rev);
    let result = db.transaction(|tx| {
        let b = tx.insert(2u8, Declared)?;
        assert!(tx.members(outer)?.eq([a, b]));
        Err::<(), _>(MerosError::NotFound(b))
    });
    assert!(matches!(result, Err(MerosError::NotFound(_))));
    assert_eq!(db.revision(), rev);
    assert!(hits.swap(0, Relaxed) > 0);
    assert!(db.members(outer)?.eq([a]));
    assert_eq!(hits.load(Relaxed), db.object_ids().len());
    assert!(db.members(inner)?.eq([a]));
    assert_eq!(hits.load(Relaxed), db.object_ids().len());
    db.transaction(|_| Ok(()))
}

#[test]
fn recursive_predicates_signal_reentry_in_both_read_modes() -> Result<(), MerosError> {
    let mut db = Store::new();
    let a_id = Arc::new(OnceLock::new());
    let back = a_id.clone();
    let cycles = Arc::new(AtomicUsize::new(0));
    let detected = cycles.clone();
    let b = db
        .create_dynamic_scope(move |s, id| {
            let a = *back.get().unwrap();
            if s.contains_member(a, id) == Err(MerosError::DynamicResolutionCycle(a)) {
                detected.fetch_add(1, Relaxed);
            }
            false
        })
        .object_id();
    let a = db
        .create_dynamic_scope(move |s, id| s.contains_member(b, id).unwrap())
        .object_id();
    a_id.set(a).unwrap();
    let tx = db.begin_transaction();
    tx.view(a)?;
    assert!(cycles.swap(0, Relaxed) > 0);
    drop(tx);
    db.view(a)?;
    assert!(cycles.load(Relaxed) > 0);
    Ok(())
}

#[test]
fn forgetting_a_transaction_blocks_reentry_but_allows_reads() -> Result<(), MerosError> {
    let mut db = Store::new();
    let a = db.create_scope([], Declared)?.object_id();
    let d = db.create_dynamic_scope(move |_, id| id == a).object_id();
    assert!(db.members(d)?.eq([a]));
    let mut tx = db.begin_transaction();
    tx.create_scope([], Declared)?;
    std::mem::forget(tx);
    for _ in 0..2 {
        assert!(catch_unwind(AssertUnwindSafe(|| drop(db.begin_transaction()))).is_err());
    }
    assert!(db.exists(a));
    db.view(d)?;
    Ok(())
}
