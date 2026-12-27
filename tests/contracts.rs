//! Public invariants across object kinds, roles, instance identity and query views.
use libmeros::{
    ActualType, AlgebraicAnnotation, AnnotationReason, MerosError as Error,
    Multiplicity::*,
    ObjectId as Id,
    Provenance::{Declared, Observed},
    RoleJoinExt,
    RoleTarget::*,
    Store,
    composition::{IndexedQuery, ObjectRead, QueryEngine, SchemaId},
};

fn ghost() -> Id {
    Id::from_raw(9999).unwrap()
}

#[test]
fn registration_is_atomic_and_observable() -> Result<(), Error> {
    let mut db = Store::new();
    assert_eq!(db.revision().as_u64(), 0);
    assert_eq!(db.register_type::<u8>(""), Err(Error::EmptyKey("type key")));
    let roles = [("r", Any, ExactlyOne)];
    assert_eq!(
        db.register_schema("", roles.clone()),
        Err(Error::EmptyKey("schema key"))
    );
    assert_eq!(
        db.register_schema("s", []),
        Err(Error::EmptySchema("s".into()))
    );
    assert_eq!(
        db.register_schema("s", [("", Any, ExactlyOne)]),
        Err(Error::EmptyKey("role name"))
    );
    assert_eq!(
        db.register_schema("s", [("r", RelationOf(SchemaId::new("x")), ExactlyOne)]),
        Err(Error::SchemaNotFound("x".into()))
    );
    assert!(db.schemas().next().is_none());
    assert_eq!(db.revision().as_u64(), 0);
    db.register_type::<u8>("byte")?;
    db.register_schema("x", roles.clone())?;
    let key = db.register_schema(
        "s",
        [
            ("z", Data("byte".into()), ExactlyOne),
            ("a", Any, AtMostOne),
        ],
    )?;
    assert_eq!(key.as_str(), "s");
    assert_eq!(
        db.register_schema("s", roles),
        Err(Error::SchemaExists("s".into()))
    );
    assert!(db.schemas().eq(["s", "x"]));
    let schema = db.schema("s").unwrap();
    assert!(
        schema
            .roles()
            .iter()
            .map(|r| (r.name(), r.multiplicity()))
            .eq([("z", ExactlyOne), ("a", AtMostOne)])
    );
    assert_eq!(db.revision().as_u64(), 3);
    Ok(())
}

#[test]
fn payload_error_priority_and_identity() -> Result<(), Error> {
    let mut db = Store::new();
    db.register_type::<u8>("byte")?;
    db.register_type::<i8>("signed")?;
    let x = db.insert(5u8, Declared)?;
    let y = db.insert(5u8, Declared)?;
    assert_ne!(x, y);
    let group = db.create_scope([x, y, x], Declared)?.object_id();
    let rev = db.revision();
    assert_eq!(
        db.update_payload(ghost(), (), Observed),
        Err(Error::NotFound(ghost()))
    );
    assert_eq!(
        db.update_payload(group, (), Observed),
        Err(Error::NotADataObject(group))
    );
    assert_eq!(
        db.update_payload(x, (), Observed),
        Err(Error::UnregisteredType("()".into()))
    );
    assert_eq!(
        db.update_payload(x, -1i8, Observed),
        Err(Error::TypeMismatch {
            object: x,
            role: None,
            expected: Data("signed".into()),
            actual: ActualType::Data(Some("byte".into()))
        })
    );
    assert_eq!(db.get::<u8>(ghost()), Err(Error::NotFound(ghost())));
    assert_eq!(db.get::<u8>(group), Err(Error::NotADataObject(group)));
    assert_eq!(db.get::<u8>(x), Ok(&5));
    assert_eq!(db.revision(), rev);
    assert!(db.as_scope(x).is_none() && db.as_relation(group).is_none());
    assert_eq!(db.as_scope(group).unwrap().object_id(), group);
    db.update_payload(x, 7u8, Observed)?;
    assert_eq!(db.revision(), rev.after_one_advance());
    assert!(db.members(group)?.eq([x, y]));
    assert_eq!((*db.get::<u8>(x)?, *db.get::<u8>(y)?), (7, 5));
    Ok(())
}

