//! Review just the second occurrence of a citation.
use libmeros::{MerosError, Multiplicity::ExactlyOne, Provenance::Declared, RoleTarget, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    let cites = db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;
    db.register_schema(
        "review",
        [
            ("citation", RoleTarget::RelationOf(cites), ExactlyOne),
            ("report", RoleTarget::Data("note".into()), ExactlyOne),
        ],
    )?;
    let a = db.insert("Design", Declared)?;
    let b = db.insert("Measurements", Declared)?;
    let report = db.insert("Check the units", Declared)?;
    let roles = [("from", a), ("to", b)];
    let first = db.insert_relation("cites", &roles, Declared)?;
    let second = db.insert_relation("cites", &roles, Declared)?;
    let review = db.insert_relation(
        "review",
        &[("citation", second.object_id()), ("report", report)],
        Declared,
    )?;
    assert!(
        db.related(b, "cites", "to", "from")?
            .eq([(first, a), (second, a)])
    );
    assert_eq!(
        db.related(first.object_id(), "review", "citation", "report")?
            .next(),
        None
    );
    assert!(
        db.related(second.object_id(), "review", "citation", "report")?
            .eq([(review, report)])
    );
    Ok(())
}
