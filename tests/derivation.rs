//! Closure, provenance, transaction boundaries and incremental plans.
#[path = "support/reach.rs"]
mod reach;
use std::collections::{BTreeMap, BTreeSet};

use libmeros::composition::{
    AlgebraicAnnotation, DerivationReason as Reason, DerivationStage, DeriveExt,
    DeriveTransactionExt, MerosError, Multiplicity, ObjectId, Provenance, RoleTarget, Store,
};

fn rejected(stage: DerivationStage, product_index: Option<usize>, reason: Reason) -> MerosError {
    MerosError::InvalidDerivationPlan {
        stage,
        product_index,
        reason,
    }
}

#[derive(Debug)]
struct Node(u32);

const SCHEMA: &str = "t.link";
const SRC: &str = "src";
const DST: &str = "dst";

fn annotation() -> AlgebraicAnnotation {
    AlgebraicAnnotation::Transitive {
        r_from: SRC.into(),
        r_to: DST.into(),
    }
}

/// Store with the payload type registered; schemas are added per test.
fn base_store() -> Store {
    let mut store = Store::new();
    store.register_type::<Node>("t.node").unwrap();
    store
}

fn exactly_one_roles() -> [(&'static str, RoleTarget, Multiplicity); 2] {
    [
        (SRC, RoleTarget::Any, Multiplicity::ExactlyOne),
        (DST, RoleTarget::Any, Multiplicity::ExactlyOne),
    ]
}

fn annotated_schema(store: &mut Store) {
    store.register_schema(SCHEMA, exactly_one_roles()).unwrap();
    store.declare_algebra(SCHEMA, annotation()).unwrap();
}

fn node(store: &mut Store, value: u32) -> ObjectId {
    store.insert(Node(value), Provenance::Declared).unwrap()
}

/// A Declared edge x→y of the annotated schema; returns the instance id.
fn edge(store: &mut Store, x: ObjectId, y: ObjectId) -> ObjectId {
    store
        .insert_relation(SCHEMA, &[(SRC, x), (DST, y)], Provenance::Declared)
        .unwrap()
        .object_id()
}

/// A committed chain 1→2→…→k over fresh nodes; returns the node ids in value
/// order. Edge instances are not returned — tests that need them build edges
/// directly or re-query.
fn chain(store: &mut Store, k: u32) -> Vec<ObjectId> {
    let nodes: Vec<ObjectId> = (1..=k).map(|v| node(store, v)).collect();
    for pair in nodes.windows(2) {
        edge(store, pair[0], pair[1]);
    }
    nodes
}

/// An instance's two bindings as bound objects: (src, dst).
fn bound_objects(store: &Store, id: ObjectId) -> (ObjectId, ObjectId) {
    assert_eq!(store.bindings_of(id).unwrap().count(), 2);
    let mut src = None;
    let mut dst = None;
    for (role, object) in store.bindings_of(id).unwrap() {
        if role == SRC {
            src = Some(object);
        } else if role == DST {
            dst = Some(object);
        }
    }
    (src.expect("src binding"), dst.expect("dst binding"))
}

fn node_value(store: &Store, id: ObjectId) -> u32 {
    store.get::<Node>(id).unwrap().0
}

/// An instance's endpoints as node values: (src value, dst value).
fn endpoints(store: &Store, id: ObjectId) -> (u32, u32) {
    let (s, d) = bound_objects(store, id);
    (node_value(store, s), node_value(store, d))
}

// Lineage records the two identities without their composition order.
fn assert_lineage_composes(store: &Store, p: ObjectId) {
    let lineage = store.lineage_of(p).unwrap();
    let [left, right]: [_; 2] = lineage
        .inputs()
        .iter()
        .copied()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let (a, b) = bound_objects(store, left);
    let (c, d) = bound_objects(store, right);
    let pair = bound_objects(store, p);
    assert!(
        (b == c && pair == (a, d)) || (d == a && pair == (c, b)),
        "product {p}"
    );
}

/// The Derived instances of the schema, ascending.
fn derived_ids(store: &Store) -> Vec<ObjectId> {
    store
        .relations_of(SCHEMA)
        .unwrap()
        .filter(|id| store.provenance_of(*id) == Some(Provenance::Derived))
        .collect()
}

/// The product set as endpoint-value pairs — the closure, observed.
fn products(store: &Store) -> BTreeSet<(u32, u32)> {
    derived_ids(store)
        .into_iter()
        .map(|id| endpoints(store, id))
        .collect()
}

// Project the declared graph, never an index in the store under test.
// Equality of the whole closure alone cannot catch lost or duplicate instances.
fn check_graph<const N: usize>(rows: [u16; N]) -> Vec<(ObjectId, libmeros::composition::Lineage)> {
    let mut store = base_store();
    annotated_schema(&mut store);
    let nodes: [ObjectId; N] = std::array::from_fn(|i| node(&mut store, i as u32));
    let mut edges = Vec::new();
    let mut original = Vec::new();
    for (i, &bits) in rows.iter().enumerate() {
        for (j, &to) in nodes.iter().enumerate() {
            if bits & (1 << j) != 0 {
                edges.push((nodes[i], to));
                original.push(edge(&mut store, nodes[i], to));
            }
        }
    }
    let rev = store.revision().as_u64();
    let produced = store.derive().unwrap();
    let ids = derived_ids(&store);
    let mut facts: BTreeSet<_> = edges.iter().copied().collect();
    assert_eq!(produced, ids.len());
    assert_eq!(
        store.relations_of(SCHEMA).unwrap().count(),
        edges.len() + produced
    );
    for (id, &pair) in original.into_iter().zip(&edges) {
        assert_eq!(bound_objects(&store, id), pair);
        assert_eq!(store.provenance_of(id), Some(Provenance::Declared));
    }
    let mut proofs = Vec::new();
    for id in ids {
        let pair = bound_objects(&store, id);
        assert!(
            nodes.contains(&pair.0) && facts.insert(pair),
            "unexpected product {pair:?}"
        );
        let proof = store.lineage_of(id).unwrap();
        assert_eq!(proof.rule(), &annotation());
        assert_eq!(proof.produced_at(), store.revision());
        assert!(proof.inputs().iter().all(|&r| r < id));
        assert_lineage_composes(&store, id);
        proofs.push((id, proof));
    }
    for x in nodes {
        let row: Vec<_> = facts
            .iter()
            .filter_map(|&(u, v)| (u == x).then_some(v))
            .collect();
        assert_eq!(
            reach::check(&edges, x, &row, usize::MAX),
            Ok(()),
            "input {rows:?}, start {x}"
        );
    }
    assert_eq!(store.revision().as_u64(), rev + u64::from(produced != 0));
    assert_eq!(store.derive().unwrap(), 0);
    assert_eq!(store.revision().as_u64(), rev + u64::from(produced != 0));
    assert_eq!(
        derived_ids(&store),
        proofs.iter().map(|p| p.0).collect::<Vec<_>>()
    );
    proofs
}

#[test]
fn closure_matches_all_three_node_graphs_and_larger_paths() {
    for bits in 0..512u16 {
        check_graph([bits & 7, bits >> 3 & 7, bits >> 6]);
    }
    // Disconnect and re-create the only ingress to a cycle.
    let first = check_graph([2, 4, 10, 0]);
    check_graph([0, 4, 10, 0]);
    assert_eq!(check_graph([2, 4, 10, 0]), first);
    check_graph([2, 4, 8, 16, 32, 64, 128, 256, 512, 1024, 2048, 0]);
    let mut state = 137u16;
    for _ in 0..32 {
        check_graph::<8>(std::array::from_fn(|_| {
            state = state.wrapping_mul(25173).wrapping_add(13849);
            (state >> 8) & state
        }));
    }
}

#[test]
fn historical_products_survive_lost_inputs_and_are_restored_by_rollback() {
    let mut db = base_store();
    annotated_schema(&mut db);
    let [a, b, c, d] = [1, 2, 3, 4].map(|i| node(&mut db, i));
    let first = edge(&mut db, a, b);
    let duplicate = edge(&mut db, a, b);
    let bc = edge(&mut db, b, c);
    assert_eq!(db.derive().unwrap(), 1);
    let ac = derived_ids(&db)[0];
    let proof = db.lineage_of(ac).unwrap();
    assert_eq!(*proof.inputs(), BTreeSet::from([first, bc]));
    for (id, batch) in [(bc, false), (ac, false), (bc, true), (ac, true)] {
        let mut tx = db.begin_transaction();
        if batch {
            tx.delete_batch([id]).unwrap();
        } else {
            tx.remove(id).unwrap();
        }
        assert!(!tx.exists(id));
        assert!(tx.lineage_of(id).is_none());
        let replacement = if id == ac {
            assert_eq!(tx.derive().unwrap(), 1);
            let fresh = derived_ids(&tx)[0];
            assert!(fresh > ac && tx.lineage_of(fresh).is_some());
            Some(fresh)
        } else {
            assert_eq!(tx.lineage_of(ac).as_ref(), Some(&proof));
            None
        };
        tx.rollback();
        drop(tx);
        if let Some(fresh) = replacement {
            assert!(!db.exists(fresh) && db.lineage_of(fresh).is_none());
        }
        assert!(db.exists(id));
        assert_eq!(db.lineage_of(ac).as_ref(), Some(&proof));
    }
    db.remove(bc).unwrap();
    assert!(!db.exists(bc) && db.exists(duplicate));
    assert_eq!(db.lineage_of(ac), Some(proof));
    let cd = edge(&mut db, c, d);
    assert_eq!(db.derive().unwrap(), 1);
    let ad = derived_ids(&db)[1];
    assert_eq!(bound_objects(&db, ad), (a, d));
    assert_eq!(
        *db.lineage_of(ad).unwrap().inputs(),
        BTreeSet::from([ac, cd])
    );
}

#[test]
fn alternate_paths_do_not_rewrite_historical_evidence() {
    let mut s = base_store();
    annotated_schema(&mut s);
    let [a, b, c, d] = [1, 2, 3, 4].map(|i| node(&mut s, i));
    let mut live = vec![(a, b), (a, c), (b, d), (c, d)];
    let ids: Vec<_> = live.iter().map(|&(x, y)| edge(&mut s, x, y)).collect();
    assert_eq!(s.derive().unwrap(), 1);
    let product = derived_ids(&s)[0];
    let proof = s.lineage_of(product).unwrap();
    for i in [2, 3] {
        s.remove(ids[i]).unwrap();
        live.remove(2);
        let declared: Vec<_> = s
            .relations_of(SCHEMA)
            .unwrap()
            .filter(|&id| s.provenance_of(id) == Some(Provenance::Declared))
            .map(|id| bound_objects(&s, id))
            .collect();
        assert_eq!(declared, live);
        let expected_live = if i == 2 { &[b, c, d][..] } else { &[b, c][..] };
        reach::check(&live, a, expected_live, usize::MAX).unwrap();
        let rev = s.revision();
        assert_eq!(s.derive().unwrap(), 0);
        assert_eq!(s.revision(), rev);
        assert_eq!(derived_ids(&s), [product]);
        assert_eq!(bound_objects(&s, product), (a, d));
        assert_eq!(s.lineage_of(product).as_ref(), Some(&proof));
    }
}

#[test]
fn manually_inserted_derived_instances_carry_no_core_lineage() {
    let mut store = base_store();
    annotated_schema(&mut store);
    let nodes = chain(&mut store, 3);

    // Control that the engine itself records lineage when it runs.
    assert_eq!(store.derive().unwrap(), 1);
    let produced = derived_ids(&store)[0];
    assert!(store.lineage_of(produced).is_some());

    let manual = store
        .insert_relation(
            SCHEMA,
            &[(SRC, nodes[0]), (DST, nodes[2])],
            Provenance::Derived,
        )
        .unwrap()
        .object_id();
    assert_eq!(store.lineage_of(manual), None);
}

// Each possible middle has its own sink, so mistaking either pair of
// same-role bindings for an edge would create an observable extra product.
#[test]
fn multi_valued_instances_neither_trigger_nor_get_produced() -> Result<(), MerosError> {
    use libmeros::composition::{MerosCore, TransitiveDeriver};

    fn check(
        sources: usize,
        targets: usize,
        reverse: bool,
        explicit: bool,
    ) -> Result<(), MerosError> {
        let builder = MerosCore::builder().store(base_store());
        let mut core = if explicit {
            builder.derivation(TransitiveDeriver)
        } else {
            builder
        }
        .build()
        .unwrap();
        let s = core.store_mut();
        s.register_schema(
            SCHEMA,
            [SRC, DST].map(|r| (r, RoleTarget::Any, Multiplicity::ZeroOrMore)),
        )?;
        s.declare_algebra(SCHEMA, annotation())?;
        let [a, b, c, d] = [1, 2, 3, 4].map(|v| node(s, v));
        let mut raw = [(SRC, a), (SRC, b)][..sources].to_vec();
        raw.extend_from_slice(&[(DST, c), (DST, d)][..targets]);
        if reverse {
            raw.reverse();
        }
        let id = s
            .insert_relation(SCHEMA, &raw, Provenance::Declared)?
            .object_id();
        let [w, x, y, z] = [5, 6, 7, 8].map(|v| node(s, v));
        for (left, right) in [(a, w), (b, x), (c, y), (d, z)] {
            edge(s, left, right);
        }
        let count = usize::from(sources == 1 && targets == 1);
        assert_eq!(core.derive()?, count, "{raw:?}, explicit={explicit}");
        let s = core.store();
        assert!(s.bindings_of(id)?.eq(raw));
        let ids = derived_ids(s);
        assert_eq!(ids.len(), count);
        for product in ids {
            assert_eq!(bound_objects(s, product), (a, y));
        }
        Ok(())
    }

    for sources in 0..=2 {
        for targets in 0..=2 {
            for reverse in [false, true] {
                check(sources, targets, reverse, false)?;
                check(sources, targets, reverse, true)?;
            }
        }
    }
    Ok(())
}

#[test]
fn unannotated_schemas_are_never_derived_from() {
    let mut store = base_store();
    // Same two-role structure and chain data — but no annotation.
    store.register_schema(SCHEMA, exactly_one_roles()).unwrap();
    chain(&mut store, 5);
    let before = store.revision();

    assert_eq!(store.derive().unwrap(), 0);
    assert_eq!(store.revision(), before); // zero products advance nothing
    assert!(products(&store).is_empty());

    // Control: annotating the very same schema now derives over the same data.
    store.declare_algebra(SCHEMA, annotation()).unwrap();
    assert_eq!(store.derive().unwrap(), 6);
    assert_eq!(products(&store).len(), 6);
}

#[test]
fn transaction_rollback_erases_products_and_lineage_together() {
    let mut store = base_store();
    annotated_schema(&mut store);
    chain(&mut store, 4); // committed inputs; the closure would add (1,3),(1,4),(2,4)
    let rev = store.revision();

    let produced;
    {
        let mut t = store.begin_transaction();
        assert_eq!(t.derive().unwrap(), 3);
        // RYOW: the transaction sees its own products and their lineage.
        produced = derived_ids(&t);
        assert_eq!(produced.len(), 3);
        for id in &produced {
            assert!(t.lineage_of(*id).is_some());
        }
    } // drop → rollback

    for id in &produced {
        assert!(!store.exists(*id), "product erased with the transaction");
        assert_eq!(
            store.lineage_of(*id),
            None,
            "lineage erased together with its product"
        );
    }
    assert_eq!(store.revision(), rev); // rollback never advanced
    assert!(products(&store).is_empty());
}

#[test]
fn aborted_transaction_rejects_even_empty_derivation() {
    let mut store = base_store();
    let mut tx = store.begin_transaction();
    let missing = ObjectId::from_raw(99).unwrap();
    let error = tx.remove(missing).unwrap_err();
    assert_eq!(tx.derive(), Err(error.clone()));
    assert_eq!(
        libmeros::composition::apply_derivation_plan(
            &mut tx,
            &libmeros::composition::DerivationPlan::default()
        ),
        Err(error.clone())
    );
    assert_eq!(tx.commit(), Err(error));
}

#[test]
fn aborted_transaction_rejects_derivation_with_the_first_error() {
    let mut store = base_store();
    annotated_schema(&mut store);
    chain(&mut store, 3);
    let ghost = ObjectId::from_raw(99).unwrap();

    let mut t = store.begin_transaction();
    assert!(matches!(
        t.insert_relation(SCHEMA, &[(SRC, ghost), (DST, ghost)], Provenance::Declared),
        Err(MerosError::NotFound(_))
    ));
    // The abort state replays the first error instead of running the step.
    assert!(matches!(t.derive(), Err(MerosError::NotFound(_))));
    drop(t);
    // Only the two declared chain edges exist; nothing was applied.
    assert_eq!(store.relations_of(SCHEMA).unwrap().count(), 2);
}

#[test]
fn produced_at_names_the_commit_boundary_and_is_transient_until_then() {
    let mut store = base_store();
    annotated_schema(&mut store);
    let nodes = chain(&mut store, 3); // committed edges 1→2, 2→3; closure not run yet
    let rev = store.revision();

    let produced;
    {
        let mut t = store.begin_transaction();
        let d = t.insert(Node(4), Provenance::Declared).unwrap();
        t.insert_relation(SCHEMA, &[(SRC, nodes[2]), (DST, d)], Provenance::Declared)
            .unwrap();
        // RYOW: committed edges plus the uncommitted 3→4 close three pairs.
        assert_eq!(t.derive().unwrap(), 3);
        produced = derived_ids(&t);
        assert_eq!(t.revision(), rev);
        let stamps: Vec<u64> = produced
            .iter()
            .map(|id| t.lineage_of(*id).unwrap().produced_at().as_u64())
            .collect();
        assert!(stamps.iter().all(|s| *s == rev.as_u64() + 1));
        t.commit().unwrap();
    }
    assert_eq!(store.revision().as_u64(), rev.as_u64() + 1);
    for id in &produced {
        assert_eq!(
            store.lineage_of(*id).unwrap().produced_at().as_u64(),
            store.revision().as_u64()
        );
    }
}

mod transitive_plan {
    use std::cell::RefCell;

    use libmeros::composition::{
        DerivationInput, DerivationRead, Deriver, SchemaDef, TransitiveDeriver,
    };

    use super::*;

    #[test]
    fn rejects_bad_triggers_before_any_plan_can_be_applied() {
        use DerivationInput::{Existing, Planned};
        use libmeros::composition::{DerivationPlan, SchemaId};

        let mut store = base_store();
        annotated_schema(&mut store);
        let [a, b, c, d] = [1, 2, 3, 4].map(|value| node(&mut store, value));
        let ab = edge(&mut store, a, b);
        edge(&mut store, b, c);
        edge(&mut store, c, d);
        let plan = TransitiveDeriver.plan(&store).unwrap();
        let invalid = |reason| Err(rejected(DerivationStage::Plan, Some(1), reason));
        for (bad, reason) in [
            (
                Existing(ab),
                Reason::ReusedInput {
                    input: Existing(ab),
                },
            ),
            (Planned(1), Reason::ForwardReference { index: 1 }),
            (Planned(2), Reason::ForwardReference { index: 2 }),
            (
                Planned(usize::MAX),
                Reason::ForwardReference { index: usize::MAX },
            ),
        ] {
            let mut products = plan.products().to_vec();
            products[1].inputs = [Existing(ab), bad];
            assert_eq!(DerivationPlan::try_new(products), invalid(reason));
        }
        let mut products = plan.products().to_vec();
        products[1].schema_key = SchemaId::new("t.other");
        products[1].inputs = [Existing(ab), Planned(0)];
        assert_eq!(
            DerivationPlan::try_new(products),
            invalid(Reason::CrossSchemaReference { index: 0 })
        );
    }

    #[test]
    fn diamond_keeps_the_first_trigger_with_reversed_roles_and_equivalent_instances() {
        let mut store = base_store();
        annotated_schema(&mut store);
        let [a, b, c, d] = [1, 2, 3, 4].map(|value| node(&mut store, value));

        // a→c has the earliest instance ID even though b sorts before c.
        let ac = store
            .insert_relation(SCHEMA, &[(DST, c), (SRC, a)], Provenance::Observed)
            .unwrap()
            .object_id();
        edge(&mut store, a, b);
        edge(&mut store, b, d);
        edge(&mut store, a, c);
        let cd = edge(&mut store, c, d);
        edge(&mut store, c, d);

        assert_eq!(store.derive().unwrap(), 1);
        let product = derived_ids(&store)[0];
        assert_eq!(bound_objects(&store, product), (a, d));
        assert_eq!(
            store.lineage_of(product).unwrap().inputs(),
            &BTreeSet::from([ac, cd])
        );
        assert_eq!(store.derive().unwrap(), 0);
        // Removing a redundant edge reopens both paths. Incremental repair
        // must choose the same witnesses as the original full computation.
        let mut session = libmeros::composition::TransitiveSession::new(&mut store);
        assert_eq!(session.derive().unwrap(), 0);
        session.remove(product).unwrap();
        assert_eq!(
            session.plan().unwrap(),
            TransitiveDeriver.plan(session.view()).unwrap()
        );
        assert_eq!(session.derive().unwrap(), 1);
        let replacement = derived_ids(&store)[0];
        assert_ne!(replacement, product);
        assert_eq!(
            store.lineage_of(replacement).unwrap().inputs(),
            &BTreeSet::from([ac, cd])
        );
    }

    #[test]
    fn planned_inputs_use_global_indices_across_schemas() {
        const SECOND: &str = "t.other";
        let mut store = base_store();
        store.register_schema(SECOND, exactly_one_roles()).unwrap();
        store.declare_algebra(SECOND, annotation()).unwrap();
        annotated_schema(&mut store);
        let [a, b, c, d] = [1, 2, 3, 4].map(|value| node(&mut store, value));
        edge(&mut store, a, b);
        edge(&mut store, b, c);
        let [_, _, cd] = [(a, b), (b, c), (c, d)].map(|(x, y)| {
            store
                .insert_relation(SECOND, &[(SRC, x), (DST, y)], Provenance::Declared)
                .unwrap()
                .object_id()
        });

        // Both schemas produce a→c. Only the second one's product can trigger a→d.
        let plan = TransitiveDeriver.plan(&store).unwrap();
        assert_eq!(plan.len(), 4);
        assert_eq!(
            plan.products()[3].inputs,
            [DerivationInput::Planned(1), DerivationInput::Existing(cd)]
        );
        assert_eq!(store.derive().unwrap(), 4);
        let product = |to| {
            store
                .find_equivalent(SECOND, &[(SRC, a), (DST, to)])
                .unwrap()
                .unwrap()
        };
        let lineage = store.lineage_of(product(d)).unwrap();
        assert_eq!(lineage.inputs(), &BTreeSet::from([product(c), cd]));
    }

    struct ReadProbe {
        store: Store,
        bindings: RefCell<Vec<ObjectId>>,
        fail_enumeration: bool,
        fail_binding: Option<ObjectId>,
    }

    impl ReadProbe {
        fn new() -> Self {
            let mut store = base_store();
            annotated_schema(&mut store);
            chain(&mut store, 5);
            Self {
                store,
                bindings: RefCell::default(),
                fail_enumeration: false,
                fail_binding: None,
            }
        }
    }

    impl DerivationRead for ReadProbe {
        fn derivation_schema_names(&self) -> Vec<String> {
            self.store.derivation_schema_names()
        }

        fn derivation_schema(&self, key: &str) -> Option<&SchemaDef> {
            self.store.derivation_schema(key)
        }

        fn derivation_relations_of(&self, key: &str) -> Result<Vec<ObjectId>, MerosError> {
            if self.fail_enumeration {
                return Err(MerosError::SchemaNotFound(key.to_owned()));
            }
            self.store.derivation_relations_of(key)
        }

        fn derivation_bindings_of(
            &self,
            id: ObjectId,
        ) -> Result<impl Iterator<Item = (&str, ObjectId)> + '_, MerosError> {
            self.bindings.borrow_mut().push(id);
            if self.fail_binding == Some(id) {
                return Err(MerosError::NotFound(id));
            }
            self.store.derivation_bindings_of(id)
        }
    }

    #[test]
    fn reads_all_inputs_without_requiring_a_traversal_order() {
        let view = ReadProbe::new();
        let ids = view.store.derivation_relations_of(SCHEMA).unwrap();
        assert_eq!(TransitiveDeriver.plan(&view).unwrap().len(), 6);
        let mut reads = view.bindings.into_inner();
        reads.sort_unstable();
        reads.dedup();
        assert_eq!(reads, ids);
    }

    #[test]
    fn propagates_relation_enumeration_error() {
        let view = ReadProbe {
            fail_enumeration: true,
            ..ReadProbe::new()
        };
        assert_eq!(
            TransitiveDeriver.plan(&view),
            Err(MerosError::SchemaNotFound(SCHEMA.to_owned()))
        );
    }

    #[test]
    fn propagates_binding_error_instead_of_planning_a_partial_closure() {
        let mut view = ReadProbe::new();
        let missing = view.store.relations_of(SCHEMA).unwrap().last().unwrap();
        view.fail_binding = Some(missing);
        assert_eq!(
            TransitiveDeriver.plan(&view),
            Err(MerosError::NotFound(missing))
        );
    }
}

