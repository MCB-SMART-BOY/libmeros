//! A conforming engine can return the same IDs in the same order as IndexedQuery.
//! Observe delegation separately, without changing the result contract.
use libmeros::composition::{
    BuildError, Capability, CapabilityProvider, IndexedQuery, MerosCore, MerosError, ObjectId,
    Provenance, QUERY_STANDARD, QueryEngine, Store,
};
use std::cell::Cell;

#[derive(Default)]
struct Probe<const VALID: bool, const OWNS_PROFILE: bool = true> {
    objects: Cell<bool>,
    relations: Cell<bool>,
}

impl<const VALID: bool, const OWNS_PROFILE: bool> CapabilityProvider
    for Probe<VALID, OWNS_PROFILE>
{
    fn capability() -> Capability {
        Capability {
            standard: QUERY_STANDARD,
            version: if VALID { "1.0" } else { "0.0" },
            profiles: if OWNS_PROFILE {
                &["query.base"]
            } else {
                &["store.base"]
            },
        }
    }
}

type Ids = Result<Vec<ObjectId>, MerosError>;

impl<const VALID: bool, const OWNS_PROFILE: bool> QueryEngine<Store>
    for Probe<VALID, OWNS_PROFILE>
{
    fn objects_of_type(&self, s: &Store, key: &str) -> Vec<ObjectId> {
        self.objects.set(true);
        IndexedQuery.objects_of_type(s, key)
    }
    fn relations_of(&self, s: &Store, key: &str) -> Ids {
        self.relations.set(true);
        IndexedQuery.relations_of(s, key)
    }
    fn involving(&self, s: &Store, key: &str, id: ObjectId) -> Ids {
        IndexedQuery.involving(s, key, id)
    }
    fn involving_role(&self, s: &Store, key: &str, role: &str, id: ObjectId) -> Ids {
        IndexedQuery.involving_role(s, key, role, id)
    }
    fn involving_any(&self, s: &Store, key: &str, ids: &[ObjectId]) -> Ids {
        IndexedQuery.involving_any(s, key, ids)
    }
    fn find_equivalent(
        &self,
        s: &Store,
        key: &str,
        query: &[(&str, ObjectId)],
    ) -> Result<Option<ObjectId>, MerosError> {
        IndexedQuery.find_equivalent(s, key, query)
    }
    fn bindings_of(&self, s: &Store, id: ObjectId) -> Result<Vec<(String, ObjectId)>, MerosError> {
        IndexedQuery.bindings_of(s, id)
    }
}

#[test]
fn builder_checks_query_version_and_ownership() {
    assert!(matches!(
        MerosCore::builder()
            .query(Probe::<true, false>::default())
            .build(),
        Err(BuildError::UnknownProfile {
            component: "query",
            standard: QUERY_STANDARD,
            profile: "store.base"
        })
    ));
    assert_eq!(
        MerosCore::builder()
            .query(Probe::<false>::default())
            .build()
            .err(),
        Some(BuildError::UnsupportedStandard {
            standard: QUERY_STANDARD,
            version: "0.0"
        })
    );
}

#[test]
fn composed_queries_use_the_selected_engine() -> Result<(), MerosError> {
    let mut core = MerosCore::builder()
        .query(Probe::<true>::default())
        .build()
        .unwrap();
    let s = core.store_mut();
    s.register_type::<u8>("item")?;
    s.register_data_relation("r", [("x", "item"), ("y", "item")])?;
    let [a, b] = [1u8, 2].map(|n| s.insert(n, Provenance::Declared).unwrap());
    let r = s.insert_relation("r", &[("x", a), ("y", b)], Provenance::Observed)?;
    for (x, y, expected) in [(a, b, Some(r.object_id())), (b, a, None)] {
        let [l, r] = [("x", x), ("y", y)];
        for row in [&[l, r][..], &[r, l, r], &[l, l, r]] {
            assert_eq!(s.find_equivalent("r", row)?, expected);
            assert_eq!(IndexedQuery.find_equivalent(s, "r", row)?, expected);
        }
    }
    assert_eq!(core.objects_of_type("item"), [a, b]);
    assert!(core.query().objects.get());
    assert_eq!(core.relations_of("r")?, [r.object_id()]);
    assert!(core.query().relations.get());
    Ok(())
}
