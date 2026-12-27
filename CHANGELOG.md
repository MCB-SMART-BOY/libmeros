# 变更记录

## 0.2.0

**升级会影响错误匹配和自定义事务后端。** [迁移指南](docs/migration.md)列出了字段改动和可运行的匹配示例。有效的 CSR v1 快照无需转换。

- `InvalidDerivationPlan` 提供阶段、可选产物序号和具体原因。显式推导引擎在开启写事务前检查完整计划，包括空计划。能区分缺边和模式乱序。见[推导指南](docs/derivation.md)。
- 底层写入在分配编号前校验推导依据。`TransactionWrite` 实现方需实现 `insert_derived_relation_at`。批量写入失败时，后续写入和提交保留第一次失败的位置和原因。
- `MultiplicityViolation`、`IncompatibleAnnotation` 和 `TypeMismatch` 改用有类型的字段。`IndexedQuery::involving_any` 对空输入也会检查模式是否存在。
- `CodecError::Semantic` 通过 `source()` 暴露原始错误。默认显示隐藏宿主载荷错误消息和 `StoreId` 的原始字节。保留的结构化字段及 `Debug` 仍需按访问权限处理。

## 0.1.3

- 合并库与 Rust xtask 的 Cargo 工作区，共用一份锁文件。仓库和 CI 跟随最新 stable，裸机构建与发行只选择库。发布包排除主机工具和仓库工具链配置。
- 统一内存 Store 和 `TransactionalStore::transaction` 默认实现的错误处理。多步写入失败时，回滚后保留第一个写入错误。闭包单独报错时仍返回闭包错误。
- `BoundStore` 在调用自定义编码器前拒绝未结束的事务和无效计数器，克隆时核对源 `StoreId`。CSR 导出和内存恢复会拒绝可能复用存活对象编号的高水位。恢复保留删除和回滚留下的编号空隙。
- 扩充 `cargo xtask replay`，验证父进程回滚后子进程继续分配编号、Scope 自引用和成员撤回、克隆后的命名空间隔离。新增[回滚后保存快照的示例](docs/transactions.md#回滚后保存快照)。
- 从 0.1.2 升级无需转换有效的 CSR v1 快照，公开 Rust 接口和依赖不变。自定义后端须准确实现 `check_write` 与 `transaction_active`，自定义解码器仍须完整校验记录。`CodecError::TransactionActive` 的显示文字已调整，请按错误变体判断。

## 0.1.2

- 通过 `ScopeRead::contains_member` 查询单个成员时，内存 Store 和事务直接查已有集合，快照和 BoundStore 转交给底层实现，省去为每次判断复制整份成员列表的开销。新增换班测试，核对显式集合和动态集合在写入、回滚与提交后的结果。公开接口、快照格式和依赖均未变化。
- 保留 `StoreId` 从 `&str` 逐字节转换的现有接口，注明 Rust 1.101 Clippy 对此处的例外理由。

## 0.1.1

- 库源码与 0.1.0 相同，公开接口、快照格式和依赖均未变化。补充了与 Meros 0.4 共享 Store 的说明。
- 新增[仓库检查命令](https://github.com/MCB-SMART-BOY/libmeros/blob/v0.1.1/README.md)。本地和 CI 共用 `cargo xtask ci`，覆盖主机测试、三个示例、10,000 步差分测试、两种 RISC-V 裸机构建和打包校验。工程工具单独构建，不随库发布。
- [下游对照](https://github.com/MCB-SMART-BOY/meros/blob/v0.4.4/docs/engineering/verification.md#candidates)将 crates.io 的 `libmeros 0.1.0` 与 `meros 0.4.3` 换成本地的 `libmeros 0.1.1` 与 `meros 0.4.4`。两组各通过 79 项测试，各跳过 1 项测量。索引工具的 5 份文件逐字节相同，集合运算、抽查的收录路径和双向撤回结果一致。mcbtodo 0.7.3 的日常命令、冲突处理、重启和 8 条投影记录均吻合。

## 0.1.0

首个独立发行版。从 Meros 提取 `no_std + alloc` 关系计算库，提供对象、具名角色关系、集合、事务和快照。
