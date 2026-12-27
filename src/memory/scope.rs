use alloc::{
    collections::{BTreeSet, VecDeque},
    sync::Arc,
    vec::Vec,
};

use crate::provenance::Provenance;
use crate::scope::{ScopeMaterializer, ScopeView, validate_scope_member, validate_scope_members};
use crate::types::{MerosError, ObjectId, ScopeId};

use crate::memory::object::{ObjectData, ObjectMapLookup, ScopeData};
use crate::memory::store::Store;

impl Store {
    /// Create an explicit scope from an iterable of object ids.
    ///
    /// Every member must already exist — validated before this scope's id is
    /// issued, so a scope can never be its own member at creation; duplicates
    /// collapse (membership is a set); the empty scope is valid. Membership
    /// can later change through [`add_member`](Self::add_member) and
    /// [`remove_member`](Self::remove_member), including runtime cycles such
    /// as S∈S; [`reachable`](Self::reachable)'s visited set guarantees
    /// termination on any finite structure regardless (the reachability fixed
    /// point).
    ///
    /// `provenance` is required, with no default: whether the grouping holds
    /// by policy declaration or by event aggregation cannot be derived from
    /// its members, so it must be stated explicitly at creation and is fixed
    /// thereafter — membership changes never re-tag (specs/provenance-and-
    /// derivation.md, 裁决 2). It round-trips through
    /// [`provenance_of`](Self::provenance_of).
    pub fn create_scope<I>(
        &mut self,
        members: I,
        provenance: Provenance,
    ) -> Result<ScopeId, MerosError>
    where
        I: IntoIterator<Item = ObjectId>,
    {
        let id = self.create_scope_inner(members, provenance)?;
        self.advance_revision();
        Ok(ScopeId::from_object_id(id))
    }

    /// Validate-and-apply half of [`create_scope`](Self::create_scope), minus
    /// the revision step (transactions advance once per commit). Member
    /// existence is validated before this scope's id is issued, so a rejected
    /// creation never consumes one.
    pub(crate) fn create_scope_inner<I>(
        &mut self,
        members: I,
        provenance: Provenance,
    ) -> Result<ObjectId, MerosError>
    where
        I: IntoIterator<Item = ObjectId>,
    {
        let lookup = ObjectMapLookup(&self.objects);
        let set = validate_scope_members(members, &lookup)?;
        if !self.transaction_active {
            self.require_revision_headroom();
        }
        let id = self.allocate_id();
        self.indexes.scope_inserted(id, &set);
        self.objects.insert(
            id,
            ObjectData::Scope(ScopeData {
                members: set,
                provenance,
            }),
        );
        Ok(id)
    }

    /// Add `member` to the direct member set of `scope`.
    ///
    /// The scope must exist and be a scope; the member must exist — the
    /// forward invariant: every membership points at an object that exists.
    /// ScopeId stays stable under any membership change; no identity is issued
    /// or reissued here. Adding an already-present member is an idempotent
    /// no-change operation: `Ok`, revision untouched. Runtime cycles are
    /// allowed (S∈S and mutual inclusion), and [`reachable`](Self::reachable)
    /// still terminates because it visits each node at most once. Index
    /// maintenance for member → scopes happens in lockstep with the record.
    /// See `specs/object-model.md` (受控变更).
    pub fn add_member(&mut self, scope: ObjectId, member: ObjectId) -> Result<(), MerosError> {
        if self.add_member_inner(scope, member)? {
            self.advance_revision();
        }
        Ok(())
    }

