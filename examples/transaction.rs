//! Roll back an invalid citation, then commit a valid one in the same Store.
use libmeros::{MerosError, Provenance::Declared, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<String>("note")?;
    db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;
    let original = db.insert(String::from("original"), Declared)?;
    let before = db.revision();

    let result = db.transaction(|tx| {
        let draft = tx.insert(String::from("draft"), Declared)?;
        tx.insert_relation("cites", &[("from", draft), ("typo", original)], Declared)
    });
    assert!(matches!(result, Err(MerosError::UnknownRole { .. })));
    assert_eq!(db.revision(), before);
    assert!(db.objects_of_type("note").eq([original]));

    let (revision, link) = db.transaction(|tx| {
        let revision = tx.insert(String::from("revision"), Declared)?;
        let link =
            tx.insert_relation("cites", &[("from", revision), ("to", original)], Declared)?;
        Ok((revision, link))
    })?;
    assert!(
        db.related(original, "cites", "to", "from")?
            .eq([(link, revision)])
    );
    Ok(())
}
