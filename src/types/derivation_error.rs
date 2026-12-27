//! Diagnostics for the three derivation checks. IDs and keys are local evidence.

use core::fmt;

use crate::derivation::DerivationInput;
use crate::types::{ObjectId, SchemaId};

/// Which check rejected the proposal. This does not describe external effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DerivationStage {
    /// Structural checks in [`DerivationPlan::try_new`](crate::composition::DerivationPlan::try_new).
    Plan,
    /// Checking a complete proposal against the planning view, before writing.
    Closure,
    /// Checking a derived relation against the current transaction.
    Write,
}

impl fmt::Display for DerivationStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Plan => "plan construction",
            Self::Closure => "closure validation",
            Self::Write => "product insertion",
        })
    }
}

/// First failed derivation check. Indices are zero-based. Edges are ordered
/// by the declared roles. Keep the evidence within the authorized store view.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DerivationReason {
    /// The same trigger was supplied twice.
    ReusedInput { input: DerivationInput },
    /// The referenced product is the current product or a later one.
    ForwardReference { index: usize },
    /// An earlier product belongs to a different schema.
    CrossSchemaReference { index: usize },
    /// No eligible trigger for this ID. Closure also requires the first parallel instance.
    InvalidInput { id: ObjectId },
    /// The proposed rule differs from the schema's declaration.
    RuleMismatch,
    /// Ordered triggers do not meet at the same vertex.
    DisconnectedInputs {
        left_to: ObjectId,
        right_from: ObjectId,
    },
    /// The triggers compose to a different edge.
    EndpointMismatch {
        expected: [ObjectId; 2],
        actual: [ObjectId; 2],
    },
    /// A stored or previously proposed edge already covers these endpoints.
    DuplicateProduct { endpoints: [ObjectId; 2] },
    /// One edge required for closure but absent from the proposed result.
    MissingEdge {
        schema: SchemaId,
        endpoints: [ObjectId; 2],
    },
    /// An annotated schema blocked a required edge supplied later in the plan.
    /// The product index points to the first product in the way.
    SchemaOrder {
        expected: SchemaId,
        actual: SchemaId,
    },
    /// An unknown, unannotated or out-of-order schema remained in the plan.
    UnexpectedSchema { schema: SchemaId },
    /// The write did not supply exactly two distinct input IDs.
    InputCount { actual: usize },
    /// The product does not bind each annotated role exactly once.
    InvalidBindings,
    /// Neither order of these two inputs (in ascending ID order) proves this edge.
    InvalidWitness {
        inputs: [ObjectId; 2],
        endpoints: [ObjectId; 2],
    },
}

impl fmt::Display for DerivationReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReusedInput { .. } => "both triggers refer to the same input",
            Self::ForwardReference { .. } => "a trigger must refer to an earlier product",
            Self::CrossSchemaReference { .. } => "a trigger refers to another schema",
            Self::InvalidInput { .. } => "ineligible input relation",
            Self::RuleMismatch => "rule does not match the schema annotation",
            Self::DisconnectedInputs { .. } => "ordered triggers do not connect",
            Self::EndpointMismatch { .. } => "product endpoints differ from the composition",
            Self::DuplicateProduct { .. } => "product edge already present",
            Self::MissingEdge { .. } => "an edge required for closure is missing",
            Self::SchemaOrder { .. } => "products must follow lexicographic schema order",
            Self::UnexpectedSchema { .. } => "unexpected product schema or schema order",
            Self::InputCount { .. } => "two distinct input relations required",
            Self::InvalidBindings => "each annotated role must bind exactly once",
            Self::InvalidWitness { .. } => "neither input order proves the product",
        })
    }
}
