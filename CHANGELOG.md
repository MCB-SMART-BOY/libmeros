# 变更记录

## 0.1.2

- 通过 `ScopeRead::contains_member` 查询单个成员时，内存 Store 和事务直接查已有集合，快照和 BoundStore 转交给底层实现，省去为每次判断复制整份成员列表的开销。新增换班测试，核对显式集合和动态集合在写入、回滚与提交后的结果。公开接口、快照格式和依赖均未变化。
- 保留 `StoreId` 从 `&str` 逐字节转换的现有接口，注明 Rust 1.101 Clippy 对此处的例外理由。

## 0.1.1

- 库源码与 0.1.0 相同，公开接口、快照格式和依赖均未变化。补充了与 Meros 0.4 共享 Store 的说明。
- 新增[仓库检查命令](README.md#在本仓库验证改动)。本地和 CI 共用 `cargo xtask ci`，覆盖主机测试、三个示例、10,000 步差分测试、两种 RISC-V 裸机构建和打包校验。工程工具单独构建，不随库发布。
- [下游对照](https://github.com/MCB-SMART-BOY/meros/blob/v0.4.4/docs/engineering/verification.md#candidates)将 crates.io 的 `libmeros 0.1.0` 与 `meros 0.4.3` 换成本地的 `libmeros 0.1.1` 与 `meros 0.4.4`。两组各通过 79 项测试，各跳过 1 项测量。索引工具的 5 份文件逐字节相同，集合运算、抽查的收录路径和双向撤回结果一致。mcbtodo 0.7.3 的日常命令、冲突处理、重启和 8 条投影记录均吻合。

## 0.1.0

首个独立发行版。从 Meros 提取 `no_std + alloc` 关系计算库，提供对象、具名角色关系、集合、事务和快照。
