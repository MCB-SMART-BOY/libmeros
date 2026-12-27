//! Advanced store, query, derivation and codec composition. Start with [`crate::Store`] for ordinary reads and writes.

use alloc::vec::Vec;
use core::fmt;

pub use crate::codec::{CodecObject, CodecStateData};
pub use crate::csr::CsrCodec;
pub use crate::derivation::{
    DerivationInput, DerivationPlan, DerivationProduct, DerivationRead, Deriver, Lineage,
    LineageRead,
};
pub use crate::indexed::IndexedQuery;
pub use crate::object::{DataRecord, TypeRegistry};
pub use crate::query::QueryEngine;
pub use crate::store::StoreCapabilities;
pub use crate::store::{StoreRead, StoreTransaction, StoreWrite};
pub use crate::transaction::{
    TransactionControl, TransactionCoordinator, TransactionWrite, TransactionalStore,
    apply_derivation_plan,
};
pub use crate::transitive::{
    DeriveExt, DeriveTransactionExt, TransitiveDeriver, TransitiveSession,
};
pub use crate::types::{Capability, CapabilityProvider};

pub use crate::codec::BoundStore as ModularBoundStore;

/// Official default BoundStore composition over the default Store and CSR codec.
pub type BoundStore = ModularBoundStore<Store, CsrCodec>;
pub use crate::codec::{CodecError, CodecRegistry, CodecState, DecodedCodecState, StateCodec};
pub use crate::memory::{DynamicPredicate, Store, Transaction};
pub use crate::object::{ObjectKind, ObjectLookup, ObjectMeta, ObjectRead};
pub use crate::provenance::Provenance;
pub use crate::query::StoreSnapshot;
pub use crate::query::{RoleJoin, RoleJoinExt};
pub use crate::relation::{Binding, RelationRead, RelationRecord};
pub use crate::schema::SchemaRead;
pub use crate::schema::{AlgebraicAnnotation, Multiplicity, RoleSpec, RoleTarget, SchemaDef};
pub use crate::scope::{
    DynamicScopeWrite, ScopeMaterializer, ScopePredicate, ScopeRead, ScopeRecord, ScopeView,
};
pub use crate::types::{
    ActualType, AnnotationReason, DerivationReason, DerivationStage, MerosError, ObjectId, Revision,
};
pub use crate::types::{ObjectRef, RelationId, SchemaId, ScopeId, StoreId, TypeKey};

/// Implementation profiles required by the official default composition.
///
/// `scope.dynamic` is an explicit optional capability profile (trusted
/// in-process dynamic scopes) and is deliberately **not** required by the
/// default Builder composition. The default `Store`/`Query` provide it, while
/// third-party stores without it compose normally and reject dynamic-scope
/// operations through the optional `DynamicScopeWrite` contract.
pub const REQUIRED_PROFILES: &[&str] = &[
    "store.base",
    "store.transactional",
    "query.base",
    "derivation.base",
    "derivation.transitive",
    "codec.base",
];

/// Standard name owned by the Store component.
pub const STORE_STANDARD: &str = "Meros Store Standard";
/// Standard name owned by the Query component.
pub const QUERY_STANDARD: &str = "Meros Query Standard";
/// Standard name owned by the Derivation component.
pub const DERIVATION_STANDARD: &str = "Meros Derivation Standard";
/// Standard name owned by the Transaction contract.
///
/// Used by [`validate_capability`] for standard/profile ownership checks; the
/// v0.1 Builder composes four components and validates transactional capability
/// through the Store component's `store.transactional` profile and the
/// compile-time `TransactionalStore` bound.
pub const TRANSACTION_STANDARD: &str = "Meros Transaction Standard";
/// Standard name owned by the Codec component.
pub const CODEC_STANDARD: &str = "Meros Codec Standard";

const STORE_PROFILES: &[&str] = &["store.base", "store.transactional", "scope.dynamic"];
const QUERY_PROFILES: &[&str] = &["query.base", "query.indexed"];
const TRANSACTION_PROFILES: &[&str] = &["transaction.base"];
const DERIVATION_PROFILES: &[&str] = &["derivation.base", "derivation.transitive"];
const CODEC_PROFILES: &[&str] = &["codec.base", "codec.clone-import"];