    /// Validate-and-apply half of [`add_member`](Self::add_member), minus the
    /// revision step. Returns whether membership actually changed: `false` is
    /// the idempotent no-change case (member already present), which advances
    /// nothing and records no undo entry.
    pub(crate) fn add_member_inner(
        &mut self,
        scope: ObjectId,
        member: ObjectId,
    ) -> Result<bool, MerosError> {
        // Scope checks first, then the forward invariant on the member.
        match self.objects.get(&scope) {
            None => return Err(MerosError::NotFound(scope)),
            Some(ObjectData::Scope(_)) => {}
            // Predicate-defined membership has no stored set to edit; the
            // predicate is the single source of truth (frozen contract:
            // 纯只读谓词边界 — membership changes belong to writes, never
            // to evaluation).
            Some(ObjectData::Dynamic(_)) => {
                return Err(MerosError::PredicateDefinedMembership(scope));
            }
            Some(_) => return Err(MerosError::NotAScope(scope)),
        }
        validate_scope_member(&ObjectMapLookup(&self.objects), member)?;
        // A set insert reports whether membership actually changed: an
        // existing member is the idempotent no-change case. Check effective
        // change and revision headroom before mutating so overflow cannot
        // leave a partially modified scope.
        let already_member = match self.objects.get(&scope) {
            Some(ObjectData::Scope(data)) => data.members.contains(&member),
            _ => unreachable!("add_member validated this record as a scope"),
        };
        if already_member {
            return Ok(false);
        }
        if !self.transaction_active {
            self.require_revision_headroom();
        }
        let added = match self.objects.get_mut(&scope) {
            Some(ObjectData::Scope(data)) => data.members.insert(member),
            _ => unreachable!("add_member validated this record as a scope"),
        };
        if added {
            // Lockstep index maintenance: member → scopes.
            self.indexes.member_added(scope, member);
        }
        Ok(added)
    }

    /// Remove `member` from the direct member set of `scope`.
    ///
    /// The scope must exist and be a scope; the member must exist — a missing
    /// member is a caller error, never a silent `Ok`. A member that exists but
    /// is not in the set is an idempotent no-change operation: `Ok`, revision
    /// untouched (removing an absent member changes nothing, and member sets
    /// only contain existing objects, so removal cannot dangle). ScopeId stays
    /// stable; success advances the revision by one. Index maintenance for
    /// member → scopes happens in lockstep with the record. See
    /// `specs/object-model.md` (受控变更).
    pub fn remove_member(&mut self, scope: ObjectId, member: ObjectId) -> Result<(), MerosError> {
        if self.remove_member_inner(scope, member)? {
            self.advance_revision();
        }
        Ok(())
    }

    /// Validate-and-apply half of [`remove_member`](Self::remove_member),
    /// minus the revision step. Returns whether membership actually changed:
    /// `false` is the idempotent no-change case (member absent from an
    /// existing scope's set).
    pub(crate) fn remove_member_inner(
        &mut self,
        scope: ObjectId,
        member: ObjectId,
    ) -> Result<bool, MerosError> {
        match self.objects.get(&scope) {
            None => return Err(MerosError::NotFound(scope)),
            Some(ObjectData::Scope(_)) => {}
            // As in add_member_inner: computed membership is not editable.
            Some(ObjectData::Dynamic(_)) => {
                return Err(MerosError::PredicateDefinedMembership(scope));
            }
            Some(_) => return Err(MerosError::NotAScope(scope)),
        }
        validate_scope_member(&ObjectMapLookup(&self.objects), member)?;
        // A set removal reports whether membership actually changed; check
        // effective change and revision headroom before mutating so overflow
        // cannot leave a partially modified scope.
        let present = match self.objects.get(&scope) {
            Some(ObjectData::Scope(data)) => data.members.contains(&member),
            _ => unreachable!("remove_member validated this record as a scope"),
        };
        if !present {
            return Ok(false);
        }
        if !self.transaction_active {
            self.require_revision_headroom();
        }
        let removed = match self.objects.get_mut(&scope) {
            Some(ObjectData::Scope(data)) => data.members.remove(&member),
            _ => unreachable!("remove_member validated this record as a scope"),
        };
        if removed {
            // Lockstep index maintenance: member → scopes.
            self.indexes.member_removed(scope, member);
        }
        Ok(removed)
    }

