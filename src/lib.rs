//! # libmeros
//!
//! 在内存中保存对象、关系和集合。每次写入的关系都有自己的 [`RelationId`]。
//! 即使两次引用的来源与目标都相同，另一条关系仍能用 [`RelationId::object_id`]
//! 只指向其中一次。下面的程序验证第一次引用没有评语，第二次引用恰有一条。
//!
//! ```rust
#![doc = include_str!("../examples/review.rs")]
//! ```
//!
//! ## 按任务查接口
//!
//! - **写入与查询**。从 [`Store::new`] 开始，用 [`Store::register_type`]
//!   注册载荷，用 [`Store::register_schema`] 为角色指定 [`RoleTarget`] 与 [`Multiplicity`]。
//!   [`Store::related`] 返回关系编号和输出角色上的对象编号。
//! - **集合**。[`Store::contains_member`] 只查直接成员。
//!   [`Store::reachable`] 沿集合成员递归查找，不跟随关系的角色。
//! - **原子修改**。[`Store::transaction`] 在闭包结束时提交或撤销。
//!   [`Transaction`] 展示主动回滚、写入失败后换新事务和快照恢复。
//! - **推导**。[`DeriveExt`] 展示如何生成间接依赖并核实输入。
//! - **恢复与排错**。用 [`BoundStore`] 和 [`CodecRegistry`] 导出或恢复数据。
//!   [`MerosError`] 列出 0.2 的字段变更，[`CodecError`] 区分编解码和语义错误。
//! - **替换组件**。[`mod@composition`] 提供存储、查询、推导和快照编解码接口。
//!
//! 本库使用 `no_std + alloc`，需要堆分配器和指针宽度的原子操作。
//! 写入需要独占访问。授权、外部提交与快照保管由调用方负责。
// The repository links belong to the Markdown reader. Test its program here too.
#![cfg_attr(doctest, doc = include_str!("../README.md"))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod codec;
pub mod composition;
mod csr;
mod derivation;
mod indexed;
mod memory;
mod object;
mod provenance;
mod query;
mod relation;
mod schema;
mod scope;
mod store;
mod transaction;
mod transitive;
mod types;

pub use composition::{
    ActualType, AlgebraicAnnotation, AnnotationReason, BoundStore, CodecError, CodecRegistry,
    DerivationReason, DerivationStage, DeriveExt, DeriveTransactionExt, MerosError, Multiplicity,
    ObjectId, ObjectRef, Provenance, RelationId, Revision, RoleJoinExt, RoleTarget, SchemaId,
    ScopeId, ScopeView, Store, StoreId, Transaction, TypeKey,
};
