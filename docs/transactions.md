# 事务结束后如何恢复工作

用 [`Store::transaction`](https://docs.rs/libmeros/0.2.0/libmeros/composition/struct.Store.html#method.transaction) 同时修改多条记录。事务内的查询和 `tx.snapshot()` 能看到本次写入。闭包返回 `Ok` 且提交成功后，其他读取才会看到整批变更。快照是借用的只读视图。需要跨进程恢复时，须单独导出字节。

以下两个程序可以独立运行。在已添加 `libmeros 0.2.0` 的示例项目中，每次用一个程序替换 `src/main.rs`，在项目根目录运行 `cargo +stable run --quiet`。它们只操作内存中的示例数据。

## 先判断哪一步失败

| 事件 | 数据与句柄 | 接下来怎么做 |
| --- | --- | --- |
| 只读查询失败 | 本次查询返回错误，事务仍可用。若用 `?` 把错误传出闭包，事务会回滚 | 检查对象、模式和角色，决定是否继续 |
| 任意一次事务写入失败 | 事务中止，此后的写入与 `commit()` 都返回首次写入错误。先前写入在回滚前仍可能从事务内读到 | 结束事务，修正输入后用新事务提交 |
| 对尚未失败的句柄调用 `rollback()` | 已写内容撤销，已发编号保留。句柄仍可写，事务仍处于活动状态 | 继续写入，或提交、释放句柄后再导出 |
| 释放尚未提交的句柄 | 撤销未提交修改，恢复原有对象、索引和修订号 | 在存储上重新获取视图 |

显式 `rollback()` 不清除已记录的首错。内存回滚也无法撤销文件写入、发信或远端请求。应用负责授权和外部提交。外部写入结果不明时，先核对接收方的记录，避免重复执行。

## 哪一种回滚后能继续写

先主动撤销一篇草稿，在同一个事务中写入定稿。然后把 `to` 拼成 `typo`，验证回滚只能撤销内容，无法把失败的事务变回可写状态。

```rust
use libmeros::{MerosError, Provenance::Declared, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;

    let mut tx = db.begin_transaction();
    let draft = tx.insert("草稿", Declared)?;
    tx.rollback();
    let a = tx.insert("缓存设计", Declared)?;
    tx.commit()?;
    assert!(!db.exists(draft));
    assert!(a > draft);

    let before = db.revision();
    let mut tx = db.begin_transaction();
    let b = tx.insert("压测记录", Declared)?;
    let first = tx.insert_relation("cites", &[("from", a), ("typo", b)], Declared)
        .expect_err("模式中没有 typo 角色");
    assert!(matches!(&first, MerosError::UnknownRole { role, .. } if role == "typo"));
    tx.rollback();
    assert_eq!(tx.insert("不能写入", Declared), Err(first.clone()));
    assert_eq!(tx.commit(), Err(first));
    assert!(!db.exists(b));
    assert_eq!(db.revision(), before);

    let (target, link) = db.transaction(|tx| {
        let target = tx.insert("压测记录", Declared)?;
        let link = tx.insert_relation("cites", &[("from", a), ("to", target)], Declared)?;
        Ok((target, link))
    })?;
    assert!(target > b);
    assert!(db.related(a, "cites", "from", "to")?.eq([(link, target)]));
    println!("定稿保留，修正后的引用已在新事务中提交");
    Ok(())
}
```

预期输出

```text
定稿保留，修正后的引用已在新事务中提交
```

这里故意在写入失败后调用 `commit()`，验证它返回首错并消耗句柄。应用通常用 `db.transaction(|tx| …)` 和 `?` 直接传出错误。即使闭包最后返回别的错误，第一次写入错误仍优先。如果失败的只是读取，在闭包内处理错误后仍可正常继续。

## 回滚后保存快照

一篇笔记已经提交，另一篇草稿随事务释放而撤销。创建并撤销草稿前后的修订号相同，但草稿的编号已经用过。只比较 `revision()` 会漏掉这一变化。

```rust
use libmeros::{BoundStore, CodecError, CodecRegistry, Provenance::Declared, StoreId};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = StoreId::new("notes")?;
    let mut db = BoundStore::new(id.clone());
    db.register_type::<String>("note")?;
    let mut registry = CodecRegistry::new();
    registry.register_payload_codec::<String, _, _>(
        "note", 1,
        |value| Ok(value.as_bytes().to_vec()),
        |bytes| String::from_utf8(bytes.to_vec()).map_err(|_| CodecError::InvalidUtf8),
    )?;
    let saved = db.insert(String::from("已提交"), Declared)?;
    let before = db.revision();
    let draft = {
        let mut tx = db.begin_transaction();
        tx.insert(String::from("草稿"), Declared)?
    };
    assert_eq!(db.revision(), before);

    let bytes = db.export(&registry)?;
    drop(db);
    let mut restored = BoundStore::recover(&bytes, &id, &registry)?;
    assert_eq!(restored.get::<String>(saved)?, "已提交");
    assert!(!restored.exists(draft));
    assert!(restored.insert(String::from("新笔记"), Declared)? > draft);
    Ok(())
}
```

程序成功时静默退出。最后三个断言分别检查已提交的笔记可读、草稿不存在、新编号高于已撤销的草稿编号。

## 选择恢复方式

- `export` 只生成字节。应用决定写到哪里、何时确认持久化成功。使用稳定的类型键和载荷版本。重新启动后要恢复相同的编解码注册。CSR v1 无法保存动态集合的谓词。
- 继续写入原库时，用 `recover` 核对预期的 `StoreId`。应用仍须确保快照可信且最新，避免旧副本重复分配编号。若需跨重启保留全部已发编号，回滚后也要保存最新快照。
- 从旧快照另开分支时，用 `import_as` 指定新 `StoreId`。跨库引用应携带 `ObjectRef`，读取时用 `resolve` 核对命名空间和对象是否仍存在。
