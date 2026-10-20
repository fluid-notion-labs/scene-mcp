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

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