mod session_tests {
    use super::*;
    use libmeros::composition::{Deriver, TransitiveDeriver, TransitiveSession};

    fn insert(session: &mut TransitiveSession<'_, Store>, a: ObjectId, b: ObjectId) -> ObjectId {
        session
            .insert_relation(SCHEMA, &[(DST, b), (SRC, a)], Provenance::Observed)
            .unwrap()
            .object_id()
    }

    fn check_and_derive(session: &mut TransitiveSession<'_, Store>) -> usize {
        let before = session.view().revision().as_u64();
        let expected = TransitiveDeriver.plan(session.view()).unwrap();
        assert_eq!(session.plan().unwrap(), expected);
        assert_eq!(session.view().revision().as_u64(), before);
        assert_eq!(session.derive().unwrap(), expected.len());
        assert_eq!(
            session.view().revision().as_u64(),
            before + u64::from(!expected.is_empty())
        );
        assert!(TransitiveDeriver.plan(session.view()).unwrap().is_empty());
        expected.len()
    }

    #[test]
    fn later_queued_edges_see_new_products_and_lineage_survives_removal() {
        let mut store = base_store();
        annotated_schema(&mut store);
        let [a, b, c, d] = [1, 2, 3, 4].map(|v| node(&mut store, v));
        let bc = edge(&mut store, b, c);
        let ab = edge(&mut store, a, b);
        edge(&mut store, a, c);
        let mut session = TransitiveSession::new(&mut store);
        assert_eq!(check_and_derive(&mut session), 0);

        // FIFO visits a→b after b→c creates b→d, before a→c can use c→d.
        insert(&mut session, c, d);
        assert_eq!(check_and_derive(&mut session), 2);
        let ids = derived_ids(session.view());
        let (bd, ad) = (ids[0], ids[1]);
        assert_eq!(bound_objects(session.view(), bd), (b, d));
        assert_eq!(bound_objects(session.view(), ad), (a, d));
        let lineage = session.view().lineage_of(ad).unwrap();
        assert_eq!(lineage.inputs(), &BTreeSet::from([ab, bd]));

        session.remove(bd).unwrap();
        let revision = session.view().revision();
        assert_eq!(session.remove(bd), Err(MerosError::NotFound(bd)));
        assert!(
            session
                .insert_relation(SCHEMA, &[(SRC, a)], Provenance::Declared)
                .is_err()
        );
        assert_eq!(session.view().revision(), revision);
        assert_eq!(check_and_derive(&mut session), 1);
        assert!(!session.view().exists(bd));
        session.remove(bc).unwrap();
        assert_eq!(check_and_derive(&mut session), 0);
        assert_eq!(session.view().lineage_of(ad), Some(lineage));
        assert_eq!(products(session.view()), BTreeSet::from([(1, 4), (2, 4)]));
    }

