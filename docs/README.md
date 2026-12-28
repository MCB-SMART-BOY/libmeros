# 从一次引用到一组评审记录

先运行[首页示例](../README.md#只给第二次引用写评语)。以下片段依次插入 `cite-demo/src/main.rs` 的 `Ok(())` 之前。每加一段都在 `cite-demo` 中运行 `cargo +stable run --quiet`。前两段执行成功时，输出仍是首页那两行。

## 反查同一篇笔记，为什么会有两个结果

`cites` 是关系的模式，规定 `from` 和 `to` 各绑定一篇笔记。`first` 和 `second` 是遵守这个模式的两次引用。两次写入都要保存和索引，换来的是可以单独评审、分组、撤回的两个对象。只关心“是否引用过”时，应用可以在写入前查重，或选择 Meros 的受管链接。

`related` 的后两个参数依次是已知对象所在的角色、想读取的角色。把首页的角色对调，就能从设计笔记正查两次引用。再试试没有匹配的方向和拼错的角色。

```rust
assert!(db.related(a, "cites", "from", "to")?.eq([(first, b), (second, b)]));
assert!(db.related(b, "cites", "from", "to")?.next().is_none());
assert!(matches!(
    db.related(b, "cites", "to", "form"),
    Err(MerosError::UnknownRole { role, .. }) if role == "form"
));
```

[`related`](https://docs.rs/libmeros/0.2.0/libmeros/composition/struct.Store.html#method.related) 按关系编号、再按绑定顺序返回结果。输出角色可绑定多个对象时，一条关系可能产生多项。要找出连输出都没填的实例，用 `involving_role` 从已知角色查关系编号，再用 `bindings_of` 查看实际绑定。

## 把两次引用归入同一轮评审

集合表达“有哪些成员”，关系表达“各自扮演什么角色”。把两次引用放进一个集合，再把这个集合放进评审档案。检查档案时，直接成员只有这一轮，递归查询能找到两次引用。引用指向的笔记不会因此自动归档。

```rust
let round = db.create_scope([first.object_id(), second.object_id()], Declared)?;
let archive = db.create_scope([round.object_id()], Declared)?;
let root = archive.object_id();
assert!(db.contains_member(root, round.object_id())?);
assert!(!db.contains_member(root, second.object_id())?);
let nested = db.reachable(root)?;
assert!(nested.contains(&first.object_id()) && nested.contains(&second.object_id()));
assert!(!nested.contains(&a) && !nested.contains(&b));
assert!(matches!(
    db.remove(second.object_id()),
    Err(MerosError::Referenced { blockers, .. })
        if blockers == [review.object_id(), round.object_id()]
));
```

集合没有角色方向。`reachable` 只沿成员关系查找，遇到循环会跳过已经访问过的对象。若要沿“依赖”关系产生间接依赖，见[推导和谱系](derivation.md)。

第二次引用既有评语指向它，又是评审集合的成员。直接删除它会得到 `MerosError::Referenced`。先确认有权处理哪些引用和评语，再把解除引用、更新集合和删除对象的操作放进[同一个事务](transactions.md)。

## 让 Meros 读取已有引用

只用上面的功能可以停在这里。想把常用的三个名字封装为 `Links`，可在 `cite-demo` 里添加 [Meros 0.5.0](https://github.com/MCB-SMART-BOY/meros/blob/v0.5.0/docs/guides/library-choice.md)。

```sh
cargo +stable add meros@=0.5.0
cargo +stable tree -i libmeros
```

输出应只有一份 `libmeros v0.2.0`，应用与 `meros` 都使用它。再加这段代码，在同一目录运行 `cargo +stable run --quiet`。程序会多打印一行，原来两次引用的编号不变。

```rust
let links = meros::Links::new("cites", "from", "to");
let sources: Vec<_> = links.sources(&db, b)?.collect();
assert_eq!(sources, [(first, a), (second, a)]);
println!("Meros 读到 {} 次引用", sources.len());
```

```text
Meros 读到 2 次引用
```

出现类型不匹配或 `tree -i` 报 `is ambiguous` 时，用 `cargo +stable tree -d` 检查重复依赖。如果看到 `nothing to print`，表示当前依赖树没有重复项。两库间传递的句柄、编号和错误需要来自**同源同版**的 `libmeros`。即使版本相同，路径包和 crates.io 包也会生成不同的 Rust 类型。使用正式包时，检查应用的直接依赖和 `[patch]` 覆盖，让两条路径都解析到 crates.io 的同一个包。不要为已有的 `Store` 重复注册模式。

## 嵌入自己的程序

- **值的寿命**。载荷须满足 `'static + Send + Sync`。示例用的是字符串字面量。读入文件内容后，可以把注册类型和读取类型都改成 `String`，写入时交给库一个拥有所有权的字符串。
- **数据的寿命**。`Store` 保存在内存中。借用的只读视图随借用结束而失效。要在重启后继续工作，从建库时就用 `BoundStore` 并注册编解码器。跨库传递引用时带上 `StoreId`，按[快照恢复指南](transactions.md#选择恢复方式)检查命名空间。两份独立存储可能分配相同的数字编号。
- **内存不足**。`fallible-writes` 只为撤销日志和关系绑定的部分空间预留返回错误。其他分配失败仍可能终止程序。
- **错误和权限**。用[错误字段](migration.md)区分输入错误与恢复失败。应用在读写前检查权限，并选择可对外展示的字段。对象编号和集合成员资格本身不授予访问权。

[API 索引](https://docs.rs/libmeros/0.2.0/libmeros/) · [组合接口](https://docs.rs/libmeros/0.2.0/libmeros/composition/) · [Meros 的关系模型](https://github.com/MCB-SMART-BOY/meros/blob/v0.5.0/docs/philosophy.md) · [源码与验证](../CONTRIBUTING.md)
