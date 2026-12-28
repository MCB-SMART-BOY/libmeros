# 推导间接依赖并追溯依据

假设“打包”依赖“编译”，“编译”依赖“生成代码”。给 `needs` 声明传递规则后，调用 `derive()` 会新增一条“打包”到“生成代码”的关系。关系的两个角色决定方向，角色在绑定数组里的位置不影响方向。

在添加了 `libmeros 0.2.0` 的示例项目中，用下面的程序替换 `src/main.rs`，在项目根目录运行 `cargo +stable run --quiet`。

```rust
use libmeros::{AlgebraicAnnotation, DeriveExt, MerosError, Provenance::Declared, Store};

fn main() -> Result<(), MerosError> {
    let mut db = Store::new();
    db.register_type::<&str>("step")?;
    db.register_data_relation("needs", [("task", "step"), ("input", "step")])?;
    db.declare_algebra("needs", AlgebraicAnnotation::Transitive {
        r_from: "task".into(),
        r_to: "input".into(),
    })?;

    let a = db.insert("打包", Declared)?;
    let b = db.insert("编译", Declared)?;
    let c = db.insert("生成代码", Declared)?;
    let ab = db.insert_relation("needs", &[("task", a), ("input", b)], Declared)?;
    let bc = db.insert_relation("needs", &[("task", b), ("input", c)], Declared)?;

    let added = db.derive()?;
    assert_eq!(added, 1);
    let (ac, _) = db.related(a, "needs", "task", "input")?
        .find(|&(_, input)| input == c).expect("应有间接依赖");
    let proof = db.lineage_of(ac.object_id()).expect("应有推导依据");
    assert_eq!(proof.inputs(), &[ab.object_id(), bc.object_id()].into());
    assert_eq!(proof.produced_at(), db.revision());
    let again = db.derive()?;
    assert_eq!(again, 0);
    assert_eq!(proof.produced_at(), db.revision());
    println!("“{}”间接依赖“{}”，首次新增 {added} 条，再次新增 {again} 条",
        db.get::<&str>(a)?, db.get::<&str>(c)?);
    Ok(())
}
```

预期输出

```text
“打包”间接依赖“生成代码”，首次新增 1 条，再次新增 0 条
```

如果结果里没有间接依赖，先用 `related` 按 `task` 到 `input` 的方向分别检查两段输入，再检查 `Transitive` 的两个角色。`derive` 返回新增数量，返回 0 也可能表示关系已经存在。

## 推导何时改变数据

- `declare_algebra` 只登记规则。`derive()` 显式计算传递闭包，把缺少的关系及其谱系一起提交。已有同模式、同绑定的关系会阻止重复生成。在同一事务里推导可引入 `DeriveTransactionExt` 并调用 `tx.derive()`。
- 只有两个指定角色各绑定一个对象的关系才能参与这条规则。多条相同事实仍有独立身份，内建引擎用尚存的最早编号作为触发依据。环可能推导出自环。孤立节点不会凭空得到自环。
- `lineage_of` 记录首次生成时的两个直接输入和提交版本。手动写入 `Provenance::Derived` 不会产生谱系。删除输入不会自动撤销已生成的关系，应用需要自行决定何时重建依赖。

## 使用自定义推导引擎

要替换算法，请实现 [`Deriver::plan`](https://docs.rs/libmeros/0.2.0/libmeros/composition/trait.Deriver.html#tymethod.plan)，从同一个只读视图读取关系并返回 `DerivationPlan`。每个产物写清模式、规则、两个端点和**有序**的左右触发输入。`Existing(id)` 指向当前关系，`Planned(i)` 只能指向同模式下更早的产物，序号从 0 开始。

通过 `MerosCore::builder().derivation(engine)` 显式选择引擎时，`MerosCore::derive` 会在打开写事务前检查完整计划。即便计划为空，也要证明没有漏项。按模式键的字典序分组，同一组内可以选用其他合法见证。计划通过后，落库的 `Lineage::inputs` 只保留无序编号集合。

例如 `a`、`b` 两种模式各缺一条边。只提交 `b` 的产物会得到 `MissingEdge` 和 `None`。先提交 `b` 再提交 `a` 会得到 `SchemaOrder` 和 `Some(0)`，预期为 `a`，实际为 `b`。这两种拒绝都发生在写入前。

只有需要应用局部结果时才直接用 [`apply_derivation_plan`](https://docs.rs/libmeros/0.2.0/libmeros/composition/fn.apply_derivation_plan.html)。它要求计划与写入基于同一状态，逐条验证输入集合能否证明产物，不检查全局闭包或计划中的左右顺序。批次中任何一次写入失败都会使事务中止，先前产物和谱系一起回滚，已发出的编号仍保留。