    /// A scope's direct members behind one access abstraction: borrowed for
    /// explicit scopes, resolved for predicate-defined ones. Resolution never
    /// copies an explicit member set; outside transactions a dynamic resolution
    /// is memoized per revision in the store's cache, so repeated queries within
    /// one revision share a single evaluation — inside an active transaction
    /// every resolution evaluates freshly against RYOW state instead and builds
    /// no shared entry (Stage A adjudication C01/C02).
    pub(crate) fn resolve_scope_members(
        &self,
        id: ObjectId,
    ) -> Result<ScopeMembers<'_>, MerosError> {
        match self.objects.get(&id) {
            Some(ObjectData::Scope(scope)) => Ok(ScopeMembers::Explicit(&scope.members)),
            Some(ObjectData::Dynamic(_)) => Ok(ScopeMembers::Dynamic(self.resolve_dynamic(id)?)),
            Some(_) => Err(MerosError::NotAScope(id)),
            None => Err(MerosError::NotFound(id)),
        }
    }

    /// A read-only [`ScopeView`] of the scope's direct members — the entry
    /// point to eager, write-free set algebra. For a predicate-defined scope
    /// the view captures the resolution made at call time (it stays a
    /// point-in-time snapshot like every view). Fails with
    /// [`MerosError::NotAScope`] or [`MerosError::NotFound`] for non-scopes and
    /// unknown ids.
    pub fn view(&self, scope: ObjectId) -> Result<ScopeView, MerosError> {
        Ok(match self.resolve_scope_members(scope)? {
            ScopeMembers::Explicit(members) => ScopeView::from_members(members.iter().copied()),
            ScopeMembers::Dynamic(ids) => ScopeView::from_members(ids.iter().copied()),
        })
    }

    /// Iterate the direct members of a scope without copying the member set.
    /// A predicate-defined scope iterates its resolved members — the shared
    /// per-revision memoization outside transactions, fresh RYOW evaluation
    /// inside one (at most one evaluation per query either way). Iteration
    /// order is deterministic but carries no semantic meaning; membership is
    /// unordered.
    pub fn members(
        &self,
        scope: ObjectId,
    ) -> Result<impl Iterator<Item = ObjectId> + '_, MerosError> {
        Ok(self.resolve_scope_members(scope)?.iter_ids())
    }

    /// Whether every direct member of `candidate` is a direct member of `other`
    /// (membership subset, `⊆`). Distinct from membership (`∈`), which
    /// [`members`](Self::members) expresses. Operands may mix explicit and
    /// predicate-defined scopes; dynamic resolutions come from the same shared
    /// per-revision memoization as every other query outside transactions — and
    /// are evaluated freshly inside one (C01/C02).
    pub fn is_subset(&self, candidate: ObjectId, other: ObjectId) -> Result<bool, MerosError> {
        let candidate = self.resolve_scope_members(candidate)?;
        let other = self.resolve_scope_members(other)?;
        Ok(candidate.is_subset_of(&other))
    }

    /// Whether two scopes have equivalent membership. Membership equivalence
    /// never implies identity equality: distinct scopes may share all members.
    pub fn same_members(&self, a: ObjectId, b: ObjectId) -> Result<bool, MerosError> {
        let a = self.resolve_scope_members(a)?;
        let b = self.resolve_scope_members(b)?;
        Ok(a.same_as(&b))
    }

    /// Every object reachable from `scope` through one or more membership
    /// edges, including intermediate scopes.
    ///
    /// Traversal follows membership edges only, never relation bindings:
    /// containment and association are orthogonal semantics. Membership can
    /// change after creation — [`add_member`](Self::add_member) admits runtime
    /// cycles such as S∈S — and the visited set guarantees termination on any
    /// finite structure regardless (the reachability fixed point). Edges into
    /// predicate-defined scopes resolve like any other query; a cycle formed
    /// through dynamic members terminates by the same visited set, and a
    /// resolution queried during its own in-flight evaluation surfaces
    /// [`MerosError::DynamicResolutionCycle`] instead of recursing.
    pub fn reachable(&self, scope: ObjectId) -> Result<BTreeSet<ObjectId>, MerosError> {
        let mut reached = BTreeSet::new();
        let mut queue: VecDeque<ObjectId> = self.resolve_scope_members(scope)?.iter_ids().collect();
        while let Some(current) = queue.pop_front() {
            // `reached` doubles as the visited set: a node is enqueued for
            // expansion at most once, so no separate expanded set is needed.
            if !reached.insert(current) {
                continue;
            }
            match self.objects.get(&current) {
                Some(ObjectData::Scope(inner)) => queue.extend(inner.members.iter().copied()),
                // Dynamic edges expand through the shared resolution cache.
                Some(ObjectData::Dynamic(_)) => {
                    queue.extend(self.resolve_scope_members(current)?.iter_ids())
                }
                _ => {}
            }
        }
        Ok(reached)
    }
}