/// Standard-owning component kinds accepted by capability validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentKind {
    /// Store backend component.
    Store,
    /// Query engine component.
    Query,
    /// Transaction contract/coordinator capability (backend-owned in v0.1; not
    /// a separate MerosCoreBuilder generic parameter).
    Transaction,
    /// Derivation engine component.
    Derivation,
    /// Codec format component.
    Codec,
}

impl ComponentKind {
    fn name(self) -> &'static str {
        match self {
            Self::Store => "store",
            Self::Query => "query",
            Self::Transaction => "transaction",
            Self::Derivation => "derivation",
            Self::Codec => "codec",
        }
    }
    fn standard(self) -> &'static str {
        match self {
            Self::Store => STORE_STANDARD,
            Self::Query => QUERY_STANDARD,
            Self::Transaction => TRANSACTION_STANDARD,
            Self::Derivation => DERIVATION_STANDARD,
            Self::Codec => CODEC_STANDARD,
        }
    }
    fn allowed_profiles(self) -> &'static [&'static str] {
        match self {
            Self::Store => STORE_PROFILES,
            Self::Query => QUERY_PROFILES,
            Self::Transaction => TRANSACTION_PROFILES,
            Self::Derivation => DERIVATION_PROFILES,
            Self::Codec => CODEC_PROFILES,
        }
    }
}

/// Error returned when assembling an invalid Meros composition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// A required capability profile is absent from all selected components.
    MissingCapability(&'static str),
    /// A selected component does not implement a supported standard version.
    UnsupportedStandard {
        standard: &'static str,
        version: &'static str,
    },
    /// A component declared a standard owned by a different module.
    WrongStandard {
        component: &'static str,
        expected: &'static str,
        actual: &'static str,
    },
    /// A component declared a profile not owned by its standard module.
    UnknownProfile {
        component: &'static str,
        standard: &'static str,
        profile: &'static str,
    },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCapability(profile) => {
                write!(f, "missing required implementation capability: {profile}")
            }
            Self::UnsupportedStandard { standard, version } => {
                write!(f, "unsupported standard version: {standard} {version}")
            }
            Self::WrongStandard {
                component,
                expected,
                actual,
            } => write!(
                f,
                "component {component} declared standard {actual}, expected {expected}"
            ),
            Self::UnknownProfile {
                component,
                standard,
                profile,
            } => write!(
                f,
                "component {component} declared profile {profile} not owned by {standard}"
            ),
        }
    }
}

impl core::error::Error for BuildError {}

/// Validate one component capability declaration against its owned standard.
///
/// Compile-time Trait bounds are enforced separately by the Builder; this
/// function (and the assembly check) validates the Standard version and that
/// every declared Profile belongs to the component's standard owner.
pub fn validate_capability(kind: ComponentKind, cap: Capability) -> Result<(), BuildError> {
    let expected_standard = kind.standard();
    if cap.standard != expected_standard {
        return Err(BuildError::WrongStandard {
            component: kind.name(),
            expected: expected_standard,
            actual: cap.standard,
        });
    }
    if cap.version != "1.0" {
        return Err(BuildError::UnsupportedStandard {
            standard: cap.standard,
            version: cap.version,
        });
    }
    for profile in cap.profiles {
        if !kind.allowed_profiles().contains(profile) {
            return Err(BuildError::UnknownProfile {
                component: kind.name(),
                standard: expected_standard,
                profile,
            });
        }
    }
    Ok(())
}

/// Official composed Meros system: store + query + derivation + codec.
pub struct MerosCore<S = Store, Q = IndexedQuery, D = TransitiveDeriver, C = CsrCodec> {
    store: S,
    query: Q,
    derivation: D,
    verify_derivation: bool,
    codec: C,
}

/// Official default composed Meros system alias.
pub type DefaultMerosCore = MerosCore<Store, IndexedQuery, TransitiveDeriver, CsrCodec>;