    #[test]
    fn duplicate_left_does_not_get_a_second_turn_after_a_new_trigger() {
        let mut store = base_store();
        annotated_schema(&mut store);
        let [x, y, a, b] = [1, 2, 3, 4].map(|v| node(&mut store, v));
        edge(&mut store, x, y);
        edge(&mut store, y, a);
        edge(&mut store, x, y);
        let xa = edge(&mut store, x, a);
        let mut session = TransitiveSession::new(&mut store);
        check_and_derive(&mut session);
        let ab = insert(&mut session, a, b);
        assert_eq!(check_and_derive(&mut session), 2);
        let xb = derived_ids(session.view())[1];
        assert_eq!(
            session.view().lineage_of(xb).unwrap().inputs(),
            &BTreeSet::from([xa, ab])
        );
    }

    #[test]
    fn sparse_neighbors_keep_the_earliest_parallel_trigger() {
        use libmeros::composition::DerivationInput::Existing;
        let mut store = base_store();
        annotated_schema(&mut store);
        let nodes: Vec<_> = (1..=257).map(|i| node(&mut store, i)).collect();
        let [a, b] = [nodes[0], nodes[1]];
        let mut edges = BTreeMap::new();
        for raw in [257, 128, 65, 127, 64, 63, 3] {
            let c = nodes[raw - 1];
            edges.insert(c, edge(&mut store, b, c));
            edge(&mut store, b, c); // Parallel facts must retain the first witness.
        }
        edge(&mut store, a, nodes[63]);
        edges.remove(&nodes[63]);
        let mut session = TransitiveSession::new(&mut store);
        assert_eq!(check_and_derive(&mut session), 0);
        let ab = insert(&mut session, a, b);
        let plan = session.plan().unwrap();
        assert_eq!(plan, TransitiveDeriver.plan(session.view()).unwrap());
        assert_eq!(plan.len(), edges.len());
        for product in plan.products() {
            let [from, c] = product.endpoints;
            assert_eq!(from, a);
            let bc = edges.remove(&c).expect("each destination once");
            assert_eq!(product.inputs, [Existing(ab), Existing(bc)]);
        }
    }

