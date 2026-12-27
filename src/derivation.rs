//! Derivation contracts, plans and Lineage records shared by derivation engines and stores.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
    vec::Vec,
};

use crate::schema::{AlgebraicAnnotation, SchemaDef};
use crate::types::{
    DerivationReason as Reason, DerivationStage, MerosError, ObjectId, Revision, SchemaId,
};

// An eligible fact has exactly one endpoint per annotated role, in either storage order.
pub(crate) fn endpoints<'a>(
    mut bindings: impl Iterator<Item = (&'a str, ObjectId)>,
    rule: &AlgebraicAnnotation,
) -> Option<[ObjectId; 2]> {
    let AlgebraicAnnotation::Transitive { r_from, r_to } = rule;
    let (first, x) = bindings.next()?;
    let (second, y) = bindings.next()?;
    if bindings.next().is_some() {
        return None;
    }
    if first == r_from.as_ref() && second == r_to.as_ref() {
        Some([x, y])
    } else if first == r_to.as_ref() && second == r_from.as_ref() {
        Some([y, x])
    } else {
        None
    }
}

// Lineage stores an unordered set, so the lower input ID need not be the left fact.
pub(crate) fn composes(
    [x, z]: [ObjectId; 2],
    [a, b]: [ObjectId; 2],
    [c, d]: [ObjectId; 2],
) -> bool {
    (x == a && b == c && d == z) || (x == c && d == a && b == z)
}

/// Minimal read-only state surface used by derivation engines to compute a plan.
///
/// Stores, transactions and snapshots implement this view without exposing
/// mutation or requiring the planner to depend on a concrete backend.
pub trait DerivationRead {
    /// Registered schemas in deterministic key order.
    fn derivation_schema_names(&self) -> Vec<String>;
    /// Schema declaration by key.
    fn derivation_schema(&self, key: &str) -> Option<&SchemaDef>;
    /// Relation instance ids of a schema in deterministic order.
    fn derivation_relations_of(&self, schema_key: &str) -> Result<Vec<ObjectId>, MerosError>;
    /// Relation bindings in storage order, borrowing names from this view.
    fn derivation_bindings_of(
        &self,
        id: ObjectId,
    ) -> Result<impl Iterator<Item = (&str, ObjectId)> + '_, MerosError>;
}

pub(crate) fn sorted_schemas<R: DerivationRead + ?Sized>(store: &R) -> Vec<String> {
    let mut names = store.derivation_schema_names();
    names.sort_unstable();
    names.dedup();
    names
}

/// Explicit derivation engine contract. See [`crate::composition::TransitiveDeriver`].
///
/// Planning is read-only and issues no identities. Applying a plan is the
/// transaction layer's responsibility, which keeps derivation algorithms
/// independent of any Store backend.
pub trait Deriver {
    /// Compute derivation products against a read-only state view.
    fn plan<R: DerivationRead + ?Sized>(&self, store: &R) -> Result<DerivationPlan, MerosError>;
}

/// Reference to an input fact used by a derived product: either an existing
/// relation instance or an earlier product from the same plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivationInput {
    /// An already committed or in-transaction relation instance id.
    Existing(ObjectId),
    /// Index of an earlier product in the same [`DerivationPlan`].
    Planned(usize),
}

/// One derived product description in a [`DerivationPlan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivationProduct {
    /// Registered schema key of the product relation instance.
    pub schema_key: SchemaId,
    /// Ordered source and destination for the two roles named by the rule.
    pub endpoints: [ObjectId; 2],
    /// Algebraic rule annotation that triggered this product.
    pub rule: AlgebraicAnnotation,
    /// First pair of facts that produced this instance, in composition order.
    pub inputs: [DerivationInput; 2],
}

impl DerivationProduct {
    /// Transitive is the only declared rule. Its role names and the two
    /// endpoints fully specify the bindings in application order.
    pub fn binding_refs(&self) -> [(&str, ObjectId); 2] {
        let AlgebraicAnnotation::Transitive { r_from, r_to } = &self.rule;
        [(r_from, self.endpoints[0]), (r_to, self.endpoints[1])]
    }
}

