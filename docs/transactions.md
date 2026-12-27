# 事务结束后如何恢复工作

用 `Store::transaction` 把多次修改包在同一个闭包里。事务内的查询和 `tx.snapshot()` 能看到本次写入。闭包返回 `Ok` 且提交成功后，其他读取才会看到整批变更。快照是借用的只读视图。需要跨进程恢复时，须单独导出字节。

## 先判断哪一步失败

| 事件 | 数据与句柄 | 接下来怎么做 |
| --- | --- | --- |
| 只读查询失败 | 本次查询返回错误，事务仍可用。若用 `?` 把错误传出闭包，事务会回滚 | 检查对象、模式和角色，决定是否继续 |
| 任意一次事务写入失败 | 事务中止，此后的写入与 `commit()` 都返回首次写入错误。先前写入在回滚前仍可能从事务内读到 | 结束事务，修正输入后用新事务提交 |
| 对尚未失败的句柄调用 `rollback()` | 已写内容撤销，已发编号保留。句柄仍可写，事务仍处于活动状态 | 继续写入，或提交、释放句柄后再导出 |
| 释放尚未提交的句柄 | 撤销未提交修改，恢复原有对象、索引和修订号 | 在存储上重新获取视图 |

显式 `rollback()` 不清除已记录的首错。内存回滚也无法撤销文件写入、发信或远端请求。应用负责授权和外部提交。外部写入结果不明时，先核对接收方的记录，避免重复执行。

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

## 选择恢复方式

- `export` 只生成字节。应用决定写到哪里、何时确认持久化成功。使用稳定的类型键和载荷版本。重新启动后要恢复相同的编解码注册。CSR v1 无法保存动态集合的谓词。
- 继续写入原库时，用 `recover` 核对预期的 `StoreId`。应用仍须确保快照可信且最新，避免旧副本重复分配编号。若需跨重启保留全部已发编号，回滚后也要保存最新快照。
- 从旧快照另开分支时，用 `import_as` 指定新 `StoreId`。跨库引用应携带 `ObjectRef`，读取时用 `resolve` 核对命名空间和对象是否仍存在。
