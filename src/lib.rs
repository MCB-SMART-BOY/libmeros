// rustdoc doesn't copy repository images. Keep its text heading and skip the
// README logo through the end-of-header comment, sharing the rest verbatim.
#![doc = "# libmeros\n\n<!--"]
#![doc = include_str!("../README.md")]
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
