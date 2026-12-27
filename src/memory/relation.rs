//! Relation instances and their queries.

use alloc::{
    borrow::ToOwned,
    collections::{BTreeMap, BTreeSet},
};

use crate::memory::object::{ObjectData, ObjectMapLookup, RelationData};
use crate::memory::store::Store;
use crate::provenance::Provenance;
use crate::relation::{equivalent_groups, group_bindings};
use crate::types::{MerosError, ObjectId, RelationId};

impl Store {
    /// Create a relation instance: a schema key, named-role bindings to
    /// existing objects, and an explicit provenance tag.
    ///
    /// Bindings are an ordered slice of `(role, object)` pairs interpreted as
    /// a set per role: the same role may repeat only with distinct objects,
    /// and repeating one object under a role is rejected with
    /// [`MerosError::DuplicateBinding`] instead of being silently deduplicated.
    /// Every check - registered schema, existing bound objects, declared roles,
    /// role targets, duplicate pairs, multiplicities - runs before anything is
    /// written, so a rejected instance leaves the store unchanged (AC-07).
    /// Provenance is a required parameter because it cannot be derived: see
    /// `specs/relation-semantics.md`.
    pub fn insert_relation(
        &mut self,
        schema_key: &str,
        bindings: &[(&str, ObjectId)],
        provenance: Provenance,
    ) -> Result<RelationId, MerosError> {
        let id = self.insert_relation_inner(schema_key, bindings, provenance, |_, _| Ok(()))?;
        self.advance_revision();
        Ok(RelationId::from_object_id(id))
    }

    /// Validate-and-apply half of [`insert_relation`](Self::insert_relation),
    /// minus the revision step (transactions advance once per commit). Every
    /// check runs before the id is issued, so a rejected instance never
    /// consumes one and leaves the store unchanged (AC-07).
    pub(crate) fn insert_relation_inner(
        &mut self,
        schema_key: &str,
        bindings: &[(&str, ObjectId)],
        provenance: Provenance,
        before_insert: impl FnOnce(&Store, &crate::schema::SchemaDef) -> Result<(), MerosError>,
    ) -> Result<ObjectId, MerosError> {
        let definition = self
            .schemas
            .get(schema_key)
            .ok_or_else(|| MerosError::SchemaNotFound(schema_key.to_owned()))?;
        let objects = ObjectMapLookup(&self.objects);
        #[cfg(feature = "fallible-writes")]
        let resolved = {
            let mut output = alloc::vec::Vec::new();
            if output.try_reserve_exact(bindings.len()).is_err() {
                // Keep the original schema error for invalid requests.
                definition.validate(bindings, &objects, &self.schemas)?;
                return Err(MerosError::AllocationFailed("relation bindings"));
            }
            definition.resolve_bindings_into(bindings, &objects, &self.schemas, &mut output)?;
            output
        };
        #[cfg(not(feature = "fallible-writes"))]
        let resolved = definition.resolve_bindings(bindings, &objects, &self.schemas)?;
        let stored = RelationData {
            bindings: resolved,
            schema_key: definition.shared_key(),
            provenance,
        };
        if !self.transaction_active {
            self.require_revision_headroom();
        }
        before_insert(self, definition)?;
        let id = self.allocate_id();
        self.indexes
            .relation_inserted(id, &stored.schema_key, &stored.bindings);
        self.objects.insert(id, ObjectData::Relation(stored));
        Ok(id)
    }

    fn require_schema(&self, schema_key: &str) -> Result<(), MerosError> {
        if self.schemas.contains_key(schema_key) {
            Ok(())
        } else {
            Err(MerosError::SchemaNotFound(schema_key.to_owned()))
        }
    }

