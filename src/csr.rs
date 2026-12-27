//! Meros CSR v1 state codec implementation.

use alloc::{
    borrow::ToOwned,
    collections::{BTreeMap, BTreeSet},
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};

use crate::codec::{
    CodecError, CodecObject, CodecRegistry, CodecState, CodecStateData, DecodedCodecState,
    StateCodec, check_object_ids, checked_counters,
};
use crate::derivation::Lineage;
use crate::object::TypeRegistry;
use crate::provenance::Provenance;
use crate::schema::{AlgebraicAnnotation, Multiplicity, RoleSpec, RoleTarget, SchemaDef};
use crate::types::{ObjectId, Revision, SchemaId, StoreId, TypeKey};

pub const FORMAT_VERSION: u32 = 1;

/// Maximum accepted/emitted CSR stream size in bytes (resource budget).
pub const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;
/// Maximum length of a UTF-8 string field (store id, type key, schema/role names).
pub const MAX_STRING_BYTES: usize = 256 * 1024;
/// Maximum length of one encoded payload field in bytes.
pub const MAX_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of elements in any decoded sequence/count field.
pub const MAX_SEQUENCE_ITEMS: usize = 1_000_000;

const MAGIC: &[u8; 8] = b"MEROSCSR";
const KIND_DATA: u8 = 1;
const KIND_SCOPE: u8 = 2;
const KIND_RELATION: u8 = 3;
const KIND_DYNAMIC: u8 = 4;
const TARGET_ANY: u8 = 0;
const TARGET_DATA: u8 = 1;
const TARGET_ANY_SCOPE: u8 = 2;
const TARGET_ANY_RELATION: u8 = 3;
const TARGET_RELATION_OF: u8 = 4;
const MULT_EXACTLY_ONE: u8 = 1;
const MULT_AT_MOST_ONE: u8 = 2;
const MULT_ZERO_OR_MORE: u8 = 3;
const MULT_ONE_OR_MORE: u8 = 4;
const ALGEBRA_NONE: u8 = 0;
const ALGEBRA_TRANSITIVE: u8 = 1;
const PROV_DECLARED: u8 = 1;
const PROV_OBSERVED: u8 = 2;
const PROV_DERIVED: u8 = 3;
const PROV_REALIZED: u8 = 4;

/// Official CSR v1 codec implementation.
#[derive(Clone, Copy, Debug, Default)]
pub struct CsrCodec;

