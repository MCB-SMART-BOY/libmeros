//! Independent finite models for set algebra and cyclic membership.
#[path = "support/reach.rs"]
mod reach;
use libmeros::{MerosError, ObjectId, Provenance::Declared, Store, composition::ScopeRead};
use std::collections::BTreeSet;

fn selected(ids: &[ObjectId], mask: usize) -> impl Iterator<Item = ObjectId> {
    ids.iter()
        .enumerate()
        .filter_map(move |(i, &id)| (mask & (1 << i) != 0).then_some(id))
}

#[test]
fn every_pair_of_subsets_matches_the_bit_algebra() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<()>("item")?;
    let ids = (0..4)
        .map(|_| db.insert((), Declared))
        .collect::<Result<Vec<_>, _>>()?;
    let scopes = (0..16)
        .map(|mask| {
            let id = db.create_scope(selected(&ids, mask), Declared)?.object_id();
            Ok((id, db.view(id)?))
        })
        .collect::<Result<Vec<_>, MerosError>>()?;
    let mut next = scopes.last().unwrap().0.as_raw() + 1;
    for (i, (a, x)) in scopes.iter().enumerate() {
        assert!(x.iter().eq(selected(&ids, i)));
        assert_eq!(x.is_empty(), i == 0);
        assert_eq!(x.len(), i.count_ones() as usize);
        for (j, (b, y)) in scopes.iter().enumerate() {
            assert_eq!(db.is_subset(*a, *b)?, i & !j == 0);
            assert_eq!(x.is_subset_of(y), i & !j == 0);
            assert_eq!(db.same_members(*a, *b)?, i == j);
            assert_eq!(x.same_members(y), i == j);
            // The truth table fixes each operation for all possible operands.
            let union = x.union(y);
            assert!(union.iter().eq(selected(&ids, i | j)));
            assert!(x.intersection(y).iter().eq(selected(&ids, i & j)));
            assert!(x.difference(y).iter().eq(selected(&ids, i & !j)));
            // Filtering the union by one operand must recover that operand.
            assert!(
                union
                    .clone()
                    .filter(|id| x.iter().any(|k| k == id))
                    .same_members(x)
            );
            let fresh = union.materialize(&mut db, Declared)?.object_id();
            assert_eq!(fresh.as_raw(), next);
            next += 1;
            assert!(db.same_members(fresh, scopes[i | j].0)?);
            assert!(db.view(fresh)?.union(x).iter().eq(selected(&ids, i | j)));
        }
    }
    Ok(())
}

#[test]
fn membership_subset_and_reachability_are_distinct() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<()>("item")?;
    let x = db.insert((), Declared)?;
    let inner = db.create_scope([x], Declared)?.object_id();
    let outer = db.create_scope([inner], Declared)?.object_id();
    assert!(db.contains_member(outer, inner)?);
    assert!(!db.contains_member(outer, x)?);
    assert!(!db.is_subset(inner, outer)? && !db.is_subset(outer, inner)?);
    assert_eq!(db.reachable(outer)?, BTreeSet::from([x, inner]));
    // A long cycle adds the start itself, even past the hundredth member.
    let mut root = outer;
    let mut expected = BTreeSet::from([x, inner]);
    for _ in 2..100 {
        expected.insert(root);
        root = db.create_scope([root], Declared)?.object_id();
    }
    for cyclic in [false, true, false] {
        if cyclic {
            db.add_member(inner, root)?;
            expected.insert(root);
        } else {
            db.remove_member(inner, root)?;
            expected.remove(&root);
        }
        assert_eq!(db.reachable(root)?, expected);
        assert_eq!(ScopeRead::reachable(&db, root)?, expected);
    }
    let captured = db.view(inner)?;
    db.remove_member(inner, x)?;
    assert!(captured.union(&db.view(outer)?).iter().eq([x, inner]));
    assert_eq!(db.reachable(outer)?, BTreeSet::from([inner]));
    // A relation can be a member without exposing the objects it binds.
    db.register_data_relation("r", [("item", "item")])?;
    let r = db
        .insert_relation("r", &[("item", x)], Declared)?
        .object_id();
    db.add_member(inner, r)?;
    db.add_member(inner, outer)?;
    for result in [db.reachable(outer)?, ScopeRead::reachable(&db, outer)?] {
        assert_eq!(result, BTreeSet::from([inner, outer, r]));
    }
    Ok(())
}

#[test]
fn every_three_scope_graph_matches_declared_membership() -> Result<(), MerosError> {
    let mut db = Store::new();
    let ids = (0..3)
        .map(|_| db.create_scope([], Declared).map(|s| s.object_id()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut previous = 0;
    for mask in 0..512 {
        // Set every bit, including idempotent writes. The transpose describes
        // which objects must block deletion, even for a self-loop.
        let mut edges = Vec::new();
        for (i, &scope) in ids.iter().enumerate() {
            for (j, &member) in ids.iter().enumerate() {
                let bit = 1 << (3 * i + j);
                let rev = db.revision().as_u64();
                let present = mask & bit != 0;
                if present {
                    edges.push((scope, member));
                    db.add_member(scope, member)?;
                } else {
                    db.remove_member(scope, member)?;
                }
                assert_eq!(
                    db.revision().as_u64(),
                    rev + u64::from((mask ^ previous) & bit != 0)
                );
                assert_eq!(db.contains_member(scope, member)?, present);
            }
        }
        previous = mask;
        let rows = [mask & 7, (mask >> 3) & 7, (mask >> 6) & 7];
        for (i, &id) in ids.iter().enumerate() {
            assert!(db.members(id)?.eq(selected(&ids, rows[i])));
            for result in [db.reachable(id)?, ScopeRead::reachable(&db, id)?] {
                let answer: Vec<_> = result.into_iter().collect();
                assert_eq!(
                    reach::check(&edges, id, &answer, usize::MAX),
                    Ok(()),
                    "graph {mask:09b}, start {id}"
                );
            }
            let blockers: Vec<_> = rows
                .iter()
                .zip(&ids)
                .filter_map(|(row, &parent)| (row & (1 << i) != 0).then_some(parent))
                .collect();
            let expected = if blockers.is_empty() {
                Ok(())
            } else {
                Err(MerosError::Referenced {
                    object: id,
                    blockers,
                })
            };
            let mut tx = db.begin_transaction();
            assert_eq!(tx.remove(id), expected, "membership graph {mask:09b}");
            tx.rollback();
        }
    }
    Ok(())
}