    /// Enumerate the instances of a schema in ascending ID order. Fails with
    /// [`MerosError::SchemaNotFound`] for unregistered keys — the same strict
    /// contract as [`bindings_of`](Self::bindings_of) and the scope queries.
    pub fn relations_of<'a>(
        &'a self,
        schema_key: &'a str,
    ) -> Result<impl Iterator<Item = ObjectId> + 'a, MerosError> {
        self.require_schema(schema_key)?;
        Ok(self.indexes.instances_of(schema_key))
    }

    /// The instances of a schema that bind `object` in any role — the basic
    /// lookup relations are queried by participation. Traversal and joins are
    /// compositions of this primitive with [`relations_of`](Self::relations_of)
    /// and [`bindings_of`](Self::bindings_of); the core ships no traversal engine.
    ///
    /// Fails with [`MerosError::SchemaNotFound`] for unregistered keys and
    /// [`MerosError::NotFound`] for unknown objects. Candidates come from the
    /// store's secondary index over relation bindings; each matching instance
    /// is reported exactly once, in id order.
    pub fn involving<'a>(
        &'a self,
        schema_key: &'a str,
        object: ObjectId,
    ) -> Result<impl Iterator<Item = ObjectId> + 'a, MerosError> {
        self.require_schema(schema_key)?;
        if !self.objects.contains_key(&object) {
            return Err(MerosError::NotFound(object));
        }
        // The index keeps all roles of one instance adjacent.
        let mut previous = None;
        Ok(self
            .indexes
            .participations(object, schema_key, None)
            .map(|participation| participation.instance)
            .filter(move |&id| previous.replace(id) != Some(id)))
    }

    /// The instances of a schema that bind `object` in the given role. A
    /// role-aware projection: only bindings under `role` count, so callers do
    /// not have to re-filter [`bindings_of`](Self::bindings_of) output by
    /// hand. Fails with [`MerosError::SchemaNotFound`] for unregistered keys,
    /// [`MerosError::UnknownRole`] for roles the schema does not declare, and
    /// [`MerosError::NotFound`] for unknown objects.
    pub fn involving_role<'a>(
        &'a self,
        schema_key: &'a str,
        role: &'a str,
        object: ObjectId,
    ) -> Result<impl Iterator<Item = ObjectId> + 'a, MerosError> {
        let definition = self
            .schemas
            .get(schema_key)
            .ok_or_else(|| MerosError::SchemaNotFound(schema_key.to_owned()))?;
        if !definition.roles().iter().any(|spec| spec.name() == role) {
            return Err(MerosError::UnknownRole {
                schema: schema_key.to_owned(),
                role: role.to_owned(),
            });
        }
        if !self.objects.contains_key(&object) {
            return Err(MerosError::NotFound(object));
        }
        // Under one role an instance binds each object at most once (Set
        // semantics), so participations are already distinct and id-ordered.
        Ok(self
            .indexes
            .participations(object, schema_key, Some(role))
            .map(|participation| participation.instance))
    }

    /// The instances of a schema that bind any of `objects` in any role.
    /// Fails with [`MerosError::SchemaNotFound`] for unregistered keys and
    /// reports the first unknown object as [`MerosError::NotFound`].
    pub fn involving_any<'a>(
        &'a self,
        schema_key: &'a str,
        objects: &'a [ObjectId],
    ) -> Result<impl Iterator<Item = ObjectId> + 'a, MerosError> {
        self.require_schema(schema_key)?;
        for &object in objects {
            if !self.objects.contains_key(&object) {
                return Err(MerosError::NotFound(object));
            }
        }
        let mut ids: BTreeSet<ObjectId> = BTreeSet::new();
        for &object in objects {
            ids.extend(
                self.indexes
                    .participations(object, schema_key, None)
                    .map(|participation| participation.instance),
            );
        }
        Ok(ids.into_iter())
    }

    /// The first instance of a schema whose bindings are content-equivalent to
    /// the given `(role, object)` pairs. Equivalence follows Set semantics:
    /// both sides are grouped by role into object sets, so binding order never
    /// affects the result and repeated pairs in the query collapse naturally.
    /// Two instances with identical schemas and bindings are never merged
    /// automatically (Open Design Problem 10.3); this is the lookup a caller
    /// uses to decide whether to reuse one, returning the first match in
    /// deterministic id order. `Ok(None)` means the query is legal but no
    /// instance matches; validation mirrors [`involving_role`](Self::involving_role):
    /// unregistered schema -> [`MerosError::SchemaNotFound`], undeclared role
    /// -> [`MerosError::UnknownRole`], unknown object -> [`MerosError::NotFound`].
    pub fn find_equivalent(
        &self,
        schema_key: &str,
        bindings: &[(&str, ObjectId)],
    ) -> Result<Option<ObjectId>, MerosError> {
        Ok(self.equivalent_instances(schema_key, bindings)?.next())
    }

    /// All matches in instance order. Callers that manage a unique pair
    /// can check for a second match without materializing either adjacency.
    pub fn equivalent_instances<'a>(
        &'a self,
        schema_key: &'a str,
        bindings: &[(&'a str, ObjectId)],
    ) -> Result<impl Iterator<Item = ObjectId> + 'a + use<'a>, MerosError> {
        let definition = self
            .schemas
            .get(schema_key)
            .ok_or_else(|| MerosError::SchemaNotFound(schema_key.to_owned()))?;
        // Validate the query item by item in query order before matching.
        let mut query: BTreeMap<&str, BTreeSet<ObjectId>> = BTreeMap::new();
        for &(role, object) in bindings {
            if !definition.roles().iter().any(|spec| spec.name() == role) {
                return Err(MerosError::UnknownRole {
                    schema: schema_key.to_owned(),
                    role: role.to_owned(),
                });
            }
            if !self.objects.contains_key(&object) {
                return Err(MerosError::NotFound(object));
            }
            query.entry(role).or_default().insert(object);
        }
        // Every equivalent instance occurs at every endpoint. Probe the
        // smallest adjacency in identity order, checking all roles on each
        // candidate. This avoids copying a hub's entire participation set.
        let pivot = bindings
            .iter()
            .min_by_key(|(_, id)| self.indexes.participation_count(*id))
            .copied();
        let candidates = pivot
            .into_iter()
            .flat_map(move |(role, id)| {
                self.indexes
                    .participations(id, schema_key, Some(role))
                    .map(|p| p.instance)
            })
            .chain(
                pivot
                    .is_none()
                    .then(|| self.indexes.instances_of(schema_key))
                    .into_iter()
                    .flatten(),
            );
        Ok(candidates.filter(move |id| match self.objects.get(id) {
            Some(ObjectData::Relation(relation)) => {
                if query.len() == 2
                    && relation.bindings.len() == 2
                    && query.values().all(|ids| ids.len() == 1)
                    && relation.bindings[0].0 != relation.bindings[1].0
                {
                    return relation.bindings.iter().all(|(role, id)| {
                        query.get(role.as_ref()).is_some_and(|ids| ids.contains(id))
                    });
                }
                let groups = group_bindings(
                    relation
                        .bindings
                        .iter()
                        .map(|(role, object)| (role.as_ref(), *object)),
                );
                equivalent_groups(&groups, &query)
            }
            _ => false,
        }))
    }

    /// Read an instance's bindings in insertion order.
    pub fn bindings_of(
        &self,
        id: ObjectId,
    ) -> Result<impl Iterator<Item = (&str, ObjectId)> + '_, MerosError> {
        self.bindings_with_provenance(id)
            .map(|(_, bindings)| bindings)
    }

    pub(crate) fn bindings_with_provenance(
        &self,
        id: ObjectId,
    ) -> Result<(Provenance, impl Iterator<Item = (&str, ObjectId)> + '_), MerosError> {
        match self.objects.get(&id) {
            Some(ObjectData::Relation(relation)) => Ok((
                relation.provenance,
                relation
                    .bindings
                    .iter()
                    .map(|(role, object)| (role.as_ref(), *object)),
            )),
            Some(_) => Err(MerosError::NotARelation(id)),
            None => Err(MerosError::NotFound(id)),
        }
    }
}

