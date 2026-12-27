//! Error type for all fallible core operations.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::fmt;

use crate::schema::{Multiplicity, RoleTarget};
use crate::types::{DerivationReason, DerivationStage, ObjectId, SchemaId, TypeKey};

/// Observed object kind and key, when the backend supplies one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActualType {
    Data(Option<TypeKey>),
    Scope,
    Relation(Option<SchemaId>),
}

impl fmt::Display for ActualType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Data(Some(key)) => write!(f, "data of type '{key}'"),
            Self::Data(None) => f.write_str("data with unspecified type"),
            Self::Scope => f.write_str("a scope"),
            Self::Relation(Some(schema)) => write!(f, "an instance of schema '{schema}'"),
            Self::Relation(None) => f.write_str("a relation with unspecified schema"),
        }
    }
}

/// Structural reason for rejecting a transitive annotation, after name checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationReason {
    AlreadyAnnotated,
    RepeatedRole,
    RoleCount { actual: usize },
}

impl fmt::Display for AnnotationReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyAnnotated => f.write_str("schema already carries an annotation"),
            Self::RepeatedRole => f.write_str("annotation names the same role twice"),
            Self::RoleCount { actual } => write!(f, "expected exactly two roles, found {actual}"),
        }
    }
}

/// Domain errors returned by core operations. Keys, IDs and type names
/// belong to the local store. Do not forward diagnostics to untrusted peers.
///
/// The enum is `#[non_exhaustive]`: matching it outside this crate requires a
/// wildcard arm, so new failure modes are additive, not breaking. All payloads
/// are plain data, so equality is decidable and tests can assert on exact
/// errors.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MerosError {
    /// The referenced object does not exist in the store.
    NotFound(ObjectId),
    /// Typed access was requested for an object that is not a data object.
    NotADataObject(ObjectId),
    /// A scope operation was requested for an object that is not a scope.
    NotAScope(ObjectId),
    /// A direct-membership mutation (`add_member`/`remove_member`) was
    /// requested for a predicate-defined (dynamic) scope. Its members are
    /// computed by its predicate at every query; there is no stored member
    /// set to edit, and the predicate stays the single source of truth.
    PredicateDefinedMembership(ObjectId),
    /// A dynamic scope was queried while it was already being resolved: a
    /// predicate observed the members of the scope whose resolution is in
    /// flight (directly or through other dynamic scopes). Resolution rejects
    /// the cycle instead of recursing, so query termination holds
    /// unconditionally (`specs/scope-semantics.md`, 递归可达性与运行期环).
    DynamicResolutionCycle(ObjectId),
    /// Relation-instance access was requested for an object that is not a relation.
    NotARelation(ObjectId),
    /// The bound object's kind or registered type key differs from what the
    /// role or typed operation requires. `role` is `None` outside a binding check.
    TypeMismatch {
        object: ObjectId,
        role: Option<String>,
        expected: RoleTarget,
        actual: ActualType,
    },
    /// No type key is registered for the requested Rust type.
    UnregisteredType(String),
    /// A schema role references a type key that was never registered.
    UnregisteredTypeKey(String),
    /// The type key is already registered for a different Rust type.
    KeyConflict {
        key: String,
        existing_type: String,
        requested_type: String,
    },
    /// The Rust type is already registered under a different type key.
    TypeConflict {
        type_name: String,
        existing_key: String,
        requested_key: String,
    },
    /// No schema is registered under the given key.
    SchemaNotFound(String),
    /// A schema key was registered twice; evolve schemas by declaring a new key.
    SchemaExists(String),
    /// A schema declaration repeats a role name.
    DuplicateRole { schema: String, role: String },
    /// A relation instance binds a role the schema does not declare.
    UnknownRole { schema: String, role: String },
    /// An algebraic annotation is incompatible with the schema's role
    /// structure: the schema already carries an annotation, the annotation
    /// names one role twice, or it does not cover a schema declaring exactly
    /// two distinct roles. `reason` pins which structural rule fired; the
    /// attempted role pair rides along for exact-match assertions.
    IncompatibleAnnotation {
        schema: String,
        r_from: String,
        r_to: String,
        reason: AnnotationReason,
    },
    /// The same `(role, object)` pair is bound twice in one instance; Set
    /// semantics admit each pair at most once and reject repeats at write
    /// time instead of silently deduplicating.
    DuplicateBinding { role: String, object: ObjectId },
    /// A required role has no binding in the instance.
    MissingRole { schema: String, role: String },
    /// A role's binding count violates its multiplicity.
    MultiplicityViolation {
        schema: String,
        role: String,
        expected: Multiplicity,
        actual: usize,
    },
    /// Removal was refused because other structures reference the object.
    Referenced {
        object: ObjectId,
        blockers: Vec<ObjectId>,
    },
    /// A schema declares no roles; a relation instance needs at least one role.
    EmptySchema(String),
    /// A registration key or role name is empty.
    EmptyKey(&'static str),
    /// Invalid derivation inputs or a plan that fails the requested closure contract.
    InvalidDerivationPlan {
        stage: DerivationStage,
        /// Zero-based within the plan. Absent for missing edges and direct writes.
        product_index: Option<usize>,
        reason: DerivationReason,
    },
    /// A checked reservation failed before the write was applied. The purpose
    /// of the allocation can be recorded and replayed without allocating.
    AllocationFailed(&'static str),
}

impl fmt::Display for MerosError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "object {id} not found"),
            Self::NotADataObject(id) => write!(f, "object {id} is not a data object"),
            Self::NotAScope(id) => write!(f, "object {id} is not a scope"),
            Self::PredicateDefinedMembership(id) => write!(
                f,
                "scope {id} has predicate-defined membership; its computed member \
                 set cannot be edited directly"
            ),
            Self::DynamicResolutionCycle(id) => write!(
                f,
                "dynamic scope {id} was queried during its own resolution: a \
                 predicate observed the members of the scope being resolved"
            ),
            Self::NotARelation(id) => write!(f, "object {id} is not a relation instance"),
            Self::TypeMismatch {
                object,
                role,
                expected,
                actual,
            } => {
                write!(f, "object {object}")?;
                if let Some(role) = role {
                    write!(f, " of role '{role}'")?;
                }
                write!(f, " expected {expected}, found {actual}")
            }
            Self::UnregisteredType(name) => {
                write!(f, "rust type '{name}' has no registered type key")
            }
            Self::UnregisteredTypeKey(key) => write!(f, "type key '{key}' is not registered"),
            Self::KeyConflict {
                key,
                existing_type,
                requested_type,
            } => write!(
                f,
                "type key '{key}' is already registered for '{existing_type}', \
                 so it cannot be registered for '{requested_type}'"
            ),
            Self::TypeConflict {
                type_name,
                existing_key,
                requested_key,
            } => write!(
                f,
                "'{type_name}' is already registered as '{existing_key}', \
                 so it cannot be registered as '{requested_key}'"
            ),
            Self::SchemaNotFound(key) => write!(f, "schema '{key}' is not registered"),
            Self::SchemaExists(key) => {
                write!(f, "schema '{key}' is already registered")
            }
            Self::DuplicateRole { schema, role } => {
                write!(f, "schema '{schema}' declares role '{role}' more than once")
            }
            Self::UnknownRole { schema, role } => {
                write!(f, "schema '{schema}' does not declare role '{role}'")
            }
            // The P1-3 closed set holds exactly one annotation variant; a
            // future frozen round that adds one revisits this arm.
            Self::IncompatibleAnnotation {
                schema,
                r_from,
                r_to,
                reason,
            } => write!(
                f,
                "algebraic annotation Transitive('{r_from}', '{r_to}') is \
                 incompatible with schema '{schema}': {reason}"
            ),
            Self::DuplicateBinding { role, object } => {
                write!(f, "role '{role}' already binds object {object}")
            }
            Self::MissingRole { schema, role } => write!(
                f,
                "instance of schema '{schema}' is missing required role '{role}'"
            ),
            Self::MultiplicityViolation {
                schema,
                role,
                expected,
                actual,
            } => write!(
                f,
                "role '{role}' of schema '{schema}' expects {expected} binding(s), got {actual}"
            ),
            Self::Referenced { object, blockers } => {
                let joined = blockers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(f, "object {object} is still referenced by: {joined}")
            }
            Self::EmptySchema(key) => {
                write!(f, "schema '{key}' declares no roles")
            }
            Self::EmptyKey(what) => write!(f, "{what} must not be empty"),
            Self::InvalidDerivationPlan {
                stage,
                product_index,
                reason,
            } => {
                write!(f, "derivation rejected during {stage}")?;
                if let Some(index) = product_index {
                    write!(f, " at product index {index}")?;
                }
                write!(f, ": {reason}")
            }
            Self::AllocationFailed(purpose) => write!(f, "allocation failed for {purpose}"),
        }
    }
}

