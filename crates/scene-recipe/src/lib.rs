//! scene-recipe — the recipe file (`recipe.scene`) is the source of truth;
//! the GLB is a build artifact. This crate owns the recipe format: model
//! (v1), parser (shebang + `//` comments wrapped JSON), canonical printing,
//! JSON Schema generation and structural validation.
//!
//! Design doc: cx `docs.architecture-gen-v1`. Layering: like scene-mcp and
//! scene-api, this is a thin frontend over scene-core's checked ops; the
//! renderer (render.rs, task 2) maps recipe data onto those ops.

pub mod check;
pub mod drift;
pub mod error;
pub mod expand;
pub mod model;
pub mod params;
pub mod parse;
pub mod render;
pub mod structures;

pub use drift::{DriftEntry, DriftReport};
pub use error::RecipeError;
pub use model::Recipe;
pub use params::{ParamInfo, describe, evaluate, substitute, ParamTable};
pub use render::{RenderError, RenderReport};

/// Current recipe schema version this crate reads and writes.
pub const SCHEMA_VERSION: u32 = model::RECIPE_VERSION;