    #[test]
    fn pending_removal_can_lose_either_endpoint() {
        for index in 0..2 {
            let mut store = base_store();
            annotated_schema(&mut store);
            let nodes = chain(&mut store, 2);
            let id = store.relations_of(SCHEMA).unwrap().next().unwrap();
            let mut session = TransitiveSession::new(&mut store);
            check_and_derive(&mut session);
            session.remove(id).unwrap();
            session.remove(nodes[index]).unwrap();
            assert_eq!(check_and_derive(&mut session), 0);
        }
    }

    #[test]
    fn all_three_node_graphs_match_full_plans_across_single_and_batched_edits() {
        for mask in 0_u16..512 {
            let mut store = base_store();
            annotated_schema(&mut store);
            let nodes = [1, 2, 3].map(|v| node(&mut store, v));
            let [a, b, c] = nodes;
            for i in 0..9 {
                if mask & (1 << i) != 0 {
                    edge(&mut store, nodes[i / 3], nodes[i % 3]);
                }
            }
            let mut session = TransitiveSession::new(&mut store);
            check_and_derive(&mut session);
            insert(&mut session, a, b);
            check_and_derive(&mut session);
            // If a→b was already present, removing its first instance changes the trigger.
            let first_ab = session
                .view()
                .find_equivalent(SCHEMA, &[(SRC, a), (DST, b)])
                .unwrap()
                .unwrap();
            session.remove(first_ab).unwrap();
            check_and_derive(&mut session);
            insert(&mut session, a, a);
            check_and_derive(&mut session);

            insert(&mut session, b, c);
            assert_eq!(
                session.plan().unwrap(),
                TransitiveDeriver.plan(session.view()).unwrap()
            );
            insert(&mut session, c, a);
            check_and_derive(&mut session);
        }
    }
}