impl Store {
    /// Declare a relation whose roles each require exactly one typed data object.
    ///
    /// Each pair names a role and the type key previously registered for it.
    /// Use [`Store::register_schema`] for optional or repeated roles, scopes,
    /// or references to other relations. Both paths share all validation.
    pub fn register_data_relation<'a>(
        &mut self,
        key: &str,
        roles: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<crate::SchemaId, MerosError> {
        self.register_schema(
            key,
            roles.into_iter().map(|(role, ty)| {
                (
                    role,
                    crate::RoleTarget::Data(ty.into()),
                    crate::Multiplicity::ExactlyOne,
                )
            }),
        )
    }

    /// Follow a named role to another role, keeping the identity of every match.
    ///
    /// Each pair contains the relation ID and one object in the output role.
    /// Parallel instances stay distinct. Results follow relation ID order,
    /// then binding order. Missing optional outputs contribute no pairs.
    /// Unknown schemas, roles or starting objects return errors even when
    /// there are no matching relations. Use [`Store::involving_role`] if you
    /// also need instances without an output binding.
    pub fn related<'a>(
        &'a self,
        start: ObjectId,
        schema: &'a str,
        input: &'a str,
        output: &'a str,
    ) -> Result<impl Iterator<Item = (RelationId, ObjectId)> + 'a, MerosError> {
        let instances = self.involving_role(schema, input, start)?;
        if !self.schemas[schema]
            .roles()
            .iter()
            .any(|spec| spec.name() == output)
        {
            return Err(MerosError::UnknownRole {
                schema: schema.to_owned(),
                role: output.to_owned(),
            });
        }
        Ok(instances.flat_map(move |id| {
            self.bindings_of(id)
                .expect("a participation in this read view identifies a live relation")
                .filter(move |(role, _)| *role == output)
                .map(move |(_, object)| (RelationId::from_object_id(id), object))
        }))
    }
}