#[test]
fn role_domains_cover_data_groups_and_specific_instances() -> Result<(), Error> {
    let mut db = Store::new();
    db.register_type::<u8>("byte")?;
    db.register_type::<bool>("flag")?;
    let x = db.insert(7u8, Declared)?;
    let y = db.insert(false, Declared)?;
    let g = db.create_scope([x, y], Declared)?.object_id();
    let mut make = |name| -> Result<_, Error> {
        let schema = db.register_schema(name, [("r", Any, ExactlyOne)])?;
        let id = db.insert_relation(name, &[("r", x)], Observed)?.object_id();
        Ok((schema, id))
    };
    let (schema, r) = make("first")?;
    let (_, s) = make("second")?;
    // The participant and the referring instance may share a schema.
    let mut child = r;
    for _ in 0..3 {
        let row = [("r", child)];
        let parent = db.insert_relation("first", &row, Declared)?.object_id();
        assert!(db.involving("first", child)?.eq([parent]));
        assert!(db.involving_role("first", "r", child)?.eq([parent]));
        assert_eq!(db.find_equivalent("first", &row)?, Some(parent));
        child = parent;
    }
    assert!(db.involving("first", child)?.next().is_none());
    for id in [x, y, g, r, s, ghost()] {
        assert_eq!(db.is_relation(id), id == r || id == s);
        assert_eq!(db.is_scope(id), id == g);
    }
    let actual = [
        ActualType::Data(Some("byte".into())),
        ActualType::Data(Some("flag".into())),
        ActualType::Scope,
        ActualType::Relation(Some("first".into())),
        ActualType::Relation(Some("second".into())),
    ];
    // Truth table follows the object order below.
    for (name, target, allowed) in [
        ("all", Any, 0b11111),
        ("data", Data("byte".into()), 0b00001),
        ("group", AnyScope, 0b00100),
        ("link", AnyRelation, 0b11000),
        ("review", RelationOf(schema), 0b01000),
    ] {
        db.register_schema(name, [("arg", target.clone(), ExactlyOne)])?;
        for (i, obj) in [x, y, g, r, s].into_iter().enumerate() {
            let before = db.revision().as_u64();
            let result = db.insert_relation(name, &[("arg", obj)], Declared);
            let valid = allowed & (1 << i) != 0;
            if valid {
                let id = result?.object_id();
                assert_eq!(db.relation_schema(id), Some(name));
                assert_eq!(db.as_relation(id).unwrap().object_id(), id);
                assert!(db.involving_role(name, "arg", obj)?.eq([id]));
            } else {
                assert_eq!(
                    result,
                    Err(Error::TypeMismatch {
                        object: obj,
                        role: Some("arg".into()),
                        expected: target.clone(),
                        actual: actual[i].clone(),
                    })
                );
                assert!(db.involving(name, obj)?.next().is_none());
            }
            assert_eq!(db.revision().as_u64(), before + u64::from(valid));
        }
    }
    Ok(())
}

#[test]
fn binding_count_is_an_interval_and_repetition_is_not_a_second_value() -> Result<(), Error> {
    let mut db = Store::new();
    let ids = [0; 3].map(|_| db.create_scope([], Declared).unwrap().object_id());
    let bindings = ids.map(|id| ("item", id));
    for (schema, rule, range) in [
        ("one", ExactlyOne, 1..=1),
        ("opt", AtMostOne, 0..=1),
        ("many", OneOrMore, 1..=usize::MAX),
        ("any", ZeroOrMore, 0..=usize::MAX),
    ] {
        db.register_schema(schema, [("item", AnyScope, rule)])?;
        let rev = db.revision().as_u64();
        let mut accepted = 0;
        for count in 0..=3 {
            let row = &bindings[..count];
            let result = db.insert_relation(schema, row, Declared);
            if range.contains(&count) {
                let r = result?.object_id();
                accepted += 1;
                assert!(db.bindings_of(r)?.eq(row.iter().copied()));
                assert_eq!(db.find_equivalent(schema, row)?, Some(r));
            } else if count == 0 {
                assert_eq!(
                    result,
                    Err(Error::MissingRole {
                        schema: schema.into(),
                        role: "item".into()
                    })
                );
            } else {
                assert!(matches!(
                    result,
                    Err(Error::MultiplicityViolation {schema: key, role, expected, actual})
                        if key == schema && role == "item" && actual == count
                            && expected == rule
                ));
            }
        }
        let repeated = [bindings[0], bindings[0]];
        assert_eq!(
            db.insert_relation(schema, &repeated, Declared),
            Err(Error::DuplicateBinding {
                role: "item".into(),
                object: ids[0]
            })
        );
        assert_eq!(db.revision().as_u64(), rev + accepted);
        assert_eq!(db.relations_of(schema)?.count() as u64, accepted);
    }
    Ok(())
}

