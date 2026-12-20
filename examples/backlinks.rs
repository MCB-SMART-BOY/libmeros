use libmeros::{MerosError, Provenance::Declared, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;

    let a = db.insert("缓存设计", Declared)?;
    let b = db.insert("压测记录", Declared)?;
    let id = db.insert_relation("cites", &[("from", a), ("to", b)], Declared)?;

    assert!(db.related(b, "cites", "to", "from")?.eq([(id, a)]));
    assert!(db.related(a, "cites", "from", "to")?.eq([(id, b)]));
    Ok(())
}
