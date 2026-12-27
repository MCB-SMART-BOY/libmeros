//! Exercise the same state through recovery, import and cloning. Check actual
//! queries as well as bytes, since indexes are reconstructed on restore.
use libmeros::composition::{
    AlgebraicAnnotation, BoundStore, CodecError, CodecRegistry, CodecState, DeriveExt,
    DeriveTransactionExt, MerosError, Multiplicity::*, ObjectId, ObjectKind, ObjectRead, ObjectRef,
    Provenance::*, RelationRead, RoleTarget::*, Store, StoreId,
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn registry(version: u32) -> Result<CodecRegistry> {
    let mut reg = CodecRegistry::new();
    reg.register_payload_codec::<u8, _, _>(
        "n",
        version,
        |n| Ok(vec![*n]),
        |bytes| match bytes {
            [n] => Ok(*n),
            _ => Err(CodecError::Payload("expected one byte".into())),
        },
    )?;
    Ok(reg)
}

fn pair(a: ObjectId, b: ObjectId) -> [(&'static str, ObjectId); 2] {
    [("from", a), ("to", b)]
}

#[test]
fn recovery_and_forks_preserve_queries_and_history() -> Result {
    let mut reg = registry(1)?;
    reg.register_payload_codec::<Vec<u8>, _, _>("blob", 3, |b| Ok(b.clone()), |b| Ok(b.to_vec()))?;
    let id = StoreId::new("main")?;
    let mut db = BoundStore::bind(id.clone(), Store::new());
    db.register_type::<u8>("n")?;
    db.register_type::<Vec<u8>>("blob")?;
    let payload: Vec<u8> = (0..=255).collect();
    let blob = db.insert(payload.clone(), Observed)?;
    db.register_schema(
        "link",
        ["from", "to"].map(|r| (r, Data("n".into()), ExactlyOne)),
    )?;
    db.declare_algebra(
        "link",
        AlgebraicAnnotation::Transitive {
            r_from: "from".into(),
            r_to: "to".into(),
        },
    )?;
    // Keep declaration order and binding order deliberately different.
    db.register_schema(
        "hub",
        [
            ("typed", Data("n".into()), ZeroOrMore),
            ("scope", AnyScope, AtMostOne),
            ("link", RelationOf("link".into()), ExactlyOne),
            ("other", AnyRelation, OneOrMore),
            ("any", Any, ExactlyOne),
        ],
    )?;
    let nodes = [
        db.insert(0u8, Declared)?,
        db.insert(1u8, Observed)?,
        db.insert(2u8, Derived)?,
        db.insert(3u8, Realized)?,
        db.insert(4u8, Declared)?,
    ];
    let [a, b, c, d, e] = nodes;
    for (x, y) in [(a, b), (b, c), (c, d)] {
        db.insert_relation("link", &pair(x, y), Declared)?;
    }
    assert_eq!(db.derive()?, 3);
    let outer = db.find_equivalent("link", &pair(a, d))?.unwrap();
    assert!(
        db.lineage_of(outer)
            .unwrap()
            .inputs()
            .iter()
            .any(|i| db.provenance_of(*i) == Some(Derived))
    );
    let before = db.revision();
    let deleted = db.transaction(|tx| {
        let edge = tx.insert_relation("link", &pair(d, e), Observed)?;
        assert_eq!(tx.derive()?, 3);
        Ok(edge.object_id())
    })?;
    assert_eq!(db.revision().as_u64(), before.as_u64() + 1);
    let product = db.find_equivalent("link", &pair(c, e))?.unwrap();
    let history = db.lineage_of(product).unwrap();
    assert_eq!(history.produced_at(), db.revision());
    assert!(history.inputs().contains(&deleted));
    db.remove(deleted)?;

    let s = db.create_scope([a, b, blob], Declared)?.object_id();
    let t = db.create_scope([b, s], Observed)?.object_id();
    db.add_member(s, s)?;
    db.add_member(s, t)?;
    let row = [
        ("other", outer),
        ("scope", t),
        ("any", b),
        ("typed", e),
        ("link", product),
        ("typed", a),
    ];
    let hub = db.insert_relation("hub", &row, Realized)?.object_id();
    let burned = db.begin_transaction().insert(99u8, Declared)?;

    let bytes = db.export(&reg)?;
    for end in 0..bytes.len() {
        assert!(
            BoundStore::recover(&bytes[..end], &id, &reg).is_err(),
            "accepted prefix {end}"
        );
    }
    let restored = BoundStore::recover(&bytes, &id, &reg)?;
    assert_eq!(restored.export(&reg)?, bytes);
    let fork = StoreId::new("fork")?;
    let imported = BoundStore::import_as(&bytes, fork.clone(), &reg)?;
    let cloned = db.clone_as(fork.clone(), &reg)?;
    for (mut copy, expected) in [(restored, &id), (imported, &fork), (cloned, &fork)] {
        assert_eq!(copy.store_id(), expected);
        assert_eq!(copy.revision(), db.revision());
        assert_eq!(copy.next_id_raw(), db.next_id_raw());
        assert_eq!(copy.get::<Vec<u8>>(blob)?, &payload);
        assert_eq!(copy.object_ids(), db.object_ids());
        for id in db.object_ids() {
            assert_eq!(copy.object_meta(id), db.object_meta(id));
            assert_eq!(copy.lineage_of(id), db.lineage_of(id));
            if db.kind_of(id) == Some(ObjectKind::Relation) {
                assert_eq!(copy.relation_record(id)?, db.relation_record(id)?);
                assert!(copy.bindings_of(id)?.eq(db.bindings_of(id)?));
            }
        }
        assert!(copy.schemas().eq(db.schemas()));
        for key in db.schemas() {
            let (lhs, rhs) = (db.schema(key).unwrap(), copy.schema(key).unwrap());
            assert!(copy.relations_of(key)?.eq(db.relations_of(key)?));
            for id in db.object_ids() {
                assert!(
                    copy.involving_any(key, &[id])?
                        .eq(db.involving_any(key, &[id])?)
                );
            }
            assert_eq!(lhs.algebra(), rhs.algebra());
            assert_eq!(lhs.key(), rhs.key());
            assert_eq!(lhs.roles().len(), rhs.roles().len());
            for (l, r) in lhs.roles().iter().zip(rhs.roles()) {
                assert_eq!(l.name(), r.name());
                assert_eq!(l.multiplicity(), r.multiplicity());
                match (l.target(), r.target()) {
                    (Data(a), Data(b)) => assert_eq!(a, b),
                    (RelationOf(a), RelationOf(b)) => assert_eq!(a, b),
                    (Any, Any) | (AnyScope, AnyScope) | (AnyRelation, AnyRelation) => {}
                    pair => panic!("role target changed: {pair:?}"),
                }
            }
        }
        assert!(copy.objects_of_type("n").eq(nodes.iter().copied()));
        for (value, &node) in nodes.iter().enumerate() {
            assert_eq!(*copy.get::<u8>(node)?, value as u8);
        }
        for scope in [s, t] {
            assert!(copy.members(scope)?.eq(db.members(scope)?));
            assert_eq!(copy.reachable(scope)?, db.reachable(scope)?);
        }
        assert!(copy.bindings_of(hub)?.eq(row));
        assert_eq!(copy.provenance_of(hub), Some(Realized));
        assert_eq!(
            copy.bindings_of(deleted).err(),
            Some(MerosError::NotFound(deleted))
        );
        assert_eq!(copy.derive()?, 0);
        assert_eq!(copy.revision(), db.revision());
        assert_eq!(
            copy.resolve(&ObjectRef::new(expected.clone(), product))?,
            product
        );
        let next = copy.insert(9u8, Declared)?;
        assert_eq!(next.as_raw(), burned.as_raw() + 1);
        assert!(!copy.exists(burned) && !db.exists(next));
    }
    Ok(())
}

#[test]
fn namespaces_reject_wrong_sources_and_dangling_references() -> Result {
    assert_eq!(StoreId::new(""), Err(CodecError::EmptyStoreId));
    let (a, b) = (StoreId::new("a")?, StoreId::new("b")?);
    let reg = CodecRegistry::new();
    // Local fields remain exact, even when the namespace is hidden in Display.
    for error in [
        CodecError::SameStoreId(a.clone()),
        CodecError::StoreIdMismatch {
            expected: a.clone(),
            actual: b.clone(),
        },
        CodecError::ForeignReference {
            expected: a.clone(),
            actual: b.clone(),
        },
    ] {
        let text = error.to_string();
        assert!(!text.contains(&format!("{a:?}")) && !text.contains(&format!("{b:?}")));
    }
    assert_eq!(a.as_bytes(), b"a");
    let mut db = BoundStore::new(a.clone());
    let scope = db.create_scope([], Declared)?.object_id();
    let bytes = db.export(&reg)?;
    assert_eq!(
        BoundStore::recover(&bytes, &b, &reg).unwrap_err(),
        CodecError::StoreIdMismatch {
            expected: b.clone(),
            actual: a.clone()
        }
    );
    for result in [
        db.clone_as(a.clone(), &reg),
        BoundStore::import_as(&bytes, a.clone(), &reg),
    ] {
        assert_eq!(result.unwrap_err(), CodecError::SameStoreId(a.clone()));
    }
    let local = ObjectRef::new(a.clone(), scope);
    let foreign = ObjectRef::new(b.clone(), scope);
    assert_ne!(local, foreign);
    assert_eq!(local.store_id(), &a);
    assert_eq!(local.object_id(), scope);
    assert_eq!(db.resolve(&local)?, scope);
    assert_eq!(
        db.resolve(&foreign),
        Err(CodecError::ForeignReference {
            expected: a,
            actual: b
        })
    );
    db.remove(scope)?;
    assert_eq!(
        db.resolve(&local),
        Err(CodecError::UnknownReferencedObject(scope))
    );
    Ok(())
}

#[test]
fn bindings_are_required_even_when_unused_and_payload_errors_are_exact() -> Result {
    let mut db = BoundStore::new(StoreId::new("types")?);
    db.register_type::<u8>("n")?;
    db.register_type::<String>("unused")?;
    db.insert(7u8, Observed)?;
    let complete = |mut reg: CodecRegistry| -> Result<CodecRegistry> {
        reg.register_type_key::<String>("unused")?;
        Ok(reg)
    };
    let bytes = db.export(&complete(registry(1)?)?)?;
    let mut keys = CodecRegistry::new();
    keys.register_type_key::<u8>("n")?;
    for (reg, err) in [
        (
            registry(1)?,
            CodecError::MissingTypeBinding("unused".into()),
        ),
        (complete(keys)?, CodecError::MissingPayloadCodec("n".into())),
    ] {
        assert_eq!(db.export(&reg).unwrap_err(), err);
        assert_eq!(
            BoundStore::recover(&bytes, db.store_id(), &reg).unwrap_err(),
            err
        );
    }
    let decode_error =
        |reg: &CodecRegistry| BoundStore::recover(&bytes, db.store_id(), reg).unwrap_err();
    assert_eq!(
        decode_error(&complete(registry(2)?)?),
        CodecError::UnsupportedPayloadVersion {
            type_key: "n".into(),
            version: 1
        }
    );
    let mut broken = complete(CodecRegistry::new())?;
    broken.register_payload_codec::<u8, _, _>(
        "n",
        1,
        |_| Ok(vec![]),
        |_| Err(CodecError::Payload("fault".into())),
    )?;
    let err = decode_error(&broken);
    assert_eq!(err, CodecError::Payload("fault".into()));
    assert!(!err.to_string().contains("fault"));
    Ok(())
}

#[test]
fn export_requires_settled_static_data() -> Result {
    let reg = CodecRegistry::new();
    let mut db = BoundStore::new(StoreId::new("guard")?);
    let dynamic = db.create_dynamic_scope(|_, _| true).object_id();
    assert_eq!(
        db.export(&reg),
        Err(CodecError::DynamicScopeNotPersistable(dynamic))
    );
    let mut tx = db.begin_transaction();
    tx.create_scope([], Declared)?;
    std::mem::forget(tx);
    assert_eq!(db.export(&reg), Err(CodecError::TransactionActive));
    Ok(())
}

#[test]
fn recovery_exposes_the_typed_semantic_cause() -> Result {
    use std::error::Error;
    let id = StoreId::new("test")?;
    let mut db = BoundStore::new(id.clone());
    let codecs = CodecRegistry::new();
    let a = db.create_scope([], Declared)?.object_id();
    let b = db.create_scope([], Declared)?.object_id();
    db.register_schema("edge", ["left", "next"].map(|r| (r, Any, ExactlyOne)))?;
    db.insert_relation("edge", &[("left", a), ("next", b)], Declared)?;
    let mut bytes = db.export(&codecs)?;
    // Redirect only the last binding, preserving the schema and both live targets.
    let offset = bytes.windows(4).rposition(|v| v == b"next").unwrap();
    bytes[offset..offset + 4].copy_from_slice(b"left");
    let error = BoundStore::recover(&bytes, &id, &codecs).unwrap_err();
    let cause = MerosError::MultiplicityViolation {
        schema: "edge".into(),
        role: "left".into(),
        expected: ExactlyOne,
        actual: 2,
    };
    assert_eq!(
        error.source().and_then(|s| s.downcast_ref::<MerosError>()),
        Some(&cause)
    );
    assert_eq!(error, CodecError::Semantic(cause));
    assert!(CodecError::Truncated.source().is_none());
    Ok(())
}