impl CsrCodec {
    /// Encode a store using the CSR v1 format.
    pub fn encode_store(
        &self,
        store_id: &StoreId,
        state: &dyn CodecState,
        revision: Revision,
        registry: &CodecRegistry,
    ) -> Result<Vec<u8>, CodecError> {
        if state.transaction_active() {
            return Err(CodecError::TransactionActive);
        }
        let revision_raw = revision.as_u64();
        let next_id = checked_counters(revision_raw, state.next_id_raw())?;
        let objects = state.codec_objects();
        check_object_ids(&objects, next_id)?;
        for (id, object) in &objects {
            if matches!(object, CodecObject::Dynamic) {
                return Err(CodecError::DynamicScopeNotPersistable(*id));
            }
        }
        let type_keys = state.type_keys();
        for key in &type_keys {
            registry.check_type_binding(key, state.type_id_for_key(key))?;
        }
        let schemas = state.schema_defs();
        let lineages = state.codec_lineages();

        let mut writer = Writer::new();
        writer.raw(MAGIC);
        writer.u32(FORMAT_VERSION);
        writer.bytes_limited(store_id.as_bytes(), "store_id", MAX_STRING_BYTES)?;
        writer.u64(revision_raw);
        writer.u64(next_id.get());
        writer.count(type_keys.len())?;
        for key in &type_keys {
            writer.str(key)?;
        }
        writer.count(schemas.len())?;
        for (key, definition) in &schemas {
            writer.str(key)?;
            writer.count(definition.roles().len())?;
            for role in definition.roles() {
                writer.str(role.name())?;
                match role.target() {
                    RoleTarget::Any => writer.u8(TARGET_ANY),
                    RoleTarget::Data(type_key) => {
                        writer.u8(TARGET_DATA);
                        writer.str(type_key.as_str())?;
                    }
                    RoleTarget::AnyScope => writer.u8(TARGET_ANY_SCOPE),
                    RoleTarget::AnyRelation => writer.u8(TARGET_ANY_RELATION),
                    RoleTarget::RelationOf(schema) => {
                        writer.u8(TARGET_RELATION_OF);
                        writer.str(schema.as_str())?;
                    }
                }
                let multiplicity = match role.multiplicity() {
                    Multiplicity::ExactlyOne => MULT_EXACTLY_ONE,
                    Multiplicity::AtMostOne => MULT_AT_MOST_ONE,
                    Multiplicity::ZeroOrMore => MULT_ZERO_OR_MORE,
                    Multiplicity::OneOrMore => MULT_ONE_OR_MORE,
                };
                writer.u8(multiplicity);
            }
            match definition.algebra() {
                None => writer.u8(ALGEBRA_NONE),
                Some(AlgebraicAnnotation::Transitive { r_from, r_to }) => {
                    writer.u8(ALGEBRA_TRANSITIVE);
                    writer.str(r_from)?;
                    writer.str(r_to)?;
                }
            }
        }
        writer.count(objects.len())?;
        for (id, object) in &objects {
            writer.u64(id.as_raw());
            match object {
                CodecObject::Data {
                    type_key,
                    payload,
                    provenance,
                } => {
                    writer.u8(KIND_DATA);
                    writer.u8(provenance_tag(*provenance));
                    writer.str(type_key.as_str())?;
                    let (version, encoded) =
                        registry.encode_payload(type_key.as_str(), payload.as_ref())?;
                    writer.u32(version);
                    writer.bytes_limited(&encoded, "payload", MAX_PAYLOAD_BYTES)?;
                }
                CodecObject::Scope {
                    members,
                    provenance,
                } => {
                    writer.u8(KIND_SCOPE);
                    writer.u8(provenance_tag(*provenance));
                    writer.count(members.len())?;
                    for member in members {
                        writer.u64(member.as_raw());
                    }
                }
                CodecObject::Relation {
                    schema_key,
                    bindings,
                    provenance,
                } => {
                    writer.u8(KIND_RELATION);
                    writer.u8(provenance_tag(*provenance));
                    writer.str(schema_key)?;
                    writer.count(bindings.len())?;
                    for (role, object) in bindings {
                        writer.str(role)?;
                        writer.u64(object.as_raw());
                    }
                }
                CodecObject::Dynamic => unreachable!("dynamic scopes rejected before encoding"),
            }
        }
        writer.count(lineages.len())?;
        for (product, lineage) in &lineages {
            writer.u64(product.as_raw());
            match lineage.rule() {
                AlgebraicAnnotation::Transitive { r_from, r_to } => {
                    writer.u8(ALGEBRA_TRANSITIVE);
                    writer.str(r_from)?;
                    writer.str(r_to)?;
                }
            }
            writer.count(lineage.inputs().len())?;
            for input in lineage.inputs() {
                writer.u64(input.as_raw());
            }
            writer.u64(lineage.produced_at().as_u64());
        }
        if writer.bytes.len() > MAX_STREAM_BYTES {
            return Err(CodecError::ResourceLimit {
                kind: "stream",
                limit: MAX_STREAM_BYTES as u64,
            });
        }
        Ok(writer.bytes)
    }