#[test]
fn invalid_lineage_aborts_the_whole_plan() -> Result<(), MerosError> {
    use libmeros::composition::{
        DerivationPlan, Deriver, TransitiveDeriver, apply_derivation_plan,
    };

    let mut store = base_store();
    annotated_schema(&mut store);
    let nodes = chain(&mut store, 4);
    let before = store.revision();
    let edges: Vec<_> = store.relations_of(SCHEMA)?.collect();
    let mut products = TransitiveDeriver.plan(&store)?.products().to_vec();
    let partial = DerivationPlan::try_new(products[..1].to_vec())?;
    let mut tx = store.begin_transaction();
    assert_eq!(apply_derivation_plan(&mut tx, &partial)?, 1);
    drop(tx);
    assert_eq!(store.revision(), before);
    products[1].endpoints = [nodes[3], nodes[0]];
    let plan = DerivationPlan::try_new(products)?;
    let mut tx = store.begin_transaction();
    let error = rejected(
        DerivationStage::Write,
        Some(1),
        Reason::InvalidWitness {
            inputs: [edges[1], edges[2]],
            endpoints: [nodes[3], nodes[0]],
        },
    );
    assert_eq!(apply_derivation_plan(&mut tx, &plan), Err(error.clone()));
    assert_eq!(tx.remove(nodes[0]), Err(error.clone()));
    assert_eq!(tx.commit(), Err(error));
    assert_eq!(store.revision(), before);
    assert_eq!(store.relations_of(SCHEMA)?.count(), 3);
    assert_eq!(store.derive()?, 3);
    Ok(())
}

