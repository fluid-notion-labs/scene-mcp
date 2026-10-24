//! scene-core — arena-backed 3D scene tree, transforms, parametric
//! primitives and part metadata. No I/O, no MCP types; everything
//! serialises with serde so upper layers can persist or transport it.
//!
//! Belongs to the research doc `research/scene-mcp/README.md`.

pub mod arena;
pub mod fence;
pub mod error;
pub mod scan;
pub mod feature;
pub mod layout;
pub mod material;
pub mod mesh;
pub mod part;
pub mod primitive;
pub mod scene;
pub mod sweep;
pub mod texture;
pub mod transform;
pub mod validate;
pub mod voxels;
pub mod wallinfer;
pub mod wallgrid;

pub use arena::{Join, Node, NodeArena, NodeId, ROOT};
pub use error::SceneError;
pub use feature::{FeatureRole, SpatialFeature};
pub use mesh::MeshData;
pub use material::{Material, MaterialKind};
pub use part::PartInfo;
pub use primitive::Primitive;
pub use texture::TextureData;
pub use validate::{validate_joins, JoinIssue};
pub use scene::{BomEntry, Scene, TreeNode};
pub use transform::Transform;
pub use scene::Boundary;
