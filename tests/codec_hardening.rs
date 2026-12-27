//! v0.1-R1 Codec hardening regressions: persistent identity boundary,
//! registry/type consistency, counter-exhaustion boundary and ObjectRef
//! namespace resolution.

use libmeros::composition::{
    BoundStore, CodecError, CodecRegistry, CodecState, CsrCodec, DecodedCodecState,
    ModularBoundStore, Provenance::Declared, Revision, StateCodec, Store, StoreId,
};
use libmeros::composition::{
    CodecObject, CodecStateData, Lineage, ObjectId, SchemaDef, TypeRegistry,
};
use std::collections::BTreeMap;

fn sid(value: &str) -> StoreId {
    StoreId::new(value.as_bytes()).unwrap()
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
fn registry_bijection_also_applies_without_objects() -> Result<(), Box<dyn std::error::Error>> {
    let mut db = BoundStore::new(sid("empty"));
    db.register_type::<u32>("n")?;
    let mut reg = CodecRegistry::new();
    reg.register_type_key::<String>("n")?;
    assert_eq!(
        reg.register_type_key::<String>("other"),
        Err(CodecError::RustTypeConflict {
            type_key: "other".into(),
            existing_key: "n".into(),
        })
    );
    assert_eq!(
        reg.register_type_key::<u32>("n"),
        Err(CodecError::DuplicateTypeKey("n".into()))
    );
    assert_eq!(
        db.export(&reg),
        Err(CodecError::TypeBindingMismatch {
            type_key: "n".into()
        })
    );
    Ok(())
}

#[test]
fn malformed_metadata_is_rejected_at_both_handoffs() -> Result<(), Box<dyn std::error::Error>> {
    let reg = CodecRegistry::new();
    let mut db = BoundStore::new(sid("s"));
    let obj = db.create_scope([], Declared)?.object_id();
    let bytes = db.export(&reg)?;
    let restore = |active, rev, next| {
        let mut decoded = CsrCodec.decode_store(&bytes, &reg).unwrap();
        decoded.data.transaction_active = active;
        decoded.data.revision = Revision::from_raw(rev);
        decoded.data.next_id = next;
        Store::from_codec_state(decoded.data, decoded.type_registry).err()
    };
    assert_eq!(restore(true, 1, 2), Some(CodecError::TransactionActive));
    let max = u64::MAX;
    // Native store import and CSR decode must each check counters independently.
    for (rev, next, expected) in [
        (1, 0, Some(CodecError::InvalidNextId)),
        (1, 1, Some(CodecError::ObjectIdOutOfRange(obj))),
        (
            max,
            2,
            Some(CodecError::CounterExhausted {
                counter: "revision",
            }),
        ),
        (
            1,
            max,
            Some(CodecError::CounterExhausted { counter: "next_id" }),
        ),
        (max - 1, max - 1, None),
    ] {
        assert_eq!(restore(false, rev, next), expected);
        let mut input = bytes.clone();
        input[17..25].copy_from_slice(&rev.to_le_bytes());
        input[25..33].copy_from_slice(&next.to_le_bytes());
        assert_eq!(CsrCodec.decode_store(&input, &reg).err(), expected);
    }
    Ok(())
}

#[test]
fn csr_v1_empty_image_has_independent_layout_and_known_bit_flips() {
    // Header, version, length-prefixed namespace, revision, next ID, four empty tables.
    let mut image = [0u8; 49];
    image[..8].copy_from_slice(b"MEROSCSR");
    image[8] = 1;
    image[12] = 1;
    image[16] = b's';
    image[25] = 1;
    let reg = CodecRegistry::new();
    let store = BoundStore::new(sid("s"));
    assert_eq!(store.export(&reg).unwrap(), image);
    let decode = |bytes: &[u8]| CsrCodec.decode_store(bytes, &reg);
    let restored = BoundStore::recover(&image, store.store_id(), &reg).unwrap();
    assert_eq!(restored.revision().as_u64(), 0);
    assert_eq!(restored.schemas().count(), 0);
    for end in 0..image.len() {
        assert_eq!(
            decode(&image[..end]).err(),
            Some(CodecError::Truncated),
            "end {end}"
        );
    }
    let mut trailing = image.to_vec();
    trailing.push(0);
    assert_eq!(decode(&trailing).err(), Some(CodecError::TrailingBytes));

    // A single flip can only change the opaque namespace or a valid counter.
    for i in 0..image.len() {
        for bit in 0..8 {
            let mut changed = image;
            changed[i] ^= 1 << bit;
            let valid = (16..33).contains(&i) && !(i == 25 && bit == 0);
            let changed_state = decode(&changed);
            assert_eq!(changed_state.is_ok(), valid, "byte {i}, bit {bit}");
            if let Ok(decoded) = changed_state {
                assert_eq!(decoded.store_id.as_bytes(), &changed[16..17]);
                assert_eq!(
                    decoded.data.revision.as_u64().to_le_bytes(),
                    changed[17..25]
                );
                assert_eq!(decoded.data.next_id.to_le_bytes(), changed[25..33]);
                assert!(!decoded.data.transaction_active);
            }
        }
    }
    image[8] = 2;
    assert_eq!(
        decode(&image).err(),
        Some(CodecError::UnsupportedFormatVersion(2))
    );
    image[0] = 0;
    assert!(matches!(decode(&image), Err(CodecError::InvalidFormat(_))));
}

// Only an external implementation can report zero. Store's counter is NonZeroU64.
struct EmptyState(u64);
impl CodecState for EmptyState {
    fn next_id_raw(&self) -> u64 {
        self.0
    }
    fn transaction_active(&self) -> bool {
        false
    }
    fn type_keys(&self) -> Vec<String> {
        vec![]
    }
    fn type_id_for_key(&self, _: &str) -> Option<std::any::TypeId> {
        None
    }
    fn schema_defs(&self) -> BTreeMap<String, SchemaDef> {
        BTreeMap::new()
    }
    fn codec_objects(&self) -> BTreeMap<ObjectId, CodecObject> {
        BTreeMap::new()
    }
    fn codec_lineages(&self) -> BTreeMap<ObjectId, Lineage> {
        BTreeMap::new()
    }
    fn from_codec_state(_: CodecStateData, _: TypeRegistry) -> Result<Self, CodecError> {
        unreachable!("export-only fixture")
    }
}

#[test]
fn validate_an_external_high_water_mark_even_without_live_objects() {
    let reg = CodecRegistry::new();
    let export =
        |next| CsrCodec.encode_store(&sid("x"), &EmptyState(next), Revision::from_raw(0), &reg);
    assert_eq!(export(0), Err(CodecError::InvalidNextId));
    assert_eq!(
        export(u64::MAX),
        Err(CodecError::CounterExhausted { counter: "next_id" })
    );
    let restored = BoundStore::recover(&export(37).unwrap(), &sid("x"), &reg).unwrap();
    assert_eq!(restored.next_id_raw(), 37);
}

#[test]
fn csr_members_are_a_strictly_increasing_set() -> Result<(), Box<dyn std::error::Error>> {
    let reg = CodecRegistry::new();
    let mut db = BoundStore::new(sid("s"));
    let a = db.create_scope([], Declared)?.object_id();
    let b = db.create_scope([], Declared)?.object_id();
    db.create_scope([b, a], Declared)?;
    let mut bytes = db.export(&reg)?;
    // Last record has two member IDs followed by the empty lineage count.
    let offset = bytes.len() - 20;
    let pair = &mut bytes[offset..offset + 16];
    assert_eq!(&pair[..8], &a.as_raw().to_le_bytes());
    assert_eq!(&pair[8..], &b.as_raw().to_le_bytes());
    for (x, y) in [(a, a), (b, a)] {
        bytes[offset..offset + 8].copy_from_slice(&x.as_raw().to_le_bytes());
        bytes[offset + 8..offset + 16].copy_from_slice(&y.as_raw().to_le_bytes());
        assert!(matches!(
            CsrCodec.decode_store(&bytes, &reg),
            Err(CodecError::InvalidFormat(_))
        ));
    }
    Ok(())
}
