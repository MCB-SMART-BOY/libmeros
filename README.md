<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/brand/logo-light.svg">
    <img src="assets/brand/logo-light.svg" alt="libmeros" width="314">
  </picture>
</h1>
<!-- End of the repository header. Rustdoc starts with the text below. -->

**An embeddable Rust library for typed objects, sets and named relations.** One crate, zero dependencies, `no_std + alloc`.

把对象和关系放进自己的 Rust 程序。笔记 A 引用 B，只写一次就能从两端查询。A 再引用一次 B，会得到另一个关系编号，评审可以准确指向其中一次。

## 反查谁引用了这篇笔记

当前开发版为 `0.2.0`，尚未发布。把应用和 `libmeros` 源码仓库并排检出，在应用的 `Cargo.toml` 中声明依赖。多包工作区可在 `[workspace.dependencies]` 统一声明。

```toml
[dependencies]
libmeros = { path = "../libmeros", version = "0.2.0" }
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

## 回滚后如何保存快照

事务内可以用 `tx.snapshot()` 读取本次写入。导出持久化快照要等事务结束。调用 `tx.rollback()` 后句柄仍可继续使用，直到提交或释放。若写入已经失败，闭包随后返回的其他错误不会覆盖第一次写入错误。

```rust
use libmeros::{BoundStore, CodecRegistry, Provenance::Declared, StoreId};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let id = StoreId::new("notes")?;
    let mut db = BoundStore::new(id.clone());
    let registry = CodecRegistry::new(); // 本例只保存显式集合，没有数据载荷。
    let before = db.revision();
    let abandoned = {
        let mut tx = db.begin_transaction();
        tx.create_scope([], Declared)?.object_id()
    }; // 未提交就释放，自动回滚。
    assert_eq!(db.revision(), before);
    let bytes = db.export(&registry)?;
    drop(db);
    let mut restored = BoundStore::recover(&bytes, &id, &registry)?;
    assert!(!restored.exists(abandoned));
    assert!(restored.create_scope([], Declared)?.object_id() > abandoned);
    Ok(())
}
```

回滚可能只改变下一个可用编号。若需要跨重启保留已发编号，应用不能仅凭 `revision()` 未变就跳过保存。同一身份的 `recover` 需要应用确认快照是最新可信状态，旧快照另开分支用 `import_as` 并指定新 `StoreId`。跨库传递引用用 `ObjectRef` 配合 `resolve` 校验身份和对象是否仍存在。CSR v1 不保存动态集合的谓词。

## 与 Meros 的关系

本库从 [Meros 的计算实现](https://github.com/MCB-SMART-BOY/meros/tree/aaff1000278d35d94c75b1cf390378cd32d67a24/crates) 提取，保留原实现的[语义规范](https://github.com/MCB-SMART-BOY/meros/tree/aaff1000278d35d94c75b1cf390378cd32d67a24/specs)作为行为参照。源码注释中的 `specs/` 指向该版本。独立包自行版本化，0.x 期间公开接口可能变化。

直接使用关系计算只需本库。需要双向链接简写、DAG、变更窗口或可选主机线程时，可搭配同级源码仓库 `meros` 的 `0.5.0` 开发版。两仓需使用同一份 `libmeros 0.2.0`，才能共享 Store、对象编号、错误和事务。在 `meros` 根目录运行 `cargo +stable tree --locked -i libmeros` 查看来源，再运行 `cargo +stable test --locked -p meros -p meros-core -p meros-conformance --all-features`。注册表旧包仍使用旧接口。下游发布校验需等本库发布并可从注册表解析。

## 从 0.1 迁移错误处理

`MerosError::InvalidDerivationPlan` 现在带有 `stage`、`product_index` 和 `reason`。按变体匹配，显示文字可以随语言变化。

| 阶段 | 拒绝的例子 | 写入边界 |
| --- | --- | --- |
| `DerivationStage::Plan` | 两个触发相同，引用自身、后续产物或其他模式的产物 | 构造计划时检查，未写入 |
| `DerivationStage::Closure` | 触发无法衔接、重复产物、缺边 | `MerosCore::derive` 对显式指定的引擎在开启事务前检查完整计划。默认内建引擎省去重复检查 |
| `DerivationStage::Write` | 规则不符、输入不是有效关系、两种输入顺序都无法证明产物 | 事务记录首错，提交失败并回滚。之前已发出的编号仍保留 |

`product_index` 从 0 开始。漏项没有可指向的产物，`DerivationReason::MissingEdge` 提供模式和一条缺边。完整计划按模式键的字典序分组，同一模式内允许其他合法的见证顺序。如果所需的边实际位于后面的组中，`SchemaOrder` 会指出挡在前面的产物序号以及预期和实际模式。未知或未声明规则的模式用 `UnexpectedSchema`。直接调用 `insert_derived_relation` 也没有计划序号。自定义后端需实现 `TransactionWrite::insert_derived_relation_at`，将可选序号连同首错一起记录。`apply_derivation_plan` 允许逐批应用局部结果，逐条检查见证。模式和绑定的常规校验仍优先，失败时保留对应领域错误。

`MultiplicityViolation.expected` 使用 `Multiplicity`，`IncompatibleAnnotation.reason` 使用 `AnnotationReason`，`TypeMismatch` 的预期和实际类型分别使用 `RoleTarget` 和 `ActualType`。`CodecError::Semantic` 通过 `core::error::Error::source` 返回原始 `MerosError`。编号、模式、类型键及编解码器消息可能包含私有信息。对外输出应由宿主按权限选择字段，避免直接转发 `Debug` 或 `Display`。

## 在本仓库验证改动

仓库通过 [rust-toolchain.toml](https://github.com/MCB-SMART-BOY/libmeros/blob/main/rust-toolchain.toml) 选择 Rust 的 `stable` 通道，并请求 rustfmt 和 Clippy。开始开发时运行 `rustup update stable`，CI 每次更新到最新稳定版。这里没有另行承诺最低编译器版本。

根目录的 `libmeros` 与主机上的[工程工具](https://github.com/MCB-SMART-BOY/libmeros/blob/main/xtask/src/main.rs) 共用一个 Cargo 工作区和一份 `Cargo.lock`，使用 Rust 2024 edition。默认构建只选中库。库和工具都没有第三方依赖，发布的 crate 不含 xtask 或仓库工具链配置。运行 `cargo xtask help` 查看命令。

| 要检查的内容 | 命令 |
| --- | --- |
| 日常开发 | `cargo xtask quick` 检查所有目标的常规依赖和构建依赖仍为空，检查格式、Clippy，运行默认及全部特性测试和三个示例 |
| 关系反查、重复引用及事务重试 | `cargo xtask smoke` 只运行三个示例 |
| 快照和事务回放 | `cargo xtask replay` 覆盖跨进程恢复、身份与计数器校验、读视图、显式和动态集合、关系索引及回滚 |
| 长序列回归 | `cargo xtask stress` 用 release 配置单独跑默认忽略的 `ten_thousand_transactions`，回放 10,000 笔事务，在每笔事务内和结束后核对查询与索引 |
| 裸机库构建 | `cargo xtask portable` 分别编译默认配置和 `fallible-writes`，不在硬件上运行 |
| 本地复跑 CI | `cargo xtask ci` 顺序运行 quick、stress、portable 和 Cargo 打包校验 |
| 发布预演 | `cargo xtask release-check` 复用 quick、stress 和 portable，通过 crates.io 试发布打包、解包并验证一次，不上传 |

首次使用 `ci`、`portable` 或 `release-check` 前运行 `rustup target add --toolchain stable riscv64gc-unknown-none-elf`。修改尚未提交时可先用 quick 和 portable。CI 和发布预演会检查打包清单，打包遵循 Cargo 的工作树检查。发布预演可能访问注册表。

本地运行 `cargo +stable doc --locked --no-deps -p libmeros` 阅读当前开发版 API。

[变更记录](https://github.com/MCB-SMART-BOY/libmeros/blob/main/CHANGELOG.md) · [源码与示例](https://github.com/MCB-SMART-BOY/libmeros) · MIT OR Apache-2.0
