//! Relation model contracts, binding validation helpers and content equivalence semantics.

use alloc::{
    borrow::ToOwned,
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};

use crate::object::ObjectRead;
use crate::provenance::Provenance;
use crate::types::{MerosError, ObjectId, RelationId};

/// One named-role binding pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// Role name declared by the instance's schema.
    pub role: String,
    /// Bound object identity.
    pub object: ObjectId,
}

/// Owned relation record value used by state contracts and adapters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationRecord {
    /// Registered schema key.
    pub schema_key: String,
    /// Named-role bindings in deterministic storage order.
    pub bindings: Vec<(String, ObjectId)>,
    /// Explicit origin tag.
    pub provenance: Provenance,
}

/// Group binding pairs by role into sets (order-insensitive set semantics).
pub fn group_bindings<'a>(
    bindings: impl IntoIterator<Item = (&'a str, ObjectId)>,
) -> BTreeMap<&'a str, BTreeSet<ObjectId>> {
    let mut groups: BTreeMap<&'a str, BTreeSet<ObjectId>> = BTreeMap::new();
    for (role, object) in bindings {
        groups.entry(role).or_default().insert(object);
    }
    groups
}

/// Compare two role-grouped binding maps by set semantics.
pub fn equivalent_groups(
    a: &BTreeMap<&str, BTreeSet<ObjectId>>,
    b: &BTreeMap<&str, BTreeSet<ObjectId>>,
) -> bool {
    a.len() == b.len()
        && b.iter()
            .all(|(role, objects)| a.get(*role).is_some_and(|set| set == objects))
}

/// Read-only relation contract implemented by state backends.
pub trait RelationRead: ObjectRead {
    /// Relation instances of a schema in deterministic id order.
    fn relations_of<'a>(
        &'a self,
        schema_key: &'a str,
    ) -> Result<impl Iterator<Item = ObjectId> + 'a, MerosError>;
    /// Instances binding an object under a role, ascending id order.
    fn involving_role<'a>(
        &'a self,
        schema_key: &'a str,
        role: &'a str,
        object: ObjectId,
    ) -> Result<impl Iterator<Item = ObjectId> + 'a, MerosError>;
    /// Binding pairs in insertion order, with role names borrowed from this read view.
    fn bindings_of(
        &self,
        id: ObjectId,
    ) -> Result<impl Iterator<Item = (&str, ObjectId)> + '_, MerosError>;
    /// Borrow the same bindings and origin together from one read view.
    /// Backends may share a single lookup for both fields.
    fn bindings_with_provenance(
        &self,
        id: ObjectId,
    ) -> Result<(Provenance, impl Iterator<Item = (&str, ObjectId)> + '_), MerosError> {
        let bindings = self.bindings_of(id)?;
        let origin = self.provenance_of(id).ok_or(MerosError::NotFound(id))?;
        Ok((origin, bindings))
    }
    /// Full relation record reconstructed from contract reads.
    fn relation_record(&self, id: ObjectId) -> Result<RelationRecord, MerosError> {
        if !self.exists(id) {
            return Err(MerosError::NotFound(id));
        }
        let schema_key = self
            .relation_schema_of(id)
            .ok_or(MerosError::NotARelation(id))?
            .to_owned();
        let (provenance, bindings) = self.bindings_with_provenance(id)?;
        let bindings = bindings
            .map(|(role, object)| (role.to_owned(), object))
            .collect();
        Ok(RelationRecord {
            schema_key,
            bindings,
            provenance,
        })
    }
    /// Relation identity as typed id.
    fn relation_id(&self, id: ObjectId) -> Result<RelationId, MerosError> {
        if self.relation_schema_of(id).is_some() {
            Ok(RelationId::from_object_id(id))
        } else if self.exists(id) {
            Err(MerosError::NotARelation(id))
        } else {
            Err(MerosError::NotFound(id))
        }
    }
}
