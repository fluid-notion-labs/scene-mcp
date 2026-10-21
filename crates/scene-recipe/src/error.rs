//! Error type for the recipe crate.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RecipeError {
    /// The JSON body itself failed to parse. Includes line/column context
    /// from serde_json when available.
    #[error("recipe parse error: {0}")]
    Json(#[from] serde_json::Error),

    /// Recipe declares a schema version this build doesn't understand.
    #[error("unsupported recipe version {found} (this build reads v{supported})")]
    UnsupportedVersion { found: u32, supported: u32 },

    /// Non-JSON problems with the raw recipe text.
    #[error("recipe error: {0}")]
    Parse(String),

    /// Structural validation failed (see `check::validate`).
    #[error("recipe validation failed:\n{}", errors.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n"))]
    Validation { errors: Vec<String> },

    /// A parameter expression references a name not in the `params` table.
    #[error("unknown parameter '{name}' (in '{expr}')")]
    UnknownParam { name: String, expr: String },

    /// A parameter expression depends on itself (directly or transitively).
    #[error("parameter dependency cycle: {0}")]
    ParamCycle(String),

    /// A parameter expression failed to evaluate (syntax, type, non-finite).
    #[error("bad parameter expression '{expr}': {reason}")]
    ParamExpression { expr: String, reason: String },

    /// A params entry has malformed metadata (bad shape, missing value,
    /// non-numeric bounds, non-scalar options…).
    #[error("bad parameter '{name}': {reason}")]
    BadParamMeta { name: String, reason: String },

    /// Authored parameters may not shadow built-in envelope parameter names.
    #[error("parameter name '{name}' is reserved (envelope_* names are built in from the envelope section)")]
    ReservedParam { name: String },

    /// A surface `derive` entry shadows a name from an outer scope
    /// (top-level params or envelope built-ins). Derive tables extend the
    /// scope; they never redefine it.
    #[error("surface derive '{name}' shadows an outer parameter (top-level params are already in scope for derive tables)")]
    ParamShadow { name: String },

    /// A `derive` table appears somewhere other than directly on a
    /// surface. Rejected up front — anything else would be silently
    /// dropped by the typed model.
    #[error("'derive' is only allowed directly on a surface (found at {path})")]
    MisplacedDerive { path: String },

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