/// A scope's direct members, borrowed for explicit scopes and resolved for
/// predicate-defined ones. Both kinds present one surface to the query paths:
/// ordered iteration, membership lookup, subset and equivalence — with no
/// copy of an explicit set and no re-evaluation of a cached dynamic resolution
/// within one revision.
pub(crate) enum ScopeMembers<'a> {
    /// The stored member set of an explicit scope, borrowed from the record.
    Explicit(&'a BTreeSet<ObjectId>),
    /// The resolved members of a predicate-defined scope: ascending ids, owned
    /// by the shared revision-keyed cache entry (an `Arc` clone per access).
    Dynamic(Arc<Vec<ObjectId>>),
}

impl<'a> ScopeMembers<'a> {
    /// Whether `id` is among the members. An ordered-set lookup for explicit
    /// scopes; a binary search of the sorted resolution for dynamic ones.
    pub(crate) fn contains(&self, id: ObjectId) -> bool {
        match self {
            Self::Explicit(members) => members.contains(&id),
            // Resolutions come from `BTreeMap` key order: sorted, unique.
            Self::Dynamic(ids) => ids.binary_search(&id).is_ok(),
        }
    }

    /// Iterate the member ids in ascending order — zero-allocation for both
    /// kinds (a borrowed set iterator vs. a cursor over the shared `Arc`).
    /// The explicit arm's lifetime is the record borrow `'a`, independent of
    /// this method's `&self`, so callers may hold the result past any
    /// temporary [`ScopeMembers`] value.
    fn iter_ids(&self) -> MemberIds<'a> {
        match self {
            Self::Explicit(members) => MemberIds::Explicit((*members).iter().copied()),
            // The Arc clone keeps the resolution alive independently of this
            // borrow; refcount bump only, never a copy of the ids.
            Self::Dynamic(ids) => MemberIds::Dynamic {
                ids: Arc::clone(ids),
                cursor: 0,
            },
        }
    }

    /// Whether every member of `self` is also a member of `other`. The
    /// explicit/explicit case keeps the direct ordered-set check; mixed and
    /// dynamic cases go element-wise through [`contains`](Self::contains).
    fn is_subset_of(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Explicit(members), Self::Explicit(other)) => members.is_subset(other),
            _ => self.iter_ids().all(|id| other.contains(id)),
        }
    }

    /// Whether both kinds have equivalent membership: mutual subset is set
    /// equality for finite sets with unique elements, exactly the stored-set
    /// `==` semantics — equivalence never implies identity equality.
    fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Explicit(members), Self::Explicit(other)) => members == other,
            _ => self.is_subset_of(other) && other.is_subset_of(self),
        }
    }
}

/// Unified member iterator behind [`Store::members`](crate::Store::members):
/// borrowed for explicit scopes, a cursor over the shared resolution `Arc` for
/// predicate-defined ones. Both arms are allocation-free per step.
pub(crate) enum MemberIds<'a> {
    /// Iterator over an explicit scope's stored set, copied to ids.
    Explicit(core::iter::Copied<alloc::collections::btree_set::Iter<'a, ObjectId>>),
    /// Cursor over a dynamic resolution's ascending ids.
    Dynamic {
        ids: Arc<Vec<ObjectId>>,
        cursor: usize,
    },
}

impl Iterator for MemberIds<'_> {
    type Item = ObjectId;

    fn next(&mut self) -> Option<ObjectId> {
        match self {
            Self::Explicit(ids) => ids.next(),
            Self::Dynamic { ids, cursor } => {
                let id = *ids.get(*cursor)?;
                *cursor += 1;
                Some(id)
            }
        }
    }
}

impl ScopeMaterializer for Store {
    fn materialize_scope(
        &mut self,
        members: BTreeSet<ObjectId>,
        provenance: Provenance,
    ) -> Result<ScopeId, MerosError> {
        self.create_scope(members, provenance)
    }
}
