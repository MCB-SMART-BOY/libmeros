//! v0.1-R1 Codec hardening regressions: persistent identity boundary,
//! registry/type consistency, counter-exhaustion boundary and ObjectRef
//! namespace resolution.

use libmeros::composition::{
    BoundStore, CodecError, CodecRegistry, CodecState, CsrCodec, DecodedCodecState,
    ModularBoundStore, ObjectId, ObjectRef, Provenance, Revision, StateCodec, Store, StoreId,
};

fn sid(value: &str) -> StoreId {
    StoreId::new(value.as_bytes()).unwrap()
}

fn empty_codec_bytes(store: &BoundStore, registry: &CodecRegistry) -> Vec<u8> {
    store.export(registry).unwrap()
}

// Simulate a codec that ignores the live state and returns a different store's
// valid snapshot. BoundStore owns the transaction and namespace boundaries.
#[derive(Default)]
struct WrongSnapshot;

impl StateCodec for WrongSnapshot {
    fn format_version(&self) -> u32 {
        CsrCodec.format_version()
    }

    fn encode(
        &self,
        _: &StoreId,
        _: &dyn CodecState,
        _: Revision,
        registry: &CodecRegistry,
    ) -> Result<Vec<u8>, CodecError> {
        BoundStore::new(sid("unrelated")).export(registry)
    }

    fn decode(
        &self,
        bytes: &[u8],
        registry: &CodecRegistry,
    ) -> Result<DecodedCodecState, CodecError> {
        CsrCodec.decode_store(bytes, registry)
    }
}

#[test]
fn bound_store_checks_the_source_namespace_when_cloning() {
    let store = ModularBoundStore::<Store, WrongSnapshot>::new(sid("source"));
    assert_eq!(
        store
            .clone_as(sid("branch"), &CodecRegistry::new())
            .unwrap_err(),
        CodecError::StoreIdMismatch {
            expected: sid("source"),
            actual: sid("unrelated")
        },
    );
}

#[test]
fn bound_store_rejects_unsettled_transactions_before_calling_a_custom_codec() {
    let mut store = ModularBoundStore::<Store, WrongSnapshot>::new(sid("source"));
    std::mem::forget(store.begin_transaction());
    assert_eq!(
        store.export(&CodecRegistry::new()),
        Err(CodecError::TransactionActive)
    );
}

#[test]
fn memory_restore_rejects_inconsistent_metadata_before_rebuilding_indexes() {
    let registry = CodecRegistry::new();
    let mut store = BoundStore::new(sid("two-scopes"));
    let member = store
        .create_scope([], Provenance::Declared)
        .unwrap()
        .object_id();
    let scope = store
        .create_scope([member], Provenance::Declared)
        .unwrap()
        .object_id();
    let bytes = store.export(&registry).unwrap();
    // A custom decoder must not be able to make the next write reuse a live id.
    let restore = |active, revision, next_id| {
        let mut state = CsrCodec.decode_store(&bytes, &registry).unwrap();
        state.data.transaction_active = active;
        state.data.revision = Revision::from_raw(revision);
        state.data.next_id = next_id;
        Store::from_codec_state(state.data, state.type_registry).err()
    };
    assert_eq!(
        restore(false, 2, scope.as_raw()),
        Some(CodecError::ObjectIdOutOfRange(scope))
    );
    assert_eq!(restore(true, 2, 3), Some(CodecError::TransactionActive));
    assert_eq!(restore(false, 2, 0), Some(CodecError::InvalidNextId));
    assert_eq!(
        restore(false, u64::MAX, 3),
        Some(CodecError::CounterExhausted {
            counter: "revision"
        })
    );
    assert_eq!(
        restore(false, 2, u64::MAX),
        Some(CodecError::CounterExhausted { counter: "next_id" })
    );
    assert_eq!(restore(false, u64::MAX - 1, u64::MAX - 1), None);
}

#[test]
fn bound_store_mutations_forward_without_exposing_store_replacement() {
    let mut store = BoundStore::new(sid("bound"));
    store.register_type::<u32>("h.number").unwrap();
    let first = store.insert(1u32, Provenance::Declared).unwrap();
    let scope = store
        .create_scope([first], Provenance::Declared)
        .unwrap()
        .object_id();
    store.add_member(scope, first).unwrap();
    let before_rev = store.revision().as_u64();
    let second = store
        .transaction(|tx| tx.insert(2u32, Provenance::Declared))
        .unwrap();
    assert_eq!(store.revision().as_u64(), before_rev + 1);
    assert_ne!(first, second);
    assert_eq!(
        store.get::<u32>(first).unwrap(),
        &1,
        "explicit controlled mutations preserve the bound store contents"
    );
    assert_eq!(store.store_id(), &sid("bound"));
}