impl core::error::Error for MerosError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::id::ObjectId;
    use alloc::vec;

    #[test]
    fn diagnostics_keep_identifiers_and_all_blockers() {
        let [id, a, b] = [7, 3, 5].map(|n| ObjectId::from_raw(n).unwrap());
        // Match whole decimal IDs independently of the surrounding language.
        let has_id = |text: &str, key: ObjectId| {
            text.split(|c: char| !c.is_ascii_digit())
                .any(|digits| digits.parse() == Ok(key.as_raw()))
        };
        for error in [
            MerosError::NotFound(id),
            MerosError::NotADataObject(id),
            MerosError::NotAScope(id),
            MerosError::NotARelation(id),
            MerosError::PredicateDefinedMembership(id),
            MerosError::DynamicResolutionCycle(id),
        ] {
            assert!(has_id(&error.to_string(), id), "{error}");
        }
        let err = MerosError::Referenced {
            object: id,
            blockers: vec![a, b],
        };
        let message = err.to_string();
        for key in [id, a, b] {
            assert!(has_id(&message, key));
        }
        let message = MerosError::TypeMismatch {
            object: id,
            role: Some("actor".into()),
            expected: RoleTarget::Data("person".into()),
            actual: ActualType::Data(Some("group".into())),
        }
        .to_string();
        assert!(has_id(&message, id));
        for context in ["actor", "person", "group"] {
            assert!(message.contains(context));
        }
    }
}
