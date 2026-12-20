use libmeros::{MerosError, Multiplicity, ObjectId, Provenance::Declared, RoleTarget, Store};

#[test]
fn parallel_citations_have_distinct_identities_in_both_directions() -> Result<(), MerosError> {
    let mut notes = Store::new();
    notes.register_type::<&str>("note")?;
    notes.register_data_relation("cites", [("from", "note"), ("to", "note")])?;
    let a = notes.insert("design", Declared)?;
    let b = notes.insert("results", Declared)?;
    let roles = [("from", a), ("to", b)];
    let first = notes.insert_relation("cites", &roles, Declared)?;
    let second = notes.insert_relation("cites", &roles, Declared)?;
    assert_ne!(first, second);
    assert!(
        notes
            .related(b, "cites", "to", "from")?
            .eq([(first, a), (second, a)])
    );
    assert!(
        notes
            .related(a, "cites", "from", "to")?
            .eq([(first, b), (second, b)])
    );
    assert_eq!(notes.related(b, "cites", "from", "to")?.count(), 0);
    assert!(matches!(
        notes.related(b, "cites", "from", "typo"),
        Err(MerosError::UnknownRole { .. })
    ));
    assert!(matches!(
        notes.related(b, "cites", "typo", "from"),
        Err(MerosError::UnknownRole { .. })
    ));
    let absent = ObjectId::from_raw(999).unwrap();
    assert!(
        matches!(notes.related(absent, "cites", "from", "to"), Err(MerosError::NotFound(id)) if id == absent)
    );
    Ok(())
}

#[test]
fn shorthand_uses_the_same_validation_and_rolls_back_on_bad_data() -> Result<(), MerosError> {
    let mut s = Store::new();
    s.register_type::<u8>("task")?;
    s.register_type::<&str>("person")?;
    let before = s.revision();
    assert!(matches!(
        s.register_data_relation("owns", [("item", "task"), ("item", "person")]),
        Err(MerosError::DuplicateRole { .. })
    ));
    assert!(matches!(
        s.register_data_relation("owns", [("item", "task"), ("owner", "other")]),
        Err(MerosError::UnregisteredTypeKey(_))
    ));
    assert_eq!(s.revision(), before);
    s.register_data_relation("owns", [("item", "task"), ("owner", "person")])?;
    let task = s.insert(1u8, Declared)?;
    let before = s.revision();
    let result = s.transaction(|tx| {
        let other = tx.insert(2u8, Declared)?;
        tx.insert_relation("owns", &[("item", task), ("owner", other)], Declared)
    });
    assert!(result.is_err());
    assert_eq!(s.revision(), before);
    assert!(s.objects_of_type("task").eq([task]));
    let owner = s.insert("Lin", Declared)?;
    let id = s.insert_relation("owns", &[("item", task), ("owner", owner)], Declared)?;
    assert!(s.related(task, "owns", "item", "owner")?.eq([(id, owner)]));
    Ok(())
}

#[test]
fn optional_and_repeated_outputs_follow_binding_order() -> Result<(), MerosError> {
    let mut s = Store::new();
    s.register_type::<u8>("n")?;
    s.register_schema(
        "group",
        [
            ("owner", RoleTarget::Any, Multiplicity::ExactlyOne),
            ("member", RoleTarget::Any, Multiplicity::ZeroOrMore),
        ],
    )?;
    let a = s.insert(1u8, Declared)?;
    let b = s.insert(2u8, Declared)?;
    let c = s.insert(3u8, Declared)?;
    s.insert_relation("group", &[("owner", a)], Declared)?;
    let id = s.insert_relation(
        "group",
        &[("member", c), ("owner", a), ("member", b)],
        Declared,
    )?;
    assert!(
        s.related(a, "group", "owner", "member")?
            .eq([(id, c), (id, b)])
    );
    Ok(())
}
