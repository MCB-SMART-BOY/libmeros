//! Round-trip a file through a fresh process with an independent type registry.
use libmeros::composition::{
    AlgebraicAnnotation, BoundStore, CodecError, CodecRegistry, CsrCodec, DeriveExt,
    Multiplicity::ExactlyOne, ObjectRef, Provenance::*, RoleTarget::Any, Store, StoreId,
};
use std::{env, fs, process::Command};

#[test]
fn new_process_codec_recovery_round_trip() -> Result<(), Box<dyn std::error::Error>> {
    const CHILD: &str = "MEROS_CODEC_FILE_CHILD";
    let id = StoreId::new("file-store-v1")?;
    let mut reg = CodecRegistry::new();
    reg.register_payload_codec::<String, _, _>(
        "name",
        1,
        |s| Ok(s.as_bytes().to_vec()),
        |b| String::from_utf8(b.to_vec()).map_err(|_| CodecError::Payload("utf8".into())),
    )?;
    let names = |db: &BoundStore| {
        db.objects_of_type("name")
            .map(|key| db.get::<String>(key).unwrap().clone())
            .collect::<Vec<_>>()
    };

    if let Some(path) = env::var_os(CHILD) {
        let bytes = fs::read(&path)?;
        let mut copy = BoundStore::recover(&bytes, &id, &reg)?;
        assert_eq!(copy.export(&reg)?, bytes);
        assert_eq!(names(&copy), ["alpha", "β", "gamma"]);
        let products: Vec<_> = copy
            .relations_of("link")?
            .filter(|i| copy.provenance_of(*i) == Some(Derived))
            .collect();
        assert_eq!(products.len(), 1);
        assert_eq!(copy.lineage_of(products[0]).unwrap().inputs().len(), 2);
        copy.insert("child".to_owned(), Declared)?;
        fs::write(path, copy.export(&reg)?)?;
        return Ok(());
    }

    let mut db = BoundStore::new(id.clone());
    db.register_type::<String>("name")?;
    db.register_schema("link", [("x", Any, ExactlyOne), ("y", Any, ExactlyOne)])?;
    db.declare_algebra(
        "link",
        AlgebraicAnnotation::Transitive {
            r_from: "x".into(),
            r_to: "y".into(),
        },
    )?;
    let mut nodes = Vec::new();
    for name in ["alpha", "β", "gamma"] {
        nodes.push(db.insert(name.to_owned(), Declared)?);
    }
    for pair in nodes.windows(2) {
        db.insert_relation("link", &[("x", pair[0]), ("y", pair[1])], Observed)?;
    }
    assert_eq!(db.derive()?, 1);
    let rev = db.revision();
    let burned = {
        let mut tx = db.begin_transaction();
        let obj = tx.create_scope([], Declared)?.object_id();
        let export = |s: &Store| CsrCodec.encode_store(&id, s, s.revision(), &reg);
        assert_eq!(export(&tx), Err(CodecError::TransactionActive));
        tx.rollback();
        assert!(!tx.exists(obj));
        // Explicit rollback still leaves the handle open.
        assert_eq!(export(&tx), Err(CodecError::TransactionActive));
        obj
    };
    let path = env::temp_dir().join(format!("meros-{}.csr", std::process::id()));
    let mut file = fs::File::create_new(&path)?;
    std::io::Write::write_all(&mut file, &db.export(&reg)?)?;
    drop(file);
    let child = Command::new(env::current_exe()?)
        .args(["--exact", "new_process_codec_recovery_round_trip"])
        .env(CHILD, &path)
        .output();
    let bytes = fs::read(&path);
    fs::remove_file(&path)?;
    let output = child?;
    assert!(output.status.success(), "{output:?}");
    let mut copy = BoundStore::recover(&bytes?, &id, &reg)?;
    assert_eq!(names(&copy), ["alpha", "β", "gamma", "child"]);
    assert_eq!(names(&db), ["alpha", "β", "gamma"]);
    assert_eq!(db.revision(), rev);
    assert_eq!(copy.revision().as_u64(), rev.as_u64() + 1);
    assert_eq!(
        copy.objects_of_type("name").last().unwrap().as_raw(),
        burned.as_raw() + 1
    );
    assert_eq!(
        copy.resolve(&ObjectRef::new(id, burned)),
        Err(CodecError::UnknownReferencedObject(burned))
    );
    assert_eq!(copy.derive()?, 0);
    Ok(())
}
