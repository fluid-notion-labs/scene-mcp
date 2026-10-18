use thiserror::Error;

use crate::arena::NodeId;

/// Errors from scene tree operations.
#[derive(Debug, Error)]
pub enum SceneError {
    #[error("no node with id {0}")]
    NotFound(NodeId),
    #[error("cannot reparent node {moved} under {target}: would create a cycle")]
    Cycle { moved: NodeId, target: NodeId },
    #[error("cannot delete the root node")]
    DeleteRoot,
    #[error("node {0} is not a parametric primitive")]
    NotPrimitive(NodeId),
    #[error("node {0} is parametric (dimensions baked into the mesh); node scale must stay identity — resize via the primitive's dimensions instead")]
    ScaleOnParametric(NodeId),
    #[error("unknown primitive kind '{0}' (expected box | cylinder | plane | corrugated-sheet | wedge | extrude)")]
    UnknownKind(String),
    #[error("unknown part field '{0}'")]
    UnknownField(String),
}