fn run_proposal(
    store: Store,
    products: &[libmeros::composition::DerivationProduct],
) -> (Result<usize, MerosError>, Store) {
    use libmeros::composition::*;
    struct Engine<'a>(&'a [DerivationProduct]);
    impl CapabilityProvider for Engine<'_> {
        fn capability() -> Capability {
            TransitiveDeriver::capability()
        }
    }
    impl Deriver for Engine<'_> {
        fn plan<R: DerivationRead + ?Sized>(&self, _: &R) -> Result<DerivationPlan, MerosError> {
            DerivationPlan::try_new(self.0.to_vec())
        }
    }

    let mut core = MerosCore::builder()
        .derivation(Engine(products))
        .store(store)
        .query(IndexedQuery)
        .codec(CsrCodec)
        .build()
        .unwrap();
    (core.derive(), core.into_parts().0)
}

#[test]
fn schema_order_does_not_invent_a_missing_edge() -> Result<(), MerosError> {
    use libmeros::composition::{CodecState, Deriver, TransitiveDeriver};
    let mut store = base_store();
    let [x, y, z] = [1, 2, 3].map(|v| node(&mut store, v));
    for key in ["c", "b", "a"] {
        store.register_schema(key, exactly_one_roles())?;
        store.declare_algebra(key, annotation())?;
        for (u, v) in [(x, y), (y, z)] {
            store.insert_relation(key, &[(SRC, u), (DST, v)], Provenance::Declared)?;
        }
    }
    store.register_schema("plain", exactly_one_roles())?;
    let plan = TransitiveDeriver.plan(&store)?;
    let [a, b, c] = plan.products() else {
        panic!("expected one product per schema")
    };
    let before = (store.revision(), store.next_id_raw());
    let mut unknown = a.clone();
    unknown.schema_key = "unknown".into();
    let mut plain = a.clone();
    plain.schema_key = "plain".into();
    for (items, index, reason) in [
        (
            vec![b, c],
            None,
            Reason::MissingEdge {
                schema: "a".into(),
                endpoints: [x, z],
            },
        ),
        (
            vec![a, a, b, c],
            Some(1),
            Reason::DuplicateProduct { endpoints: [x, z] },
        ),
        (
            vec![b, a, c],
            Some(0),
            Reason::SchemaOrder {
                expected: "a".into(),
                actual: "b".into(),
            },
        ),
        (
            vec![a, c, b],
            Some(1),
            Reason::SchemaOrder {
                expected: "b".into(),
                actual: "c".into(),
            },
        ),
        (
            vec![&unknown, a, b, c],
            Some(0),
            Reason::UnexpectedSchema {
                schema: "unknown".into(),
            },
        ),
        (
            vec![a, &plain, b, c],
            Some(1),
            Reason::UnexpectedSchema {
                schema: "plain".into(),
            },
        ),
    ] {
        let batch: Vec<_> = items.into_iter().cloned().collect();
        let (result, s) = run_proposal(store, &batch);
        assert_eq!(
            result,
            Err(rejected(DerivationStage::Closure, index, reason))
        );
        store = s;
        assert_eq!((store.revision(), store.next_id_raw()), before);
        assert!(store.codec_lineages().is_empty());
    }
    assert_eq!(run_proposal(store, plan.products()).0, Ok(3));
    Ok(())
}

