//! Public atomicity and rollback contracts. No access to the undo log.
use libmeros::{
    MerosError, ObjectId,
    Provenance::{Declared, Observed},
    Store, Transaction,
    composition::ObjectRead,
};
use std::panic::{AssertUnwindSafe, catch_unwind};

#[derive(Clone, Copy, Debug)]
enum Exit {
    Commit,
    Rollback,
    Drop,
    ClosureError,
    FailedWrite,
    Unwind,
}

#[test]
fn one_edit_sequence_obeys_every_transaction_exit() -> Result<(), MerosError> {
    use Exit::*;
    for exit in [Commit, Rollback, Drop, ClosureError, FailedWrite, Unwind] {
        let mut db = Store::new();
        db.register_type::<u8>("node")?;
        db.register_data_relation("e", [("s", "node"), ("t", "node")])?;
        let a = db.insert(1u8, Declared)?;
        let b = db.insert(2u8, Declared)?;
        let g = db.create_scope([a], Declared)?.object_id();
        let old = db
            .insert_relation("e", &[("s", a), ("t", b)], Declared)?
            .object_id();
        let before = db.revision();
        let mut issued = None;
        let mut edit = |tx: &mut Transaction<'_>| -> Result<(), MerosError> {
            tx.update_payload(a, 7u8, Observed)?;
            tx.remove_member(g, a)?;
            tx.remove(old)?;
            let c = tx.insert(3u8, Declared)?;
            tx.add_member(g, c)?;
            let r = tx
                .insert_relation("e", &[("s", c), ("t", a)], Observed)?
                .object_id();
            let h = tx.create_scope([r, c], Observed)?.object_id();
            assert_eq!(tx.revision(), before);
            assert!(tx.involving("e", a)?.eq([r]));
            assert!(tx.members(g)?.eq([c]));
            assert_eq!(tx.get::<u8>(a), Ok(&7));
            issued = Some((c, r, h));
            Ok(())
        };
        let missing = ObjectId::from_raw(999).unwrap();
        let err = MerosError::NotFound(missing);
        match exit {
            Commit => db.transaction(edit)?,
            Rollback | Drop | FailedWrite => {
                let mut tx = db.begin_transaction();
                edit(&mut tx)?;
                match exit {
                    Rollback => tx.rollback(),
                    Drop => drop(tx),
                    _ => {
                        assert_eq!(tx.remove(missing), Err(err.clone()));
                        assert_eq!(tx.add_member(g, a), Err(err.clone()));
                        assert_eq!(tx.commit(), Err(err));
                    }
                }
            }
            ClosureError => assert_eq!(
                db.transaction(|tx| {
                    edit(tx)?;
                    Err::<(), _>(err.clone())
                }),
                Err(err)
            ),
            Unwind => {
                let panic = catch_unwind(AssertUnwindSafe(|| {
                    db.transaction(|tx| -> Result<(), MerosError> {
                        edit(tx)?;
                        panic!("cancel edit")
                    })
                }))
                .unwrap_err();
                assert_eq!(panic.downcast_ref::<&str>(), Some(&"cancel edit"));
            }
        }
        let (c, r, h) = issued.unwrap();
        if matches!(exit, Commit) {
            assert_eq!(db.revision(), before.after_one_advance());
            assert_eq!(db.get::<u8>(a), Ok(&7));
            assert_eq!(db.provenance_of(a), Some(Observed));
            assert!(!db.exists(old) && db.members(g)?.eq([c]));
            assert!(db.involving("e", a)?.eq([r]));
            assert!(db.members(h)?.eq([c, r]));
        } else {
            assert_eq!(db.object_ids(), [a, b, g, old], "{exit:?}");
            assert_eq!(db.get::<u8>(a), Ok(&1));
            assert_eq!(db.provenance_of(a), Some(Declared));
            assert!(db.members(g)?.eq([a]));
            assert!(db.bindings_of(old)?.eq([("s", a), ("t", b)]));
            assert!(db.involving_role("e", "s", a)?.eq([old]));
            assert_eq!(
                db.remove(a),
                Err(MerosError::Referenced {
                    object: a,
                    blockers: vec![g, old]
                })
            );
            assert_eq!(db.revision(), before);
        }
        assert_eq!(db.insert(4u8, Declared)?.as_raw(), h.as_raw() + 1);
    }
    Ok(())
}