/// Ordered batch of products computed by a derivation engine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DerivationPlan {
    products: Vec<DerivationProduct>,
}

impl DerivationPlan {
    /// Check the two distinct triggers and all plan-local references before
    /// any product can be applied. Existing IDs belong to the planning view.
    pub fn try_new(products: Vec<DerivationProduct>) -> Result<Self, MerosError> {
        for (i, product) in products.iter().enumerate() {
            let reject = |reason| MerosError::InvalidDerivationPlan {
                stage: DerivationStage::Plan,
                product_index: Some(i),
                reason,
            };
            if product.inputs[0] == product.inputs[1] {
                return Err(reject(Reason::ReusedInput {
                    input: product.inputs[0],
                }));
            }
            for input in product.inputs {
                if let DerivationInput::Planned(index) = input {
                    if index >= i {
                        return Err(reject(Reason::ForwardReference { index }));
                    }
                    if products[index].schema_key != product.schema_key {
                        return Err(reject(Reason::CrossSchemaReference { index }));
                    }
                }
            }
        }
        Ok(Self { products })
    }

    // B is the set of eligible stored pairs. F (rows) adds the proposed
    // products. A single plan cannot establish cross-run determinism.
    pub(crate) fn validate_closure<R: DerivationRead + ?Sized>(
        &self,
        store: &R,
    ) -> Result<(), MerosError> {
        let reject = |product_index, reason| MerosError::InvalidDerivationPlan {
            stage: DerivationStage::Closure,
            product_index,
            reason,
        };
        let mut pending = self.products.iter().enumerate().peekable();
        for key in sorted_schemas(store) {
            let schema = store
                .derivation_schema(&key)
                .ok_or_else(|| MerosError::SchemaNotFound(key.clone()))?;
            let Some(rule) = schema.algebra() else {
                continue;
            };
            let mut existing = BTreeMap::new();
            let mut rows = BTreeMap::<_, BTreeSet<_>>::new();
            let mut ids = store.derivation_relations_of(&key)?;
            ids.sort_unstable();
            for id in ids {
                if let Some(pair @ [a, b]) = endpoints(store.derivation_bindings_of(id)?, rule)
                    && rows.entry(a).or_default().insert(b)
                {
                    // The first instance represents a parallel fact for triggering.
                    existing.insert(id, pair);
                }
            }

            // try_new ensures each Planned reference is earlier and in this schema.
            let resolve = |input| match input {
                DerivationInput::Existing(id) => existing
                    .get(&id)
                    .copied()
                    .ok_or(Reason::InvalidInput { id }),
                DerivationInput::Planned(i) => Ok(self.products[i].endpoints),
            };
            while let Some((index, p)) = pending.next_if(|(_, p)| p.schema_key.as_str() == key) {
                let invalid = |reason| reject(Some(index), reason);
                let [a, b] = resolve(p.inputs[0]).map_err(invalid)?;
                let [c, d] = resolve(p.inputs[1]).map_err(invalid)?;
                if &p.rule != rule {
                    return Err(invalid(Reason::RuleMismatch));
                }
                if b != c {
                    return Err(invalid(Reason::DisconnectedInputs {
                        left_to: b,
                        right_from: c,
                    }));
                }
                if p.endpoints != [a, d] {
                    return Err(invalid(Reason::EndpointMismatch {
                        expected: [a, d],
                        actual: p.endpoints,
                    }));
                }
                if !rows.entry(a).or_default().insert(d) {
                    return Err(invalid(Reason::DuplicateProduct {
                        endpoints: p.endpoints,
                    }));
                }
            }

            // Ordered witnesses prove F ⊆ B⁺. For each a → b in B require
            // F(b) ⊆ F(a). Since B ⊆ F, induction on path length gives B⁺ ⊆ F.
            for &[a, b] in existing.values() {
                if let Some(row) = rows.get(&b)
                    && !row.is_subset(&rows[&a])
                    // Scan for a witness only after the subset fast path failed.
                    && let Some(&to) = row.difference(&rows[&a]).next()
                {
                    // Rows cover the consumed prefix only. If the exact edge
                    // occurs later, identify the product that blocked its group.
                    let endpoints = [a, to];
                    if let Some((index, first)) = pending.next()
                        && pending
                            .any(|(_, p)| p.schema_key.as_str() == key && p.endpoints == endpoints)
                    {
                        let actual = first.schema_key.clone();
                        let reason = match store
                            .derivation_schema(actual.as_str())
                            .and_then(SchemaDef::algebra)
                        {
                            Some(_) => Reason::SchemaOrder {
                                expected: SchemaId::new(&key),
                                actual,
                            },
                            None => Reason::UnexpectedSchema { schema: actual },
                        };
                        return Err(reject(Some(index), reason));
                    }
                    return Err(reject(
                        None,
                        Reason::MissingEdge {
                            schema: SchemaId::new(&key),
                            endpoints,
                        },
                    ));
                }
            }
        }
        // Unknown, unannotated or out-of-order schema.
        if let Some((index, p)) = pending.next() {
            return Err(reject(
                Some(index),
                Reason::UnexpectedSchema {
                    schema: p.schema_key.clone(),
                },
            ));
        }
        Ok(())
    }

