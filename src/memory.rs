//! In-memory storage, indexes and transaction state.

mod contracts;
mod dynamic;
mod index;
mod object;
mod relation;
mod scope;
mod store;
mod transaction;

pub use dynamic::DynamicPredicate;
pub use store::Store;
pub use transaction::Transaction;

impl crate::types::CapabilityProvider for Store {
    fn capability() -> crate::types::Capability {
        crate::types::Capability {
            standard: "Meros Store Standard",
            version: "1.0",
            profiles: &["store.base", "store.transactional", "scope.dynamic"],
        }
    }
}