#[test]
fn composed_derive_checks_external_closure_before_issuing_ids() -> Result<(), MerosError> {
    use libmeros::composition::{DerivationInput::*, *};

    let mut store = base_store();
    annotated_schema(&mut store);
    let [a, b, c, d] = [1, 2, 3, 4].map(|v| node(&mut store, v));
    let first = edge(&mut store, a, b);
    let ab = Existing(first);
    let bc = Existing(edge(&mut store, b, c));
    let cd = Existing(edge(&mut store, c, d));
    let parallel = edge(&mut store, a, b);
    let next = ObjectId::from_raw(parallel.as_raw() + 1).unwrap();
    let before = store.revision();
    let product = |endpoints, inputs| DerivationProduct {
        schema_key: SCHEMA.into(),
        rule: annotation(),
        endpoints,
        inputs,
    };
    // Different order and proof from the built-in FIFO planner.
    let bd = product([b, d], [bc, cd]);
    let ac = product([a, c], [ab, bc]);
    let ad = product([a, d], [ab, Planned(0)]);
    let good = [bd.clone(), ac.clone(), ad.clone()];
    let mut wrong_rule = good.to_vec();
    wrong_rule[1].rule = AlgebraicAnnotation::Transitive {
        r_from: DST.into(),
        r_to: SRC.into(),
    };
    let mut extra = good.to_vec();
    extra.push(ac.clone());
    let mut unknown = good.to_vec();
    unknown.push(DerivationProduct {
        schema_key: "other".into(),
        ..ac.clone()
    });
    let missing = |endpoints| Reason::MissingEdge {
        schema: SCHEMA.into(),
        endpoints,
    };
    for (bad, index, reason) in [
        (vec![], None, missing([a, c])),
        (vec![bd.clone(), ac.clone()], None, missing([a, d])),
        (
            extra,
            Some(3),
            Reason::DuplicateProduct { endpoints: [a, c] },
        ),
        (
            unknown,
            Some(3),
            Reason::UnexpectedSchema {
                schema: "other".into(),
            },
        ),
        (wrong_rule, Some(1), Reason::RuleMismatch),
        (
            vec![product([c, a], [ab, bc])],
            Some(0),
            Reason::EndpointMismatch {
                expected: [a, c],
                actual: [c, a],
            },
        ),
        (
            vec![bd.clone(), ac.clone(), product([a, d], [ab, cd])],
            Some(2),
            Reason::DisconnectedInputs {
                left_to: b,
                right_from: c,
            },
        ),
        (
            vec![
                bd.clone(),
                ac.clone(),
                product([a, d], [ab, Existing(next)]),
            ],
            Some(2),
            Reason::InvalidInput { id: next },
        ),
        (
            vec![bd.clone(), product([a, c], [bc, ab]), ad.clone()],
            Some(1),
            Reason::DisconnectedInputs {
                left_to: c,
                right_from: a,
            },
        ),
        (
            vec![bd, product([a, c], [Existing(parallel), bc]), ad],
            Some(1),
            Reason::InvalidInput { id: parallel },
        ),
    ] {
        let (result, unchanged) = run_proposal(store, &bad);
        assert_eq!(
            result,
            Err(rejected(DerivationStage::Closure, index, reason))
        );
        store = unchanged;
        assert_eq!(store.revision(), before);
        assert_eq!(store.relations_of(SCHEMA)?.count(), 4);
    }
    let (result, closed) = run_proposal(store, &good);
    assert_eq!(result, Ok(3));
    assert_eq!(closed.revision().as_u64(), before.as_u64() + 1);
    assert_eq!(
        closed.find_equivalent(SCHEMA, &[(SRC, b), (DST, d)])?,
        Some(next)
    );
    let ad = closed
        .find_equivalent(SCHEMA, &[(SRC, a), (DST, d)])?
        .unwrap();
    assert_eq!(
        *closed.lineage_of(ad).unwrap().inputs(),
        BTreeSet::from([first, next])
    );
    let (repeated, closed) = run_proposal(closed, &good);
    assert_eq!(
        repeated,
        Err(rejected(
            DerivationStage::Closure,
            Some(0),
            Reason::DuplicateProduct { endpoints: [b, d] }
        ))
    );
    let (empty, closed) = run_proposal(closed, &[]);
    assert_eq!(empty, Ok(0));
    assert_eq!(closed.revision().as_u64(), before.as_u64() + 1);
    Ok(())
}