    /// Products in application order.
    pub fn products(&self) -> &[DerivationProduct] {
        &self.products
    }

    /// Whether the plan contains no products.
    pub fn is_empty(&self) -> bool {
        self.products.is_empty()
    }

    /// Number of planned products.
    pub fn len(&self) -> usize {
        self.products.len()
    }
}

/// The derivation record attached to every product instance produced by the
/// derivation engine (`specs/provenance-and-derivation.md` 裁决 4). Three frozen
/// elements: the triggering annotation itself — property plus ordered role
/// pair; the product's schema is the rule's schema — the input instance set,
/// for Transitive exactly the two trigger instances I₁ and I₂ (the
/// first-production group when several could trigger a product), and
/// `produced_at`, the revision of the store state the product enters.
///
/// Stored independently of relation records: 裁决 4 rejected方案 (c) — non-
/// derived instances (the vast majority) would otherwise carry an empty field,
/// and undo-log granularity would coarsen. Instances inserted manually with
/// `Provenance::Derived` instances carry no
/// recorded lineage; `lineage_of` answers `None` for them honestly — "no
/// Meros-recorded lineage", not "no origin" (P0 precedent: upper layers run
/// and record their own derivation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lineage {
    rule: AlgebraicAnnotation,
    inputs: BTreeSet<ObjectId>,
    produced_at: Revision,
}

impl Lineage {
    /// Construction used by the derivation transaction primitive when it
    /// records a product's lineage at application time (specs/
    /// provenance-and-derivation.md, 裁决 4). Not caller-supplied:
    /// lineages are Meros-recorded facts.
    pub fn new(
        rule: AlgebraicAnnotation,
        inputs: BTreeSet<ObjectId>,
        produced_at: Revision,
    ) -> Self {
        Self {
            rule,
            inputs,
            produced_at,
        }
    }

    /// The triggering annotation itself: property plus ordered role pair.
    pub fn rule(&self) -> &AlgebraicAnnotation {
        &self.rule
    }

    /// The input instance set — for Transitive exactly the two trigger
    /// instances I₁ and I₂ of the first-production group. Reverse-lookupable
    /// through existing primitives (`bindings_of`, `provenance_of`,
    /// `involving_role`, …); 裁决 4 requires no new query surface for it.
    pub fn inputs(&self) -> &BTreeSet<ObjectId> {
        &self.inputs
    }

    /// The version boundary the product entered the store state at: from the
    /// moment the product exists, this equals the committed revision — a
    /// standalone derivation's single advance or a transaction commit's
    /// whole-batch +1 has landed by then.
    pub fn produced_at(&self) -> Revision {
        self.produced_at
    }
}

/// Lineage read capability contract shared by stores and query/snapshot views.
pub trait LineageRead {
    /// Derivation lineage attached to a product id.
    fn lineage_of(&self, id: ObjectId) -> Option<Lineage>;
}