#[test]
fn registry_rejects_duplicate_rust_type_bindings() {
    let mut registry = CodecRegistry::new();
    registry.register_type_key::<u32>("h.a").unwrap();
    let error = registry.register_type_key::<u32>("h.b").unwrap_err();
    assert!(
        matches!(error, CodecError::RustTypeConflict { ref type_key, ref existing_key }
            if type_key == "h.b" && existing_key == "h.a"),
        "one Rust type may not back two TypeKeys, got {error:?}"
    );
}

#[test]
fn registry_rejects_type_binding_mismatch_even_without_data_objects() {
    let mut store = BoundStore::new(sid("registry-mismatch"));
    store.register_type::<u32>("h.number").unwrap();
    let mut registry = CodecRegistry::new();
    registry.register_type_key::<String>("h.number").unwrap();
    let error = store.export(&registry).unwrap_err();
    assert!(
        matches!(error, CodecError::TypeBindingMismatch { ref type_key } if type_key == "h.number"),
        "export must verify host registry type against the Store registry, got {error:?}"
    );
}

#[test]
fn object_ref_resolution_checks_namespace_and_liveness() {
    let mut store = BoundStore::new(sid("store-a"));
    store.register_type::<u32>("h.number").unwrap();
    let object = store.insert(7u32, Provenance::Declared).unwrap();
    let local = ObjectRef::new(sid("store-a"), object);
    assert_eq!(store.resolve(&local).unwrap(), object);

    let foreign = ObjectRef::new(sid("store-b"), object);
    let error = store.resolve(&foreign).unwrap_err();
    assert!(
        matches!(error, CodecError::ForeignReference { ref expected, ref actual }
            if expected == &sid("store-a") && actual == &sid("store-b")),
        "a foreign ObjectRef must never resolve by numeric id, got {error:?}"
    );

    let missing = ObjectRef::new(sid("store-a"), ObjectId::from_raw(999).unwrap());
    let error = store.resolve(&missing).unwrap_err();
    assert!(
        matches!(error, CodecError::UnknownReferencedObject(id) if id == missing.object_id()),
        "a missing local object must be rejected, got {error:?}"
    );
}

#[test]
fn codec_rejects_exhausted_counter_snapshots() {
    let registry = CodecRegistry::new();
    let store = BoundStore::new(sid("exhaust"));
    let bytes = empty_codec_bytes(&store, &registry);
    let id_len = store.store_id().as_bytes().len();
    let revision_offset = 8 + 4 + 4 + id_len;
    let next_id_offset = revision_offset + 8;

    let mut exhausted_revision = bytes.clone();
    exhausted_revision[revision_offset..revision_offset + 8]
        .copy_from_slice(&u64::MAX.to_le_bytes());
    let error = BoundStore::recover(&exhausted_revision, &sid("exhaust"), &registry).unwrap_err();
    assert!(
        matches!(
            error,
            CodecError::CounterExhausted {
                counter: "revision"
            }
        ),
        "exhausted persisted Revision must be rejected, got {error:?}"
    );

    let mut exhausted_next_id = bytes.clone();
    exhausted_next_id[next_id_offset..next_id_offset + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    let error = BoundStore::recover(&exhausted_next_id, &sid("exhaust"), &registry).unwrap_err();
    assert!(
        matches!(error, CodecError::CounterExhausted { counter: "next_id" }),
        "exhausted persisted next_id must be rejected, got {error:?}"
    );
}

#[test]
fn malicious_csr_headers_are_rejected_before_allocation() {
    let registry = CodecRegistry::new();
    let store = BoundStore::new(sid("malicious"));
    let bytes = store.export(&registry).unwrap();

    let mut oversized_length = bytes.clone();
    oversized_length[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    let error = BoundStore::recover(&oversized_length, &sid("malicious"), &registry).unwrap_err();
    assert!(
        matches!(
            error,
            CodecError::ResourceLimit {
                kind: "store_id",
                ..
            }
        ),
        "oversized string length must hit explicit resource limit, got {error:?}"
    );

    let id_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let type_count_offset = 16 + id_len + 8 + 8;
    let mut oversized_count = bytes.clone();
    oversized_count[type_count_offset..type_count_offset + 4]
        .copy_from_slice(&u32::MAX.to_le_bytes());
    let error = BoundStore::recover(&oversized_count, &sid("malicious"), &registry).unwrap_err();
    assert!(
        matches!(
            error,
            CodecError::ResourceLimit {
                kind: "type_keys",
                ..
            }
        ),
        "oversized sequence count must hit explicit resource limit, got {error:?}"
    );
}