#[test]
fn multivalued_joins_preserve_input_instance_and_binding_order() -> Result<(), Error> {
    let mut db = Store::new();
    db.register_schema("r", [("a", Any, ZeroOrMore), ("b", Any, ZeroOrMore)])?;
    let [x, y, z] = [0; 3].map(|_| db.create_scope([], Declared).unwrap().object_id());
    let row = [("b", z), ("a", x), ("b", y), ("a", z)];
    let r = db.insert_relation("r", &row, Declared)?.object_id();
    let mut flipped = row;
    flipped.reverse();
    let s = db.insert_relation("r", &flipped, Observed)?.object_id();
    let binding = [("a", z), ("b", y), ("b", z), ("a", x), ("a", z)];
    assert!(db.equivalent_instances("r", &binding)?.eq([r, s]));
    // Multiplicity applies to stored bindings. Repeated query terms are idempotent.
    let swapped = [("a", y), ("a", z), ("b", x), ("b", z)];
    for (terms, expected) in [
        (&row[..], Some(r)),
        (&binding, Some(r)),
        (&row[..3], None),
        (&swapped, None),
    ] {
        assert_eq!(db.find_equivalent("r", terms)?, expected);
        assert_eq!(IndexedQuery.find_equivalent(&db, "r", terms)?, expected);
    }
    assert_eq!(IndexedQuery.involving_any(&db, "r", &[y, y, z])?, [r, s]);
    assert_eq!(IndexedQuery.involving(&db, "r", z)?, [r, s]);
    assert!(db.involving("r", z)?.eq([r, s]));
    assert!(db.involving_any("r", &[y, y, z])?.eq([r, s]));
    assert!(db.involving_any("r", &[])?.next().is_none());
    let left = [z, ghost(), x, z];
    let pairs = left.into_iter().role_join(&db, "r", "a", "b")?;
    let expected = [z, x, z]
        .into_iter()
        .flat_map(|a| [z, y, y, z].map(|b| (a, b)));
    assert!(pairs.eq(expected));
    let guard = db.create_scope([r], Declared)?.object_id();
    assert_eq!(
        db.remove(r),
        Err(Error::Referenced {
            object: r,
            blockers: vec![guard]
        })
    );
    db.remove(guard)?;
    db.remove(r)?;
    assert_eq!(db.find_equivalent("r", &binding)?, Some(s));
    assert!(db.involving_role("r", "b", z)?.eq([s]));
    db.remove(s)?;
    db.remove(z)?;
    Ok(())
}

#[test]
fn invalid_lookups_are_distinct_from_no_matches() -> Result<(), Error> {
    let mut db = Store::new();
    db.register_schema("r", [("a", Any, ExactlyOne)])?;
    let g = db.create_scope([], Declared)?.object_id();
    let absent = ghost();
    let schema = Error::SchemaNotFound("x".into());
    let role = Error::UnknownRole {
        schema: "r".into(),
        role: "bad".into(),
    };
    let missing = Error::NotFound(absent);
    for key in ["x", "r"] {
        let expected = if key == "x" {
            Err(schema.clone())
        } else {
            Ok(vec![])
        };
        assert_eq!(db.involving_any(key, &[]).map(Vec::from_iter), expected);
        assert_eq!(IndexedQuery.involving_any(&db, key, &[]), expected);
    }
    assert_eq!(db.relations_of("x").err(), Some(schema.clone()));
    assert_eq!(db.involving("x", absent).err(), Some(schema.clone()));
    assert_eq!(
        db.involving_role("x", "bad", absent).err(),
        Some(schema.clone())
    );
    assert_eq!(
        db.involving_role("r", "bad", absent).err(),
        Some(role.clone())
    );
    assert_eq!(
        db.involving_role("r", "a", absent).err(),
        Some(missing.clone())
    );
    assert_eq!(
        db.involving_any("r", &[g, absent]).err(),
        Some(missing.clone())
    );
    assert_eq!(db.bindings_of(g).err(), Some(Error::NotARelation(g)));
    assert_eq!(db.bindings_of(absent).err(), Some(missing.clone()));
    assert_eq!(
        [g].into_iter().role_join(&db, "r", "a", "bad").err(),
        Some(role.clone())
    );
    for (key, name, error) in [
        ("x", "bad", schema),
        ("r", "bad", role),
        ("r", "a", missing),
    ] {
        let row = [(name, absent)];
        assert_eq!(
            IndexedQuery.involving_role(&db, key, name, absent),
            Err(error.clone())
        );
        assert_eq!(
            IndexedQuery.find_equivalent(&db, key, &row),
            Err(error.clone())
        );
        assert_eq!(db.find_equivalent(key, &row), Err(error.clone()));
        assert_eq!(db.insert_relation(key, &row, Declared), Err(error));
    }
    assert_eq!(db.object_ids(), [g]);
    Ok(())
}