    /// Decode and validate CSR v1 bytes.
    pub fn decode_store(
        &self,
        bytes: &[u8],
        registry: &CodecRegistry,
    ) -> Result<DecodedCodecState, CodecError> {
        if bytes.len() > MAX_STREAM_BYTES {
            return Err(CodecError::ResourceLimit {
                kind: "stream",
                limit: MAX_STREAM_BYTES as u64,
            });
        }
        let mut reader = Reader::new(bytes);
        let magic = reader.take(MAGIC.len())?;
        if magic != MAGIC {
            return Err(CodecError::InvalidFormat("bad magic"));
        }
        let version = reader.u32()?;
        if version != FORMAT_VERSION {
            return Err(CodecError::UnsupportedFormatVersion(version));
        }
        let store_id = StoreId::new(reader.bytes_limited("store_id", MAX_STRING_BYTES)?)?;
        let revision_raw = reader.u64()?;
        let next_id_raw = reader.u64()?;
        checked_counters(revision_raw, next_id_raw)?;

        let type_count = reader.count("type_keys")?;
        let mut type_keys = BTreeMap::new();
        for _ in 0..type_count {
            let key = reader.str()?;
            if key.is_empty() {
                return Err(CodecError::InvalidFormat("empty type key declaration"));
            }
            if type_keys
                .insert(key.to_owned(), TypeKey::new(key))
                .is_some()
            {
                return Err(CodecError::DuplicateTypeKey(key.to_owned()));
            }
        }

        let schema_count = reader.count("schemas")?;
        let mut schema_defs: BTreeMap<String, SchemaDef> = BTreeMap::new();
        // Only declared names are shared. Unknown names still reach normal
        // semantic validation in the same order as other invalid bindings.
        let mut names = BTreeSet::<Arc<str>>::new();
        for _ in 0..schema_count {
            let key = reader.string()?;
            if key.is_empty() || schema_defs.contains_key(&key) {
                return Err(CodecError::InvalidSchema {
                    key,
                    reason: "empty or duplicate schema key",
                });
            }
            let role_count = reader.count("roles")?;
            names.insert(Arc::from(key.as_str()));
            if role_count == 0 {
                return Err(CodecError::InvalidSchema {
                    key,
                    reason: "schema declares no roles",
                });
            }
            let mut roles = Vec::new();
            let mut seen_roles: BTreeSet<String> = BTreeSet::new();
            for _ in 0..role_count {
                let role_name = reader.str()?;
                if role_name.is_empty() || !seen_roles.insert(role_name.to_owned()) {
                    return Err(CodecError::InvalidSchema {
                        key,
                        reason: "empty or duplicate role name",
                    });
                }
                let target = match reader.u8()? {
                    TARGET_ANY => RoleTarget::Any,
                    TARGET_DATA => RoleTarget::Data(TypeKey::new(reader.str()?)),
                    TARGET_ANY_SCOPE => RoleTarget::AnyScope,
                    TARGET_ANY_RELATION => RoleTarget::AnyRelation,
                    TARGET_RELATION_OF => RoleTarget::RelationOf(SchemaId::new(reader.str()?)),
                    tag => {
                        return Err(CodecError::UnknownTag {
                            kind: "role target",
                            tag,
                        });
                    }
                };
                let multiplicity = match reader.u8()? {
                    MULT_EXACTLY_ONE => Multiplicity::ExactlyOne,
                    MULT_AT_MOST_ONE => Multiplicity::AtMostOne,
                    MULT_ZERO_OR_MORE => Multiplicity::ZeroOrMore,
                    MULT_ONE_OR_MORE => Multiplicity::OneOrMore,
                    tag => {
                        return Err(CodecError::UnknownTag {
                            kind: "multiplicity",
                            tag,
                        });
                    }
                };
                let role_name: Arc<str> = Arc::from(role_name);
                names.insert(role_name.clone());
                roles.push(RoleSpec::new(role_name, target, multiplicity));
            }
            let algebra = match reader.u8()? {
                ALGEBRA_NONE => None,
                ALGEBRA_TRANSITIVE => {
                    let r_from = reader.string()?;
                    let r_to = reader.string()?;
                    Some(AlgebraicAnnotation::Transitive {
                        r_from: Arc::from(r_from),
                        r_to: Arc::from(r_to),
                    })
                }
                tag => {
                    return Err(CodecError::UnknownTag {
                        kind: "algebraic annotation",
                        tag,
                    });
                }
            };
            let mut definition = SchemaDef::new(&key, roles);
            definition.set_algebra(algebra);
            schema_defs.insert(key, definition);
        }
        validate_schemas(&schema_defs, &type_keys)?;

        let object_count = reader.count("objects")?;
        let mut objects: BTreeMap<ObjectId, CodecObject> = BTreeMap::new();
        for _ in 0..object_count {
            let raw_id = reader.u64()?;
            let id =
                ObjectId::from_raw(raw_id).ok_or(CodecError::InvalidFormat("zero object id"))?;
            if raw_id >= next_id_raw {
                return Err(CodecError::ObjectIdOutOfRange(id));
            }
            let alloc::collections::btree_map::Entry::Vacant(slot) = objects.entry(id) else {
                return Err(CodecError::DuplicateObjectId(id));
            };
            let kind = reader.u8()?;
            if kind == KIND_DYNAMIC {
                return Err(CodecError::DynamicScopeNotPersistable(id));
            }
            let provenance = parse_provenance(reader.u8()?)?;
            let object = match kind {
                KIND_DATA => {
                    let key = reader.str()?;
                    let type_key = type_keys
                        .get(key)
                        .ok_or_else(|| CodecError::MissingTypeKey(key.to_owned()))?;
                    let payload_version = reader.u32()?;
                    let payload_bytes = reader.bytes_limited("payload", MAX_PAYLOAD_BYTES)?;
                    let payload = registry.decode_payload(key, payload_version, payload_bytes)?;
                    CodecObject::Data {
                        type_key: type_key.clone(),
                        payload,
                        provenance,
                    }
                }
                KIND_SCOPE => {
                    let member_count = reader.count("scope_members")?;
                    let mut members = BTreeSet::new();
                    let mut previous: Option<u64> = None;
                    for _ in 0..member_count {
                        let raw = reader.u64()?;
                        if previous.is_some_and(|prev| raw <= prev) {
                            return Err(CodecError::InvalidFormat(
                                "scope members must be strictly ascending",
                            ));
                        }
                        previous = Some(raw);
                        let member = ObjectId::from_raw(raw)
                            .ok_or(CodecError::InvalidFormat("zero scope member id"))?;
                        members.insert(member);
                    }
                    CodecObject::Scope {
                        members,
                        provenance,
                    }
                }
                KIND_RELATION => {
                    let schema_key = reader.name(&names)?;
                    let binding_count = reader.count("relation_bindings")?;
                    let mut bindings = Vec::new();
                    for _ in 0..binding_count {
                        let role = reader.name(&names)?;
                        let raw = reader.u64()?;
                        let object = ObjectId::from_raw(raw)
                            .ok_or(CodecError::InvalidFormat("zero relation binding id"))?;
                        bindings.push((role, object));
                    }
                    CodecObject::Relation {
                        schema_key,
                        bindings,
                        provenance,
                    }
                }
                KIND_DYNAMIC => unreachable!("handled before provenance read"),
                tag => {
                    return Err(CodecError::UnknownTag {
                        kind: "object kind",
                        tag,
                    });
                }
            };
            slot.insert(object);
        }

        let mut refs = Vec::new();
        for object_data in objects.values() {
            match object_data {
                CodecObject::Scope { members, .. } => {
                    for &member in members {
                        if !objects.contains_key(&member) {
                            return Err(CodecError::DanglingReference(member));
                        }
                    }
                }
                CodecObject::Relation {
                    schema_key,
                    bindings,
                    ..
                } => {
                    let definition = schema_defs.get(schema_key.as_ref()).ok_or_else(|| {
                        CodecError::InvalidSchema {
                            key: schema_key.to_string(),
                            reason: "relation references unknown schema",
                        }
                    })?;
                    refs.clear();
                    for (role, object) in bindings {
                        if !objects.contains_key(object) {
                            return Err(CodecError::DanglingReference(*object));
                        }
                        refs.push((role.as_ref(), *object));
                    }
                    definition
                        .validate(&refs, &ObjectMapLookup(&objects), &schema_defs)
                        .map_err(CodecError::Semantic)?;
                }
                CodecObject::Data { .. } | CodecObject::Dynamic => {}
            }
        }

        let lineage_count = reader.count("lineages")?;
        let mut lineages: BTreeMap<ObjectId, Lineage> = BTreeMap::new();
        for _ in 0..lineage_count {
            let raw_product = reader.u64()?;
            let product = ObjectId::from_raw(raw_product)
                .ok_or(CodecError::InvalidFormat("zero lineage product id"))?;
            let rule = match reader.u8()? {
                ALGEBRA_TRANSITIVE => {
                    let r_from = reader.string()?;
                    let r_to = reader.string()?;
                    AlgebraicAnnotation::Transitive {
                        r_from: Arc::from(r_from),
                        r_to: Arc::from(r_to),
                    }
                }
                tag => {
                    return Err(CodecError::UnknownTag {
                        kind: "lineage rule",
                        tag,
                    });
                }
            };
            let input_count = reader.count("lineage_inputs")?;
            let mut inputs = BTreeSet::new();
            let mut previous: Option<u64> = None;
            for _ in 0..input_count {
                let raw = reader.u64()?;
                if previous.is_some_and(|prev| raw <= prev) {
                    return Err(CodecError::InvalidFormat(
                        "lineage inputs must be strictly ascending",
                    ));
                }
                previous = Some(raw);
                let input = ObjectId::from_raw(raw)
                    .ok_or(CodecError::InvalidFormat("zero lineage input id"))?;
                inputs.insert(input);
            }
            let produced_at = Revision::from_raw(reader.u64()?);
            if lineages
                .insert(product, Lineage::new(rule, inputs, produced_at))
                .is_some()
            {
                return Err(CodecError::InvalidLineage {
                    product,
                    reason: "duplicate lineage record",
                });
            }
        }
        if reader.remaining() != 0 {
            return Err(CodecError::TrailingBytes);
        }
        validate_lineages(&lineages, &objects, &schema_defs, revision_raw, next_id_raw)?;

        let mut type_registry = TypeRegistry::new();
        for key in type_keys.keys() {
            registry.bind_type_into(key, &mut type_registry)?;
        }
        Ok(DecodedCodecState {
            store_id,
            data: CodecStateData {
                revision: Revision::from_raw(revision_raw),
                next_id: next_id_raw,
                transaction_active: false,
                type_keys: type_keys.into_keys().collect(),
                schemas: schema_defs,
                objects,
                lineages,
            },
            type_registry,
        })
    }
}

