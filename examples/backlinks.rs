use libmeros::{MerosError, Provenance::Declared, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;

    let a = db.insert("缓存设计", Declared)?;
    let b = db.insert("压测记录", Declared)?;
    let link = db.insert_relation("cites", &[("from", a), ("to", b)], Declared)?;

    let mut sources = db.related(b, "cites", "to", "from")?;
    let (id, source) = sources.next().expect("已有一条引用");
    assert_eq!((id, source), (link, a));
    assert!(sources.next().is_none());
    println!("{} 引用了 {}", db.get::<&str>(source)?, db.get::<&str>(b)?);
    assert!(db.related(a, "cites", "from", "to")?.eq([(link, b)]));
    Ok(())
}
