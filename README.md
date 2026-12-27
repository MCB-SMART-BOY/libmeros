<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/MCB-SMART-BOY/libmeros/v0.2.0/assets/brand/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/MCB-SMART-BOY/libmeros/v0.2.0/assets/brand/logo-light.svg">
    <img src="https://raw.githubusercontent.com/MCB-SMART-BOY/libmeros/v0.2.0/assets/brand/logo-light.svg" alt="libmeros" width="314">
  </picture>
</h1>
<!-- End of the repository header. Rustdoc starts with the text below. -->

**libmeros 是一个可独立使用的 Rust 内存关系库。** 它把值、集合和关系都当作有编号的对象。两篇笔记之间可以有多次引用，评审可以只指向其中一次。库只依赖 `core` 和 `alloc`，无需启动服务。

[安装包](https://crates.io/crates/libmeros/0.2.0) · [API 文档](https://docs.rs/libmeros/0.2.0/libmeros/) · [从 0.1 迁移](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.2.0/docs/migration.md) · [变更记录](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.2.0/CHANGELOG.md)

## 反查谁引用了这篇笔记

在现有 Rust 项目里运行 `cargo add libmeros@0.2.0`，或在 `Cargo.toml` 中加入依赖。

```toml
[dependencies]
libmeros = "0.2.0"
```

把这段代码保存为 `src/main.rs`，运行 `cargo run`。

```rust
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
```

输出为 `缓存设计 引用了 压测记录`。写入时用 `from` 和 `to` 标记两端。反查时从 `b` 的 `to` 角色出发，读出承担 `from` 角色的对象。正查时从 `a` 出发，依次传入 `from` 和 `to`。

`related` 的每一项都是一对编号，分别标识这次引用和另一端的笔记。合法查询没有匹配时返回空迭代器，拼错角色会得到 `MerosError::UnknownRole`。示例里用的是静态字符串。从文件读进来的文字可以注册为 `String`。

## 接下来要做什么

| 需求 | 用法 |
| --- | --- |
| 给第二次引用单独写评语 | 用 `link.object_id()` 绑定到 `RoleTarget::RelationOf` 角色。见[评审示例](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.2.0/examples/review.rs) |
| 组织嵌套集合 | `create_scope` 可以接收笔记和关系的对象编号。`contains_member` 检查直接成员，`reachable` 沿嵌套集合递归查询 |
| 同时修改笔记和引用 | 用 `transaction` 一起提交，失败时撤销。见[事务和快照恢复](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.2.0/docs/transactions.md) |
| 找出间接依赖并核对依据 | 给关系声明传递规则，显式调用 `derive`，用 `lineage_of` 查输入。见[推导指南](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.2.0/docs/derivation.md) |
| 定位写入失败或替换底层实现 | 按错误变体和字段处理。见[错误迁移指南](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.2.0/docs/migration.md)和[组件接口](https://docs.rs/libmeros/0.2.0/libmeros/composition/) |

## 嵌入应用

`Store` 的写入需要独占访问。对象载荷要求 `'static + Send + Sync`。目标平台需支持指针宽度的原子操作，`no_std` 程序需要提供堆分配器。可选的 `fallible-writes` 只检查撤销日志和关系绑定的空间预留，内存耗尽仍可能终止程序。

数据留在内存里。库不读写文件、不联网，也不创建后台线程。需要持久化时由应用保存 `BoundStore::export` 的结果。回滚可能消耗编号，即使 `revision()` 没变也可能需要保存新快照。

单独使用以上功能只需 `libmeros`。需要双向链接简写、DAG 或主机运行时，可再看 [Meros](https://github.com/MCB-SMART-BOY/meros)。两者交换对象和错误时应使用同一份 `libmeros`，可用 `cargo tree -d` 检查重复版本。源码注释里的 `specs/` 指向提取本库时的[关系语义规范](https://github.com/MCB-SMART-BOY/meros/tree/aaff1000278d35d94c75b1cf390378cd32d67a24/specs)。

## 运行源码示例

在[源码仓库](https://github.com/MCB-SMART-BOY/libmeros)根目录使用 Rust stable。

```sh
cargo +stable run --locked --example backlinks
cargo +stable run --locked --example review
cargo +stable run --locked --example transaction
```

`review` 和 `transaction` 用断言验证结果，正常退出即通过。`cargo +stable xtask quick` 会运行三个示例、格式检查、Clippy、默认与全特性测试，包括三份指南中的 Rust 代码。`cargo +stable xtask help` 列出快照回放、长测和裸机构建等命令。

MIT OR Apache-2.0
