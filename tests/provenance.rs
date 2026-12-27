use libmeros::{
    MerosError,
    Provenance::{self, *},
    Store,
    composition::RelationRead,
};

#[test]
fn wire_tags_and_all_explicit_writes_agree() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<u8>("n")?;
    db.register_data_relation("e", [("s", "n")])?;
    db.register_data_relation("p", [("s", "n"), ("t", "n")])?;
    let tags = [
        (Declared, "declared"),
        (Observed, "observed"),
        (Derived, "derived"),
        (Realized, "realized"),
    ];
    for byte in 0..=255u8 {
        let expected = byte.checked_sub(1).and_then(|i| tags.get(i as usize));
        let Some(&(tag, label)) = expected else {
            assert!(Provenance::from_tag(byte).is_err());
            continue;
        };
        assert_eq!(Provenance::from_tag(byte)?, tag);
        assert_eq!(tag.to_string(), label);
        let x = db.insert(byte, tag)?;
        let g = db.create_scope([x], tag)?.object_id();
        let h = db.view(g)?.materialize(&mut db, tag)?.object_id();
        let r = db.insert_relation("e", &[("s", x)], tag)?.object_id();
        db.remove_member(g, x)?;
        db.add_member(g, r)?;
        for id in [x, g, h] {
            assert_eq!(db.provenance_of(id), Some(tag));
        }
        let pair = [("t", x), ("s", x)];
        let p = db.insert_relation("p", &pair, tag)?.object_id();
        for (id, row) in [(r, &pair[1..]), (p, &pair[..])] {
            let (origin, bindings) = db.bindings_with_provenance(id)?;
            assert!(bindings.eq(row.iter().copied()));
            assert_eq!(origin, tag);
            assert_eq!(db.provenance_of(id), Some(tag));
            assert_eq!(db.relation_record(id)?.provenance, tag);
            assert!(db.lineage_of(id).is_none());
        }
        for (next, _) in tags {
            let mut tx = db.begin_transaction();
            tx.update_payload(x, 0u8, next)?;
            assert_eq!(tx.provenance_of(x), Some(next));
            drop(tx);
            assert_eq!(db.provenance_of(x), Some(tag));
            assert_eq!(db.get::<u8>(x), Ok(&byte));
        }
        db.remove(h)?;
        assert_eq!(db.provenance_of(h), None);
    }
    let direct = db.create_dynamic_scope(|_, _| false);
    let staged = db.transaction(|tx| tx.create_dynamic_scope(|_, _| true))?;
    for g in [direct, staged] {
        assert_eq!(db.provenance_of(g.object_id()), Some(Declared));
    }
    Ok(())
}