impl StateCodec for CsrCodec {
    fn format_version(&self) -> u32 {
        FORMAT_VERSION
    }
    fn encode(
        &self,
        store_id: &StoreId,
        state: &dyn CodecState,
        revision: Revision,
        registry: &CodecRegistry,
    ) -> Result<Vec<u8>, CodecError> {
        self.encode_store(store_id, state, revision, registry)
    }
    fn decode(
        &self,
        bytes: &[u8],
        registry: &CodecRegistry,
    ) -> Result<DecodedCodecState, CodecError> {
        self.decode_store(bytes, registry)
    }
}

impl crate::types::CapabilityProvider for CsrCodec {
    fn capability() -> crate::types::Capability {
        crate::types::Capability {
            standard: "Meros Codec Standard",
            version: "1.0",
            profiles: &["codec.base", "codec.clone-import"],
        }
    }
}

struct ObjectMapLookup<'a>(&'a BTreeMap<ObjectId, CodecObject>);

impl crate::object::ObjectLookup for ObjectMapLookup<'_> {
    fn object_kind(&self, id: ObjectId) -> Option<crate::object::ObjectKind> {
        match self.0.get(&id)? {
            CodecObject::Data { .. } => Some(crate::object::ObjectKind::Data),
            CodecObject::Scope { .. } | CodecObject::Dynamic => {
                Some(crate::object::ObjectKind::Scope)
            }
            CodecObject::Relation { .. } => Some(crate::object::ObjectKind::Relation),
        }
    }
    fn object_type_key(&self, id: ObjectId) -> Option<&str> {
        match self.0.get(&id)? {
            CodecObject::Data { type_key, .. } => Some(type_key.as_str()),
            _ => None,
        }
    }
    fn relation_schema(&self, id: ObjectId) -> Option<&str> {
        match self.0.get(&id)? {
            CodecObject::Relation { schema_key, .. } => Some(schema_key),
            _ => None,
        }
    }
}

struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    fn raw(&mut self, data: &[u8]) {
        self.bytes.extend_from_slice(data);
    }

    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn bytes_limited(
        &mut self,
        data: &[u8],
        kind: &'static str,
        limit: usize,
    ) -> Result<(), CodecError> {
        if data.len() > limit {
            return Err(CodecError::ResourceLimit {
                kind,
                limit: limit as u64,
            });
        }
        let len = u32::try_from(data.len())
            .map_err(|_| CodecError::InvalidFormat("length exceeds u32 range"))?;
        self.u32(len);
        self.raw(data);
        Ok(())
    }

    fn str(&mut self, value: &str) -> Result<(), CodecError> {
        self.bytes_limited(value.as_bytes(), "string", MAX_STRING_BYTES)
    }

    fn count(&mut self, count: usize) -> Result<(), CodecError> {
        if count > MAX_SEQUENCE_ITEMS {
            return Err(CodecError::ResourceLimit {
                kind: "sequence",
                limit: MAX_SEQUENCE_ITEMS as u64,
            });
        }
        let count = u32::try_from(count)
            .map_err(|_| CodecError::InvalidFormat("item count exceeds u32 range"))?;
        self.u32(count);
        Ok(())
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], CodecError> {
        let end = self.pos.checked_add(len).ok_or(CodecError::Truncated)?;
        if end > self.bytes.len() {
            return Err(CodecError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, CodecError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, CodecError> {
        let bytes = self.take(4)?;
        let mut array = [0u8; 4];
        array.copy_from_slice(bytes);
        Ok(u32::from_le_bytes(array))
    }

    fn u64(&mut self) -> Result<u64, CodecError> {
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Ok(u64::from_le_bytes(array))
    }

    fn bytes_limited(&mut self, kind: &'static str, limit: usize) -> Result<&'a [u8], CodecError> {
        let len = self.u32()? as usize;
        if len > limit {
            return Err(CodecError::ResourceLimit {
                kind,
                limit: limit as u64,
            });
        }
        self.take(len)
    }

    fn str(&mut self) -> Result<&'a str, CodecError> {
        let bytes = self.bytes_limited("string", MAX_STRING_BYTES)?;
        core::str::from_utf8(bytes).map_err(|_| CodecError::InvalidUtf8)
    }

    fn string(&mut self) -> Result<String, CodecError> {
        self.str().map(str::to_owned)
    }

    fn name(&mut self, names: &BTreeSet<Arc<str>>) -> Result<Arc<str>, CodecError> {
        let name = self.str()?;
        Ok(names.get(name).cloned().unwrap_or_else(|| Arc::from(name)))
    }

    fn count(&mut self, kind: &'static str) -> Result<usize, CodecError> {
        let count = self.u32()? as usize;
        if count > MAX_SEQUENCE_ITEMS {
            return Err(CodecError::ResourceLimit {
                kind,
                limit: MAX_SEQUENCE_ITEMS as u64,
            });
        }
        Ok(count)
    }
}

fn provenance_tag(provenance: Provenance) -> u8 {
    match provenance {
        Provenance::Declared => PROV_DECLARED,
        Provenance::Observed => PROV_OBSERVED,
        Provenance::Derived => PROV_DERIVED,
        Provenance::Realized => PROV_REALIZED,
    }
}

fn parse_provenance(tag: u8) -> Result<Provenance, CodecError> {
    match tag {
        PROV_DECLARED => Ok(Provenance::Declared),
        PROV_OBSERVED => Ok(Provenance::Observed),
        PROV_DERIVED => Ok(Provenance::Derived),
        PROV_REALIZED => Ok(Provenance::Realized),
        tag => Err(CodecError::UnknownTag {
            kind: "provenance",
            tag,
        }),
    }
}

fn validate_schemas(
    schemas: &BTreeMap<String, SchemaDef>,
    type_keys: &BTreeMap<String, TypeKey>,
) -> Result<(), CodecError> {
    let mut dependencies: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (key, definition) in schemas {
        let mut roles: BTreeSet<&str> = BTreeSet::new();
        for role in definition.roles() {
            roles.insert(role.name());
            match role.target() {
                RoleTarget::Data(type_key) => {
                    if !type_keys.contains_key(type_key.as_str()) {
                        return Err(CodecError::MissingTypeKey(type_key.as_str().to_owned()));
                    }
                }
                RoleTarget::RelationOf(target) => {
                    if !schemas.contains_key(target.as_str()) {
                        return Err(CodecError::InvalidSchema {
                            key: key.clone(),
                            reason: "RelationOf target schema is missing",
                        });
                    }
                    dependencies
                        .entry(key.as_str())
                        .or_default()
                        .insert(target.as_str());
                }
                _ => {}
            }
        }
        if let Some(AlgebraicAnnotation::Transitive { r_from, r_to }) = definition.algebra() {
            if !roles.contains(r_from.as_ref()) || !roles.contains(r_to.as_ref()) {
                return Err(CodecError::InvalidSchema {
                    key: key.clone(),
                    reason: "annotation names an undeclared role",
                });
            }
            if r_from == r_to {
                return Err(CodecError::InvalidSchema {
                    key: key.clone(),
                    reason: "annotation roles must be distinct",
                });
            }
            if definition.roles().len() != 2 {
                return Err(CodecError::InvalidSchema {
                    key: key.clone(),
                    reason: "Transitive requires exactly two roles",
                });
            }
        }
    }
    // Reject RelationOf dependency cycles (Kahn topological check).
    let mut dependents: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut remaining: BTreeMap<&str, usize> = BTreeMap::new();
    for key in schemas.keys() {
        remaining.insert(key.as_str(), 0);
    }
    for (key, deps) in &dependencies {
        remaining.insert(*key, deps.len());
        for dep in deps {
            dependents.entry(*dep).or_default().insert(*key);
        }
    }
    let mut ready: Vec<&str> = remaining
        .iter()
        .filter_map(|(&key, &count)| (count == 0).then_some(key))
        .collect();
    let mut processed = 0usize;
    while let Some(key) = ready.pop() {
        processed += 1;
        if let Some(users) = dependents.get(key) {
            for &user in users {
                if let Some(count) = remaining.get_mut(user) {
                    *count -= 1;
                    if *count == 0 {
                        ready.push(user);
                    }
                }
            }
        }
    }
    if processed != schemas.len() {
        return Err(CodecError::InvalidSchema {
            key: String::new(),
            reason: "RelationOf dependency cycle",
        });
    }
    Ok(())
}

fn validate_lineages(
    lineages: &BTreeMap<ObjectId, Lineage>,
    objects: &BTreeMap<ObjectId, CodecObject>,
    schemas: &BTreeMap<String, SchemaDef>,
    revision: u64,
    next_id: u64,
) -> Result<(), CodecError> {
    for (&product_id, lineage) in lineages {
        let (product_schema, product_bindings, product_provenance) = match objects.get(&product_id)
        {
            Some(CodecObject::Relation {
                schema_key,
                bindings,
                provenance,
            }) => (schema_key.as_ref(), bindings.as_slice(), *provenance),
            _ => {
                return Err(CodecError::InvalidLineage {
                    product: product_id,
                    reason: "lineage product is not a live relation",
                });
            }
        };
        if product_provenance != Provenance::Derived {
            return Err(CodecError::InvalidLineage {
                product: product_id,
                reason: "lineage product is not Derived",
            });
        }
        let definition = schemas
            .get(product_schema)
            .ok_or(CodecError::InvalidLineage {
                product: product_id,
                reason: "lineage product schema is missing",
            })?;
        if definition.algebra() != Some(lineage.rule()) {
            return Err(CodecError::InvalidLineage {
                product: product_id,
                reason: "lineage rule does not match schema annotation",
            });
        }
        let AlgebraicAnnotation::Transitive { r_from, r_to } = lineage.rule();
        if lineage.inputs().len() != 2 {
            return Err(CodecError::InvalidLineage {
                product: product_id,
                reason: "Transitive lineage requires exactly two inputs",
            });
        }
        if lineage.produced_at().as_u64() == 0 || lineage.produced_at().as_u64() > revision {
            return Err(CodecError::InvalidLineage {
                product: product_id,
                reason: "produced_at is out of range",
            });
        }
        for &input_id in lineage.inputs() {
            if input_id.as_raw() >= next_id {
                return Err(CodecError::InvalidLineage {
                    product: product_id,
                    reason: "lineage input is not below next_id",
                });
            }
            if input_id >= product_id {
                return Err(CodecError::InvalidLineage {
                    product: product_id,
                    reason: "lineage input must precede product",
                });
            }
            if let Some(CodecObject::Relation {
                schema_key: input_schema,
                ..
            }) = objects.get(&input_id)
            {
                if input_schema.as_ref() != product_schema {
                    return Err(CodecError::InvalidLineage {
                        product: product_id,
                        reason: "live lineage input schema mismatch",
                    });
                }
                if lineages.get(&input_id).is_some_and(|input_lineage| {
                    input_lineage.produced_at().as_u64() > lineage.produced_at().as_u64()
                }) {
                    return Err(CodecError::InvalidLineage {
                        product: product_id,
                        reason: "lineage input produced_at exceeds product",
                    });
                }
            } else if objects.contains_key(&input_id) {
                return Err(CodecError::InvalidLineage {
                    product: product_id,
                    reason: "live lineage input is not a relation",
                });
            }
        }

        // Product binding roles must each be single-valued (the derivation
        // engine only produces single-binding-per-role products).
        let (product_from, product_to) =
            single_role_bindings(product_bindings, r_from, r_to, product_id)?;

        let live_inputs: Vec<ObjectId> = lineage
            .inputs()
            .iter()
            .copied()
            .filter(|id| objects.contains_key(id))
            .collect();
        if live_inputs.len() == 2 {
            let first = relation_object(objects, live_inputs[0], product_id)?;
            let second = relation_object(objects, live_inputs[1], product_id)?;
            let (a_from, a_to) = single_role_bindings(first, r_from, r_to, live_inputs[0])?;
            let (b_from, b_to) = single_role_bindings(second, r_from, r_to, live_inputs[1])?;
            if !crate::derivation::composes(
                [product_from, product_to],
                [a_from, a_to],
                [b_from, b_to],
            ) {
                return Err(CodecError::InvalidLineage {
                    product: product_id,
                    reason: "live lineage inputs do not compose into the product",
                });
            }
        } else if live_inputs.len() == 1 {
            let live = relation_object(objects, live_inputs[0], product_id)?;
            let _ = single_role_bindings(live, r_from, r_to, live_inputs[0])?;
            // Composition against the deleted trigger is historical and cannot
            // be verified; only the live input's own structural validity and
            // metadata bounds are enforced.
        }
    }
    Ok(())
}

fn relation_object(
    objects: &BTreeMap<ObjectId, CodecObject>,
    id: ObjectId,
    product: ObjectId,
) -> Result<&[(Arc<str>, ObjectId)], CodecError> {
    match objects.get(&id) {
        Some(CodecObject::Relation { bindings, .. }) => Ok(bindings.as_slice()),
        _ => Err(CodecError::InvalidLineage {
            product,
            reason: "live lineage input is not a relation",
        }),
    }
}

fn single_role_bindings(
    bindings: &[(Arc<str>, ObjectId)],
    r_from: &str,
    r_to: &str,
    id: ObjectId,
) -> Result<(ObjectId, ObjectId), CodecError> {
    let mut from = None;
    let mut to = None;
    for (role, object) in bindings {
        let seen = if role.as_ref() == r_from {
            from.replace(*object)
        } else if role.as_ref() == r_to {
            to.replace(*object)
        } else {
            continue;
        };
        if seen.is_some() {
            return Err(CodecError::InvalidLineage {
                product: id,
                reason: "lineage participant has multi-valued annotated role",
            });
        }
    }
    match (from, to) {
        (Some(from), Some(to)) => Ok((from, to)),
        _ => Err(CodecError::InvalidLineage {
            product: id,
            reason: "lineage participant missing an annotated role binding",
        }),
    }
}

#[cfg(test)]
mod resource_limit_tests {
    use super::*;
    use crate::Store;
    use alloc::vec;

    #[test]
    fn csr_refuses_to_encode_an_unrecoverable_high_water_mark() {
        let mut db = Store::new();
        let obj = db
            .create_scope([], Provenance::Declared)
            .unwrap()
            .object_id();
        let reg = CodecRegistry::new();
        let export = |db: &Store| {
            CsrCodec.encode_store(&StoreId::new("s").unwrap(), db, db.revision(), &reg)
        };
        db.next_id = obj.as_raw().try_into().unwrap();
        assert_eq!(export(&db), Err(CodecError::ObjectIdOutOfRange(obj)));
        db.next_id = 12u64.try_into().unwrap();
        let decoded = CsrCodec.decode_store(&export(&db).unwrap(), &reg).unwrap();
        assert_eq!(decoded.data.next_id, 12);
    }

    fn limit(kind: &'static str, n: usize) -> CodecError {
        CodecError::ResourceLimit {
            kind,
            limit: n as u64,
        }
    }

    #[test]
    fn oversized_stream_or_header_is_rejected_before_content_is_read() {
        let reg = CodecRegistry::new();
        let decode_error = |bytes: &[u8]| CsrCodec.decode_store(bytes, &reg).err().unwrap();
        assert_eq!(
            decode_error(&vec![0; MAX_STREAM_BYTES + 1]),
            limit("stream", MAX_STREAM_BYTES)
        );
        let bytes = crate::BoundStore::new(StoreId::new("s").unwrap())
            .export(&reg)
            .unwrap();
        for (offset, kind, max) in [
            (12, "store_id", MAX_STRING_BYTES),
            (33, "type_keys", MAX_SEQUENCE_ITEMS),
        ] {
            for n in [max as u32 + 1, u32::MAX] {
                let mut changed = bytes.clone();
                changed[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
                assert_eq!(decode_error(&changed), limit(kind, max));
            }
        }
    }

    #[test]
    fn lengths_and_counts_have_inclusive_limits() {
        for (kind, max) in [("string", MAX_STRING_BYTES), ("payload", MAX_PAYLOAD_BYTES)] {
            let too_large = ((max + 1) as u32).to_le_bytes();
            let at_limit = (max as u32).to_le_bytes();
            assert_eq!(
                Reader::new(&too_large).bytes_limited(kind, max),
                Err(limit(kind, max))
            );
            assert_eq!(
                Reader::new(&at_limit).bytes_limited(kind, max),
                Err(CodecError::Truncated)
            );
            assert_eq!(
                Writer::new().bytes_limited(&vec![0; max + 1], kind, max),
                Err(limit(kind, max))
            );
        }
        assert_eq!(Writer::new().count(MAX_SEQUENCE_ITEMS), Ok(()));
        assert_eq!(
            Writer::new().count(MAX_SEQUENCE_ITEMS + 1),
            Err(limit("sequence", MAX_SEQUENCE_ITEMS))
        );
    }
}