/// Assembly-time builder permitting compile-time/assembly-time replacement of
/// any official default component with a third-party implementation.
pub struct MerosCoreBuilder<S, Q, D, C> {
    store: S,
    query: Q,
    derivation: D,
    verify_derivation: bool,
    codec: C,
}

impl MerosCore<Store, IndexedQuery, TransitiveDeriver, CsrCodec> {
    /// Build the official default composition.
    pub fn builder() -> MerosCoreBuilder<Store, IndexedQuery, TransitiveDeriver, CsrCodec> {
        MerosCoreBuilder {
            store: Store::new(),
            query: IndexedQuery,
            derivation: TransitiveDeriver,
            verify_derivation: false,
            codec: CsrCodec,
        }
    }
}

impl Default for MerosCore<Store, IndexedQuery, TransitiveDeriver, CsrCodec> {
    fn default() -> Self {
        Self {
            store: Store::new(),
            query: IndexedQuery,
            derivation: TransitiveDeriver,
            verify_derivation: false,
            codec: CsrCodec,
        }
    }
}

impl<S, Q, D, C> MerosCoreBuilder<S, Q, D, C> {
    /// Replace the Store backend component.
    pub fn store<S2>(self, store: S2) -> MerosCoreBuilder<S2, Q, D, C> {
        MerosCoreBuilder {
            store,
            query: self.query,
            derivation: self.derivation,
            verify_derivation: self.verify_derivation,
            codec: self.codec,
        }
    }
    /// Replace the Query engine component.
    pub fn query<Q2>(self, query: Q2) -> MerosCoreBuilder<S, Q2, D, C> {
        MerosCoreBuilder {
            store: self.store,
            query,
            derivation: self.derivation,
            verify_derivation: self.verify_derivation,
            codec: self.codec,
        }
    }
    /// Replace the derivation engine. Every explicit selection, including
    /// `TransitiveDeriver`, opts into plan verification by [`MerosCore::derive`].
    /// Leave this unset to use the built-in planner without a second pass.
    pub fn derivation<D2>(self, derivation: D2) -> MerosCoreBuilder<S, Q, D2, C> {
        MerosCoreBuilder {
            store: self.store,
            query: self.query,
            derivation,
            verify_derivation: true,
            codec: self.codec,
        }
    }
    /// Replace the Codec component.
    pub fn codec<C2>(self, codec: C2) -> MerosCoreBuilder<S, Q, D, C2> {
        MerosCoreBuilder {
            store: self.store,
            query: self.query,
            derivation: self.derivation,
            verify_derivation: self.verify_derivation,
            codec,
        }
    }

    /// Validate capability/standard declarations and assemble the composition.
    ///
    /// Compile-time Trait bounds bind each component to its contract; this
    /// assembly check additionally verifies that each component declares only
    /// profiles owned by its standard, implements standard version 1.0, and
    /// covers every required profile through the correct component.
    ///
    /// The four builder components are Store, Query, Derivation and Codec.
    /// v0.1 deliberately does **not** take a fifth Transaction generic:
    /// Transaction is part of the selected Store backend (`StoreTransaction`
    /// session primitive + `TransactionalStore` coordination contract) and the
    /// Store component must satisfy the compile-time `TransactionalStore` bound
    /// and declare `store.transactional`. `ComponentKind::Transaction` exists
    /// only for standalone validation of the Transaction Standard descriptor.
    ///
    /// Compile-time trait bounds are enforced independently of capability
    /// declarations; a component that declares a valid standard/profile but
    /// does not implement its contract Trait fails to compile:
    ///
    /// ```compile_fail
    /// use libmeros::composition::{Capability, CapabilityProvider, MerosCore};
    /// struct MissingStateCodec;
    /// impl CapabilityProvider for MissingStateCodec {
    ///     fn capability() -> Capability {
    ///         Capability {
    ///             standard: "Meros Codec Standard",
    ///             version: "1.0",
    ///             profiles: &["codec.base"],
    ///         }
    ///     }
    /// }
    /// let _ = MerosCore::builder().codec(MissingStateCodec).build();
    /// ```
    pub fn build(self) -> Result<MerosCore<S, Q, D, C>, BuildError>
    where
        S: CapabilityProvider + StoreRead + StoreWrite + TransactionalStore,
        Q: CapabilityProvider + QueryEngine<S>,
        D: CapabilityProvider + Deriver,
        C: CapabilityProvider + StateCodec,
    {
        let store_cap = S::capability();
        let query_cap = Q::capability();
        let derivation_cap = D::capability();
        let codec_cap = C::capability();
        validate_capability(ComponentKind::Store, store_cap)?;
        validate_capability(ComponentKind::Query, query_cap)?;
        validate_capability(ComponentKind::Derivation, derivation_cap)?;
        validate_capability(ComponentKind::Codec, codec_cap)?;
        let caps: [Capability; 4] = [store_cap, query_cap, derivation_cap, codec_cap];
        for required in REQUIRED_PROFILES {
            if !caps.iter().any(|cap| cap.profiles.contains(required)) {
                return Err(BuildError::MissingCapability(required));
            }
        }
        Ok(MerosCore {
            store: self.store,
            query: self.query,
            derivation: self.derivation,
            verify_derivation: self.verify_derivation,
            codec: self.codec,
        })
    }
}