// Removing D is legal iff every incoming reference to a member of D originates
// in D. Include parallel witnesses, a self-loop and a two-scope cycle.
#[test]
fn all_deletion_subsets_match_the_reference_cut() -> Result<(), MerosError> {
    for mask in 0..32 {
        let mut db = Store::new();
        db.register_type::<u8>("n")?;
        db.register_data_relation("e", [("s", "n"), ("t", "n")])?;
        let x = db.insert(1u8, Declared)?;
        let a = db.create_scope([x], Declared)?.object_id();
        let b = db.create_scope([a], Declared)?.object_id();
        db.add_member(a, b)?;
        db.add_member(b, b)?;
        let mut edge = || {
            db.insert_relation("e", &[("s", x), ("t", x)], Declared)
                .map(|r| r.object_id())
        };
        let (r, s) = (edge()?, edge()?);
        db.add_member(a, r)?;
        let all = [x, a, b, r, s];
        let refs = [(a, x), (a, b), (a, r), (b, a), (b, b), (r, x), (s, x)];
        let batch: Vec<_> = all
            .into_iter()
            .enumerate()
            .filter_map(|(i, id)| (mask & (1 << i) != 0).then_some(id))
            .collect();
        let invalid = batch.iter().find_map(|&object| {
            let blockers: Vec<_> = refs
                .iter()
                .filter_map(|&(src, dst)| (dst == object && !batch.contains(&src)).then_some(src))
                .collect();
            (!blockers.is_empty()).then_some(MerosError::Referenced { object, blockers })
        });
        let rev = db.revision();
        let actual = db.transaction(|tx| {
            tx.delete_batch(batch.iter().rev().copied().cycle().take(2 * batch.len()))
        });
        assert_eq!(actual, invalid.map_or(Ok(()), Err), "mask {mask}");
        let committed = actual.is_ok();
        assert!(
            db.object_ids().into_iter().eq(all
                .into_iter()
                .filter(|id| !committed || !batch.contains(id)))
        );
        assert_eq!(
            db.revision().as_u64(),
            rev.as_u64() + u64::from(committed && mask != 0)
        );
        let live = [r, s]
            .into_iter()
            .filter(|id| !committed || !batch.contains(id));
        assert!(db.relations_of("e")?.eq(live));
    }
    Ok(())
}

#[test]
fn missing_batch_targets_precede_blockers_and_abort_earlier_writes() -> Result<(), MerosError> {
    let mut db = Store::new();
    let a = db.create_scope([], Declared)?.object_id();
    let g = db.create_scope([a], Declared)?.object_id();
    let rev = db.revision();
    let x = ObjectId::from_raw(97).unwrap();
    let y = ObjectId::from_raw(98).unwrap();
    assert_eq!(
        db.transaction(|tx| {
            tx.add_member(g, g)?;
            tx.delete_batch([y, a, x])
        }),
        Err(MerosError::NotFound(x))
    );
    assert!(db.members(g)?.eq([a]));
    assert_eq!(db.revision(), rev);
    // A transaction with no effective writes is different from a net-zero edit.
    db.transaction(|tx| {
        tx.add_member(g, a)?;
        tx.remove_member(g, g)
    })?;
    assert_eq!(db.revision(), rev);
    db.transaction(|tx| {
        tx.remove_member(g, a)?;
        tx.add_member(g, a)
    })?;
    assert_eq!(db.revision(), rev.after_one_advance());
    Ok(())
}
#[test]
fn first_write_error_survives_closure_error_through_every_transaction_entry() {
    use libmeros::composition::{
        BoundStore, DefaultMerosCore, MerosCore, ObjectRead, StoreId, TransactionCoordinator,
        TransactionalStore,
    };

    let mut store = Store::new();
    let mut core = MerosCore::builder().build().unwrap();
    let mut explicit: DefaultMerosCore = MerosCore::builder()
        .store(libmeros::Store::new())
        .build()
        .unwrap();
    let mut bound = BoundStore::new(StoreId::new("tx-errors").unwrap());
    let missing = ObjectId::from_raw(99).unwrap();
    let fail = |tx: &mut libmeros::Transaction<'_>| -> Result<(), libmeros::MerosError> {
        tx.create_scope([], Declared)?;
        assert_eq!(tx.remove(missing), Err(MerosError::NotFound(missing)));
        Err(MerosError::SchemaNotFound("later".to_owned()))
    };

    let results = [
        store.transaction(fail),
        TransactionalStore::transaction(&mut store, fail),
        store.coordinate(fail),
        core.transaction(fail),
        explicit.transaction(fail),
        bound.transaction(fail),
        TransactionalStore::transaction(&mut bound, fail),
    ];
    for backend in [&store, core.store(), explicit.store(), bound.store()] {
        assert!(backend.object_ids().is_empty());
        assert_eq!(backend.revision().as_u64(), 0);
    }
    assert_eq!(
        results,
        std::array::from_fn(|_| Err(MerosError::NotFound(missing)))
    );
    // Each attempt issued a scope id. Only the writes were undone.
    assert_eq!(
        store
            .create_scope([], Declared)
            .unwrap()
            .object_id()
            .as_raw(),
        4
    );
}