#[test]
fn annotation_validates_names_before_structure_and_never_overwrites() -> Result<(), Error> {
    let mut db = Store::new();
    let transitive = |a: &str, b: &str| AlgebraicAnnotation::Transitive {
        r_from: a.into(),
        r_to: b.into(),
    };
    let spec = transitive("a", "b");
    assert_eq!(
        db.declare_algebra("r", spec.clone()),
        Err(Error::SchemaNotFound("r".into()))
    );
    for (name, n) in [("one", 1), ("two", 2), ("three", 3)] {
        let all = ["a", "b", "c"].map(|role| (role, Any, ExactlyOne));
        db.register_schema(name, all.into_iter().take(n))?;
        assert!(db.schema(name).unwrap().algebra().is_none());
    }
    // Name checks precede structure and duplicate declarations.
    let reason = |db: &mut Store, name: &str, from: &str, to: &str| {
        let rev = db.revision();
        let err = db.declare_algebra(name, transitive(from, to)).unwrap_err();
        assert_eq!(db.revision(), rev);
        let Error::IncompatibleAnnotation {
            schema,
            r_from,
            r_to,
            reason,
        } = err
        else {
            panic!("{err:?}")
        };
        assert_eq!(
            (schema.as_str(), r_from.as_str(), r_to.as_str()),
            (name, from, to)
        );
        reason
    };
    let repeated = reason(&mut db, "two", "a", "a");
    let arity = reason(&mut db, "three", "a", "b");
    assert_eq!(reason(&mut db, "one", "a", "a"), repeated);
    db.declare_algebra("two", spec.clone())?;
    let rev = db.revision();
    let already = reason(&mut db, "two", "b", "a");
    assert_eq!(reason(&mut db, "two", "b", "b"), already);
    assert_eq!(already, AnnotationReason::AlreadyAnnotated);
    assert_eq!(repeated, AnnotationReason::RepeatedRole);
    assert_eq!(arity, AnnotationReason::RoleCount { actual: 3 });
    for name in ["one", "two", "three"] {
        for (from, missing) in [("a", "bad"), ("x", "x")] {
            assert_eq!(
                db.declare_algebra(name, transitive(from, "bad")),
                Err(Error::UnknownRole {
                    schema: name.into(),
                    role: missing.into()
                })
            );
        }
    }
    assert_eq!(db.revision(), rev);
    assert_eq!(db.schema("two").unwrap().algebra(), Some(&spec));
    Ok(())
}

#[test]
fn scope_checks_precede_member_checks_and_views_do_not_write() -> Result<(), Error> {
    let mut db = Store::new();
    db.register_type::<u8>("n")?;
    let x = db.insert(7u8, Declared)?;
    let left = db.create_scope([x], Declared)?.object_id();
    let right = db.create_scope([x], Declared)?.object_id();
    let top = db.create_scope([left, right], Declared)?.object_id();
    let before = db.revision();
    assert_eq!(db.reachable(top)?, [x, left, right].into());
    for (id, e) in [
        (x, Error::NotAScope(x)),
        (ghost(), Error::NotFound(ghost())),
    ] {
        assert_eq!(db.view(id).err(), Some(e.clone()));
        assert_eq!(db.members(id).err(), Some(e.clone()));
        assert_eq!(db.reachable(id), Err(e.clone()));
        assert_eq!(db.is_subset(id, top), Err(e.clone()));
        assert_eq!(db.same_members(top, id), Err(e.clone()));
        assert_eq!(db.add_member(id, ghost()), Err(e.clone()));
        assert_eq!(db.remove_member(id, ghost()), Err(e));
    }
    let missing = Error::NotFound(ghost());
    assert_eq!(db.add_member(top, ghost()), Err(missing.clone()));
    assert_eq!(db.remove_member(top, ghost()), Err(missing.clone()));
    assert_eq!(db.create_scope([x, ghost()], Observed), Err(missing));
    assert_eq!(db.revision(), before);
    assert_eq!(
        db.create_scope([], Declared)?.object_id().as_raw(),
        top.as_raw() + 1
    );
    Ok(())
}

#[test]
fn registration_is_bijective_and_a_rejected_key_remains_free() -> Result<(), Error> {
    let mut db = Store::new();
    db.register_type::<u8>("x")?;
    let rev = db.revision();
    db.register_type::<u8>("x")?;
    assert!(matches!(
        db.register_type::<bool>("x"),
        Err(Error::KeyConflict { .. })
    ));
    assert!(matches!(
        db.register_type::<u8>("y"),
        Err(Error::TypeConflict { .. })
    ));
    assert_eq!(db.revision(), rev);
    db.register_type::<bool>("y")?;
    let a = db.insert(1u8, Declared)?;
    let b = db.insert(true, Observed)?;
    assert_eq!((db.type_key(a), db.type_key(b)), (Some("x"), Some("y")));
    Ok(())
}