impl<S, Q, D, C> MerosCore<S, Q, D, C> {
    /// Borrow the selected Store backend.
    pub fn store(&self) -> &S {
        &self.store
    }
    /// Mutably borrow the selected Store backend.
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }
    /// Borrow the selected Query engine.
    pub fn query(&self) -> &Q {
        &self.query
    }
    /// Borrow the selected Derivation engine.
    pub fn derivation(&self) -> &D {
        &self.derivation
    }
    /// Borrow the selected Codec component.
    pub fn codec(&self) -> &C {
        &self.codec
    }
    /// Consume the composition and return its parts.
    pub fn into_parts(self) -> (S, Q, D, C) {
        (self.store, self.query, self.derivation, self.codec)
    }
    /// Current committed revision.
    pub fn revision(&self) -> Revision
    where
        S: StoreRead,
    {
        self.store.revision()
    }
    /// Current snapshot anchor over the selected store.
    pub fn snapshot(&self) -> StoreSnapshot<'_, S>
    where
        S: StoreRead,
    {
        StoreSnapshot::new(&self.store)
    }
    /// Close all annotated schemas in one transaction. Before issuing IDs,
    /// check plans from explicitly selected engines (even empty plans) for
    /// ordered witnesses, new products and full positive closure. Parallel
    /// instances trigger through the earliest live ID. Group products in
    /// lexicographic schema key order. Candidate order within a schema
    /// may differ from the built-in engine.
    ///
    /// For partial batches use [`apply_derivation_plan`] directly.
    pub fn derive(&mut self) -> Result<usize, MerosError>
    where
        S: StoreWrite + TransactionalStore,
        D: Deriver,
    {
        let plan = self.derivation.plan(&self.store)?;
        if self.verify_derivation {
            plan.validate_closure(&self.store)?;
        }
        if plan.is_empty() {
            return Ok(0);
        }
        self.store
            .transaction(|tx| apply_derivation_plan(tx, &plan))
    }
    /// Query relation instances via the selected query engine.
    pub fn relations_of(&self, schema_key: &str) -> Result<Vec<ObjectId>, MerosError>
    where
        S: StoreRead,
        Q: QueryEngine<S>,
    {
        self.query.relations_of(&self.store, schema_key)
    }
    /// Query data object ids by type key via the selected query engine.
    pub fn objects_of_type(&self, type_key: &str) -> Vec<ObjectId>
    where
        S: StoreRead,
        Q: QueryEngine<S>,
    {
        self.query.objects_of_type(&self.store, type_key)
    }
    /// Execute a transaction through the selected store backend.
    pub fn transaction<R>(
        &mut self,
        body: impl FnOnce(&mut S::Tx<'_>) -> Result<R, MerosError>,
    ) -> Result<R, MerosError>
    where
        S: TransactionCoordinator,
    {
        self.store.coordinate(body)
    }
}
