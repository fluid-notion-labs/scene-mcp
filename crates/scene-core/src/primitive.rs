use serde::{Deserialize, Serialize};

use crate::mesh::MeshData;
use crate::texture::TextureData;

/// Parametric primitive, regenerated from its dimensions. These cover the
/// v0 building blocks: studs, sheets, plasterboard and slabs are boxes with
/// real dimensions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Primitive {
    /// Axis-aligned box, full extents in metres.
    Box { size: [f32; 3] },
    /// Cylinder standing on the XZ plane, centred at origin, height along Y.
    Cylinder { radius: f32, height: f32, segments: u32 },
    /// Flat rectangle on the XZ plane (normal +Y), centred at origin.
    Plane { width: f32, depth: f32 },
    /// Corrugated metal sheet (Custom Orb profile): wave across the width,
    /// corrugations along the length, thickness = peak-to-peak profile depth.
    CorrugatedSheet { width: f32, length: f32, thickness: f32 },
    /// Opaque imported geometry (e.g. from a Blender GLB). Not editable in
    /// v0, but preserved verbatim on round trips. `texture` carries the
    /// source GLB's base-color texture (if the mesh had exactly one), so
    /// textured models round trip without re-encoding.
    Imported {
        mesh: MeshData,
        #[serde(default)]
        texture: Option<TextureData>,
    },
}

pub const DEFAULT_CYLINDER_SEGMENTS: u32 = 32;

impl Primitive {
    /// Mesh for the primitive at local scale 1 (dimensions are baked in,
    /// so node scale should stay identity for parametric nodes).
    pub fn mesh(&self) -> MeshData {
        match self {
            Primitive::Box { size } => MeshData::box_mesh(size),
            Primitive::Cylinder { radius, height, segments } => {
                MeshData::cylinder_mesh(*radius, *height, *segments)
            }
            Primitive::Plane { width, depth } => MeshData::plane_mesh(*width, *depth),
            Primitive::CorrugatedSheet { width, length, thickness } => {
                MeshData::corrugated_sheet_mesh(*width, *length, *thickness)
            }
            Primitive::Imported { mesh, .. } => mesh.clone(),
        }
    }

    /// True when dimensions are baked into the generated mesh, so node
    /// scale must stay identity (scaling would double-apply).
    pub fn is_parametric(&self) -> bool {
        matches!(
            self,
            Primitive::Box { .. }
                | Primitive::Cylinder { .. }
                | Primitive::Plane { .. }
                | Primitive::CorrugatedSheet { .. }
        )
    }

    /// Cheap summary without materializing/cloning the mesh: vertex and
    /// triangle counts. For parametric primitives the mesh is regenerated
    /// (small); for imported meshes the stored buffers are only read.
    pub fn mesh_summary(&self) -> (usize, usize) {
        match self {
            Primitive::Imported { mesh, .. } => (mesh.vertex_count(), mesh.triangle_count()),
            other => {
                let mesh = other.mesh();
                (mesh.vertex_count(), mesh.triangle_count())
            }
        }
    }

    /// Accepts "box" | "cylinder" | "plane" | "corrugated-sheet" for the
    /// MCP tool surface.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Primitive::Box { .. } => "box",
            Primitive::Cylinder { .. } => "cylinder",
            Primitive::Plane { .. } => "plane",
            Primitive::CorrugatedSheet { .. } => "corrugated-sheet",
            Primitive::Imported { .. } => "imported",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names_round_trip() {
        assert_eq!(Primitive::Box { size: [1.0; 3] }.kind_name(), "box");
        assert_eq!(
            Primitive::Imported { mesh: MeshData::default(), texture: None }.kind_name(),
            "imported"
        );
        assert_eq!(
            Primitive::CorrugatedSheet { width: 0.762, length: 1.8, thickness: 0.018 }.kind_name(),
            "corrugated-sheet"
        );
    }
}
