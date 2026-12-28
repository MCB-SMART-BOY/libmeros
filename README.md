<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/MCB-SMART-BOY/libmeros/v0.2.0/assets/brand/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/MCB-SMART-BOY/libmeros/v0.2.0/assets/brand/logo-light.svg">
    <img src="https://raw.githubusercontent.com/MCB-SMART-BOY/libmeros/v0.2.0/assets/brand/logo-light.svg" alt="libmeros" width="314">
  </picture>
</h1>

**libmeros 是可独立嵌入 Rust 程序的内存关系库。** 《缓存设计》两次引用《压测记录》，怎样只给第二次引用写评语？只存一对笔记编号会丢掉这一区别。libmeros 给每次引用分配独立编号，评语可以直接指向一次引用。

- **只需要对象、具名角色、集合、事务和推导**，用 `libmeros` 即可。库使用 `no_std + alloc`，无第三方依赖，目标须支持指针宽度的原子操作，程序须提供堆分配器。
- **需要双向链接简写、有向无环图（DAG）检查或多线程运行时**，可用 [Meros](https://github.com/MCB-SMART-BOY/meros/blob/v0.5.0/docs/guides/library-choice.md)。运行时需显式启用 `runtime`，并且需要 `std`。应用和 `meros` 依赖同一来源、同一版本的 `libmeros` 时，可以[共用同一个 Store](docs/README.md#让-meros-读取已有引用)。
- **需要持久化或访问控制**，应用负责鉴权、保存快照及确认外部写入。`Store` 写入需要独占访问，库不读写文件、不联网、不启动后台服务。

[0.2.0 安装包](https://crates.io/crates/libmeros/0.2.0) · [API 参考](https://docs.rs/libmeros/0.2.0/libmeros/) · [使用指南](docs/README.md) · [从 0.1 迁移](docs/migration.md) · [变更记录](CHANGELOG.md)

## 只给第二次引用写评语

安装 [Rust stable](https://rustup.rs/) 后，在空目录中运行以下命令。首次下载依赖需要连接 crates.io。

```sh
cargo +stable new --bin --vcs none cite-demo
cd cite-demo
cargo +stable add libmeros@=0.2.0
```

你现在位于 `cite-demo`，用下面的代码替换 `src/main.rs`。`cites` 把一篇笔记连到另一篇笔记。`review` 的 `citation` 角色只接收一次 `cites` 引用，`comment` 角色接收一条评语。

```rust
use libmeros::{MerosError, Multiplicity::ExactlyOne, Provenance::Declared, RoleTarget, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("note")?;
    let cites = db.register_data_relation("cites", [("from", "note"), ("to", "note")])?;
    db.register_schema("review", [
        ("citation", RoleTarget::RelationOf(cites), ExactlyOne),
        ("comment", RoleTarget::Data("note".into()), ExactlyOne),
    ])?;

    let a = db.insert("缓存设计", Declared)?;
    let b = db.insert("压测记录", Declared)?;
    let roles = [("from", a), ("to", b)];
    let first = db.insert_relation("cites", &roles, Declared)?;
    let second = db.insert_relation("cites", &roles, Declared)?;
    assert_ne!(first, second);
    assert!(db.related(b, "cites", "to", "from")?.eq([(first, a), (second, a)]));

    let text = db.insert("请核对单位", Declared)?;
    let review = db.insert_relation(
        "review", &[("citation", second.object_id()), ("comment", text)], Declared,
    )?;
    let count = db.related(first.object_id(), "review", "citation", "comment")?.count();
    let mut comments = db.related(second.object_id(), "review", "citation", "comment")?;
    let (id, note) = comments.next().expect("第二次引用应有评语");
    assert_eq!(count, 0);
    assert_eq!((id, note), (review, text));
    assert_eq!(comments.count(), 0); // 第二次引用也没有其他评语
    println!("第一次引用有 {count} 条评语");
    println!("第二次引用的评语是「{}」", db.get::<&str>(note)?);
    Ok(())
}
```

在刚才进入的 `cite-demo` 目录运行程序。

```sh
cargo +stable run --quiet
```

预期输出

```text
第一次引用有 0 条评语
第二次引用的评语是「请核对单位」
```

`related(b, "cites", "to", "from")` 从被引用的笔记反查来源。两次结果的来源都是 `a`，引用编号却不同。`second.object_id()` 让第二次引用本身成为评审对象。测试这一点时，可以把写入评语那行的 `second` 换成 `first`，程序会在读取第二次评语时失败。改回 `second` 后重新运行即可。

## 继续使用

- [给引用分组、正查和反查](docs/README.md) · 用上面的数据试试嵌套集合，了解关系和集合各自适合表达什么。
- [同时修改多条记录](docs/transactions.md) · 分清主动回滚与写入失败，避免从快照恢复后重用已发出的编号。
- [推导间接依赖](docs/derivation.md) · 检查一条新关系由哪两条输入产生，了解删除输入后的行为。
- [处理写入和恢复错误](docs/migration.md) · 按错误变体和字段处理，查看 0.2 的破坏性改动。
- [从源码运行测试](CONTRIBUTING.md) · 查看[评审](examples/review.rs)和[事务](examples/transaction.rs)示例，运行跨进程回放和裸机构建。

许可协议为 [MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE)，任选其一。
