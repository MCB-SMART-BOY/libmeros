# libmeros

**An embeddable Rust library for typed objects, sets and named relations.** One crate, zero dependencies, `no_std + alloc`.

把对象和关系放进自己的 Rust 程序。笔记 A 引用 B，只写一次就能从两端查询。A 再引用一次 B，会得到另一个关系编号，评审可以准确指向其中一次。

## 反查谁引用了这篇笔记

```sh
cargo add libmeros@0.1.0
```

```rust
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
```

`related` 的参数依次是起点、关系名、起点角色和要读的角色。每项结果保留关系编号和另一端的对象编号。不存在的起点或角色会报错，合法但没有匹配的查询返回空迭代器。示例里的字符串是静态字面量，读入的文本可以注册为 `String`。

## 按问题选择操作

下表中的 `cargo run --example` 命令在 [libmeros 源码仓库](https://github.com/MCB-SMART-BOY/libmeros) 根目录执行。

| 想做什么 | 从哪里开始 |
| --- | --- |
| 读取一条笔记或替换内容 | `Store::get`、`Store::update_payload`，保留原有对象编号 |
| 让一条评审指向某次引用 | `Store::register_schema` 配合 `RoleTarget::RelationOf`，用 `id.object_id()` 绑定实例，见 `cargo run --example review` |
| 只取关系编号或查看所有角色 | `Store::involving_role`、`Store::bindings_of` |
| 把笔记和引用放进同一集合 | `Store::create_scope`，直接成员用 `members`，递归可达用 `reachable` |
| 多次写入一起成功或一起撤销 | `Store::transaction`，运行 `cargo run --example transaction` 看失败和重试 |
| 保存内存快照 | 注册好类型和角色后用 `BoundStore::bind(store_id, db)` 绑定身份，配置 `CodecRegistry`。字节由应用保存 |
| 替换存储、查询、推导或编解码实现 | `composition` 模块。普通读写直接用 `Store` |

## 部署与边界

默认库只使用 Rust 的 `core` 和 `alloc`，没有构建脚本、文件访问、网络或后台线程。目标需支持指针宽度的原子操作，最终程序提供堆分配器。对象载荷要求 `'static + Send + Sync`。内存 Store 由单个写入者持有，进程退出会丢失未保存的数据。

编号只在各自 Store 内有意义。回滚不会回收已发出的编号，也不会撤销应用在闭包内做的外部操作。可选的 `fallible-writes` 只检查撤销日志和关系绑定的空间预留，堆耗尽仍可能终止程序。

## 与 Meros 的关系

本库从 [Meros 的计算实现](https://github.com/MCB-SMART-BOY/meros/tree/aaff1000278d35d94c75b1cf390378cd32d67a24/crates) 提取，保留原实现的[语义规范](https://github.com/MCB-SMART-BOY/meros/tree/aaff1000278d35d94c75b1cf390378cd32d67a24/specs)作为行为参照。源码注释中的 `specs/` 指向该版本。独立包自行版本化，0.x 期间公开接口可能变化。

只需关系计算时直接使用本库。需要双向链接简写、DAG、变更窗口或可选主机线程时，添加 [meros 0.4](https://crates.io/crates/meros/0.4.0)。它直接依赖本库。只要 Cargo 解析到同一来源、同一版本的 `libmeros`，就可以将现有 Store 传给 `meros::Links`，共享编号、错误和事务。

旧版 `meros 0.3` 的类型仍然独立。跨包传递对象前，请按[升级说明](https://github.com/MCB-SMART-BOY/meros/blob/v0.4.0/docs/releases/v0.4.md)同步调整依赖。不同 Store 中数值相同的编号仍可能指向不同的对象。

[API 文档](https://docs.rs/libmeros/0.1.0/libmeros/) · [源码与示例](https://github.com/MCB-SMART-BOY/libmeros) · MIT OR Apache-2.0