#[test]
fn direct_writes_reject_before_issuing_ids_and_remember_the_first_error() -> Result<(), MerosError>
{
    use libmeros::composition::CodecState;
    let mut store = base_store();
    store.register_schema(
        SCHEMA,
        [SRC, DST].map(|r| (r, RoleTarget::Any, Multiplicity::ZeroOrMore)),
    )?;
    store.declare_algebra(SCHEMA, annotation())?;
    let [a, b, c] = [1, 2, 3].map(|i| node(&mut store, i));
    let ab = edge(&mut store, a, b);
    let bc = edge(&mut store, b, c);
    let before = (store.revision(), store.next_id_raw());
    let reversed = AlgebraicAnnotation::Transitive {
        r_from: DST.into(),
        r_to: SRC.into(),
    };
    let bad = |reason| rejected(DerivationStage::Write, None, reason);
    let ac = [(SRC, a), (DST, c)];
    let valid = BTreeSet::from([ab, bc]);
    for (bindings, rule, inputs, error) in [
        (
            &[("unknown", a)][..],
            reversed.clone(),
            BTreeSet::new(),
            MerosError::UnknownRole {
                schema: SCHEMA.into(),
                role: "unknown".into(),
            },
        ),
        (&ac, reversed, BTreeSet::new(), bad(Reason::RuleMismatch)),
        (
            &ac,
            annotation(),
            [a].into(),
            bad(Reason::InputCount { actual: 1 }),
        ),
        (
            &ac,
            annotation(),
            [a, ab, bc].into(),
            bad(Reason::InputCount { actual: 3 }),
        ),
        (
            &ac[..1],
            annotation(),
            valid.clone(),
            bad(Reason::InvalidBindings),
        ),
        (
            &ac,
            annotation(),
            [ab, a].into(),
            bad(Reason::InvalidInput { id: a }),
        ),
        (
            &[(SRC, c), (DST, a)],
            annotation(),
            valid.clone(),
            bad(Reason::InvalidWitness {
                inputs: [ab, bc],
                endpoints: [c, a],
            }),
        ),
    ] {
        let mut tx = store.begin_transaction();
        assert_eq!(
            tx.insert_derived_relation(SCHEMA, bindings, rule, inputs),
            Err(error.clone())
        );
        assert_eq!(
            tx.insert_derived_relation(SCHEMA, &ac, annotation(), valid.clone()),
            Err(error.clone())
        );
        assert_eq!(tx.commit(), Err(error));
        assert_eq!((store.revision(), store.next_id_raw()), before);
        assert!(store.codec_lineages().is_empty());
    }
    Ok(())
}
