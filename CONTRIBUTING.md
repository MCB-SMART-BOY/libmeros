# 从源码验证 libmeros

要在应用里添加依赖，请从[两次引用的例子](README.md#只给第二次引用写评语)开始。这里说明如何修改库、核对事务语义和检查发布包。常规验证只用合成数据，无需配置外部存储。

## 选择工作目录

使用 Rust stable。运行 `xtask` 需要[源码仓库](https://github.com/MCB-SMART-BOY/libmeros)根目录下的 `.cargo/config.toml` 和 `xtask/`。首次检出时，在一个空目录内运行以下命令。已有源码的读者直接进入根目录。

```sh
git clone https://github.com/MCB-SMART-BOY/libmeros.git
cd libmeros
cargo +stable xtask quick
```

`quick` 检查库没有普通依赖和构建依赖，运行格式检查、Clippy、默认与全特性测试以及三个示例。需要 `rustfmt` 和 `clippy` 组件。若看到 `no such command: xtask`，先确认当前目录有 `.cargo/config.toml`。从 crates.io 解包得到的目录只含库和相关材料，见[验证安装包](#验证安装包)。

## 按改动范围验证

| 改了什么 | 在源码根目录运行 | 核对什么 |
| --- | --- | --- |
| 示例 | `cargo +stable xtask smoke` | [反查](examples/backlinks.rs)输出“缓存设计 引用了 压测记录”，[评审](examples/review.rs)和[事务](examples/transaction.rs)的断言全部通过 |
| 文档或 API | `cargo +stable test --locked --doc` 和 `cargo +stable doc --locked --no-deps` | 首页程序和三份指南可运行，生成的 API 链接指向相应类型和方法 |
| 写入、快照或恢复 | `cargo +stable xtask replay` | 跨进程恢复后，已撤销的对象不存在，下一次写入不会重用它的编号 |
| 存储和索引 | `cargo +stable xtask stress` | 在 release 模式下完成[一万步差分测试](tests/state_machine.rs) |
| 可移植性 | `cargo +stable xtask portable` | 用默认配置和 `fallible-writes` 为 `riscv64gc-unknown-none-elf` 构建库，只验证编译 |

[事务](docs/transactions.md)、[推导](docs/derivation.md)和[迁移](docs/migration.md)分别出现在 `Transaction`、`DeriveExt`、`MerosError` 的 API 页。修改示例时也请按[使用指南](docs/README.md)从头运行，确认输出和错误恢复步骤。源码注释里的 `specs/` 指向本库独立时的[关系语义规范](https://github.com/MCB-SMART-BOY/meros/tree/aaff1000278d35d94c75b1cf390378cd32d67a24/specs)。

## 验证安装包

在已提交改动的源码目录运行 `cargo +stable xtask ci`。这会依次执行 `quick`、长测、裸机构建和本地打包验证。若缺少裸机目标，可用 `rustup target add --toolchain stable riscv64gc-unknown-none-elf` 安装。包默认生成在 `target/package/`，设置 `CARGO_TARGET_DIR` 后改用对应目录下的 `package/`。

将 `.crate` 按 gzip 压缩的 tar 归档解到一个空目录。在解出的 `libmeros-0.2.0` 中直接运行以下命令。

```sh
cargo +stable test --locked --doc
cargo +stable run --locked --example review
cargo +stable doc --locked --no-deps
```

评审示例正常退出，`cargo doc` 会显示本地 API 首页路径。安装包包含 [README](README.md)、[指南](docs/README.md)、示例、测试和许可证。`.cargo/`、`.github/`、`xtask/` 和 `rust-toolchain.toml` 只在源码中。

## 提交修改

先用可复现的例子说明问题。涉及错误处理时，检查错误字段、事务结束后可见的状态和下一步能否继续。涉及对外接口时，更新[变更记录](CHANGELOG.md)和迁移说明。提交时按项目惯例使用 `git commit -s` 签署，说明验证过的命令和范围。请勿提交真实快照、凭据或用户数据。
