# 从 0.1 迁移到 0.2

在应用的 `Cargo.toml` 中将依赖改成 `libmeros = "0.2.0"`，在项目根目录运行 `cargo +stable check --all-targets` 检查匹配分支和自定义后端。有效的 CSR v1 快照无需转换。若旧快照中的推导依据无效，恢复时仍可能被拒绝。请保留原始字节，先检查来源和输入关系。

## 用字段判断失败原因

模式定义了每个角色可以绑定什么、需要绑定几个对象。例如一条引用必须有一个目标，漏写目标会得到 `MissingRole`。绑定两个不同的目标会得到 `MultiplicityViolation`，可以直接检查角色、预期基数和实际个数。

在已添加 `libmeros 0.2.0` 的示例项目中，用以下程序替换 `src/main.rs`，在项目根目录运行 `cargo +stable run --quiet`。

```rust
use libmeros::{MerosError, Multiplicity, Provenance::Declared, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;
    let note = db.insert("设计", Declared)?;
    let a = db.insert("测量 A", Declared)?;
    let b = db.insert("测量 B", Declared)?;
    assert!(matches!(
        db.insert_relation("cites", &[("from", note)], Declared),
        Err(MerosError::MissingRole { role, .. }) if role == "to"
    ));
    let result = db.insert_relation(
        "cites", &[("from", note), ("to", a), ("to", b)], Declared,
    );
    assert!(matches!(
        result,
        Err(MerosError::MultiplicityViolation {
            role, expected: Multiplicity::ExactlyOne, actual: 2, ..
        }) if role == "to"
    ));
    assert_eq!(db.relations_of("cites")?.count(), 0);
    let link = db.insert_relation("cites", &[("from", note), ("to", a)], Declared)?;
    assert!(db.related(note, "cites", "from", "to")?.eq([(link, a)]));
    println!("已修正引用目标为“{}”", db.get::<&str>(a)?);
    Ok(())
}
```

预期输出

```text
已修正引用目标为“测量 A”
```

这里直接调用 `Store`，前两次失败都没有写入引用。若在事务中遇到同样的写入错误，请结束失败事务，再用新事务写入修正值。主动回滚不会清除内置事务的首错。

## 改写匹配分支

| 原匹配位置 | 0.2 中的字段 |
| --- | --- |
| `MultiplicityViolation.expected` | `Multiplicity`，`actual` 仍为数量 |
| `IncompatibleAnnotation.reason` | `AnnotationReason` 区分已有注解、重复角色和角色数不符 |
| `TypeMismatch` | `expected: RoleTarget` 和 `actual: ActualType`。数据或关系的实际键可能为 `None` |
| `InvalidDerivationPlan` | `stage: DerivationStage`、`product_index: Option<usize>`、`reason: DerivationReason` |

`MerosError`、`DerivationReason` 和 `CodecError` 都允许新增变体。完整匹配时保留兜底分支。`IndexedQuery::involving_any` 即使收到空对象列表也会校验模式。未知模式返回 `SchemaNotFound`，合法空查询返回空结果。

## 定位推导失败

| 阶段 | 要检查的内容 | 对写入的影响 |
| --- | --- | --- |
| `Plan` | 触发输入重复、引用自身或后续产物、跨模式引用 | 构造计划时拒绝，尚未写入 |
| `Closure` | 显式引擎返回的计划有重复产物、角色方向或端点不符、模式乱序、漏边 | 在开启写事务前拒绝，尚未发号 |
| `Write` | 写入时规则、输入个数、绑定或路径依据无效 | 事务中止，提交会回滚。失败产物没有获得编号，先前发出的编号仍保留 |

`Some(i)` 指向从 0 开始的产物序号。`ForwardReference { index }` 中的 `index` 是它引用的序号。`MissingEdge { schema, endpoints }` 表示漏项，序号为 `None`。直接写入没有计划序号，也使用 `None`。常规关系校验优先，`UnknownRole` 等错误仍保留原变体。

## 更换存储后端

实现 [`TransactionWrite`](https://docs.rs/libmeros/0.2.0/libmeros/composition/trait.TransactionWrite.html) 时将原来的 `insert_derived_relation` 改为 `insert_derived_relation_at`，在 `inputs: BTreeSet<ObjectId>` 之后增加 `product_index: Option<usize>`。默认的直接写入方法传入 `None`，`apply_derivation_plan` 按顺序传入 `Some(i)`。先校验，再发号。失败时在记录事务首错前带上位置，使后续写入、`check_write` 和提交保留同一个错误。

## 处理恢复错误

`CodecError::Semantic` 通过 `core::error::Error::source` 返回原始 `MerosError`，可用 `downcast_ref::<MerosError>()` 取回。`CodecError::Payload` 保留宿主消息，但默认显示隐藏消息和 `StoreId` 的原始字节。`Debug`、其他错误的显示和结构化字段仍可能含私有键或编号。向其他用户或服务返回信息时，按权限选择字段。不要用显示文字决定业务分支。
