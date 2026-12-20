//! Default indexed query engine implementing the public QueryEngine contract.
//!
//! `IndexedQuery` drives the read-only store primitives
//! (`relations_of`, `involving_role`, deterministic object enumeration) so the
//! observable results follow the Query standard independently of the concrete
//! Store backend.

use alloc::{borrow::ToOwned, collections::BTreeSet, string::String, vec::Vec};

use crate::query::QueryEngine;
use crate::relation::{equivalent_groups, group_bindings};
use crate::store::StoreRead;
use crate::types::{MerosError, ObjectId};

/// Default query engine.
#[derive(Clone, Copy, Debug, Default)]
pub struct IndexedQuery;

impl<S: StoreRead + ?Sized> QueryEngine<S> for IndexedQuery {
    fn relations_of(&self, store: &S, schema_key: &str) -> Result<Vec<ObjectId>, MerosError> {
        Ok(store.relations_of(schema_key)?.collect())
    }

    fn involving(
        &self,
        store: &S,
        schema_key: &str,
        object: ObjectId,
    ) -> Result<Vec<ObjectId>, MerosError> {
        let Some(schema) = store.schema(schema_key) else {
            return Err(MerosError::SchemaNotFound(schema_key.to_owned()));
        };
        if !store.exists(object) {
            return Err(MerosError::NotFound(object));
        }
        let mut out = BTreeSet::new();
        for role in schema.roles() {
            out.extend(store.involving_role(schema_key, role.name(), object)?);
        }
        Ok(out.into_iter().collect())
    }

    fn involving_role(
        &self,
        store: &S,
        schema_key: &str,
        role: &str,
        object: ObjectId,
    ) -> Result<Vec<ObjectId>, MerosError> {
        let Some(schema) = store.schema(schema_key) else {
            return Err(MerosError::SchemaNotFound(schema_key.to_owned()));
        };
        if !schema.roles().iter().any(|spec| spec.name() == role) {
            return Err(MerosError::UnknownRole {
                schema: schema_key.to_owned(),
                role: role.to_owned(),
            });
        }
        if !store.exists(object) {
            return Err(MerosError::NotFound(object));
        }
        Ok(store.involving_role(schema_key, role, object)?.collect())
    }

    fn involving_any(
        &self,
        store: &S,
        schema_key: &str,
        objects: &[ObjectId],
    ) -> Result<Vec<ObjectId>, MerosError> {
        let mut out = BTreeSet::new();
        for &object in objects {
            for id in self.involving(store, schema_key, object)? {
                out.insert(id);
            }
        }
        Ok(out.into_iter().collect())
    }

    fn find_equivalent(
        &self,
        store: &S,
        schema_key: &str,
        query: &[(&str, ObjectId)],
    ) -> Result<Option<ObjectId>, MerosError> {
        let Some(schema) = store.schema(schema_key) else {
            return Err(MerosError::SchemaNotFound(schema_key.to_owned()));
        };
        for &(role, object) in query {
            if !schema.roles().iter().any(|spec| spec.name() == role) {
                return Err(MerosError::UnknownRole {
                    schema: schema_key.to_owned(),
                    role: role.to_owned(),
                });
            }
            if !store.exists(object) {
                return Err(MerosError::NotFound(object));
            }
        }
        let query_groups = group_bindings(query.iter().copied());
        for id in store.relations_of(schema_key)? {
            let groups = group_bindings(store.bindings_of(id)?);
            if equivalent_groups(&groups, &query_groups) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    fn bindings_of(&self, store: &S, id: ObjectId) -> Result<Vec<(String, ObjectId)>, MerosError> {
        Ok(store
            .bindings_of(id)?
            .map(|(role, object)| (role.to_owned(), object))
            .collect())
    }

    fn objects_of_type(&self, store: &S, type_key: &str) -> Vec<ObjectId> {
        store
            .object_ids()
            .into_iter()
            .filter(|id| store.type_key_of(*id) == Some(type_key))
            .collect()
    }
}

impl crate::types::CapabilityProvider for IndexedQuery {
    fn capability() -> crate::types::Capability {
        crate::types::Capability {
            standard: "Meros Query Standard",
            version: "1.0",
            profiles: &["query.base", "query.indexed"],
        }
    }
}
