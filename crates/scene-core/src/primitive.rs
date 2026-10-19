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
    /// Right-triangle prism (wedge): cross-section in the XZ plane — right
    /// angle at (-sx/2, -sz/2), legs along +X and +Z, hypotenuse from
    /// (+sx/2, -sz/2) to (-sx/2, +sz/2) — extruded along Y (thickness sy),
    /// centred on origin. See [`MeshData::wedge_mesh`].
    Wedge { size: [f32; 3] },
    /// Sketch → extrude: a 2D profile of line + arc segments in the XZ
    /// plane (plan view), extruded along Y and centred on origin.
    /// Contours are DXF-style bulge vertices `[x, z, bulge]` where bulge =
    /// tan(θ/4) for the arc leaving the vertex (0 = straight line).
    /// Hole contours are subtracted from the outline. Meshed via csgrs
    /// (exact 2D booleans + extrusion); see [`MeshData::extrude_mesh`].
    Extrude { profile: SketchProfile },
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

/// A 2D sketch profile: one outer contour plus optional hole contours, all
/// as bulge vertices `[x, z, bulge]` in metres (plan view, +X right, +Z up
/// in plan). Contours must be closed implicitly (the last vertex connects
/// back to the first) and non-self-intersecting. Arcs: bulge = tan(θ/4)
/// where θ is the arc's included angle (DXF convention) — a positive bulge
/// is a counter-clockwise arc, i.e. it bulges to the RIGHT of travel (out
/// of a CCW contour); negative bulges left (into a CCW contour); 0 for a
/// straight segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchProfile {
    /// Outer contour, counter-clockwise in plan view.
    pub outline: Vec<[f32; 3]>,
    /// Hole contours (same format), subtracted from the outline.
    #[serde(default)]
    pub holes: Vec<Vec<[f32; 3]>>,
    /// Extrusion height along +Y (metres), centred on origin.
    pub height: f32,
}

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
            Primitive::Wedge { size } => MeshData::wedge_mesh(size),
            Primitive::Extrude { profile } => {
                MeshData::extrude_mesh(profile).unwrap_or_default()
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
                | Primitive::Wedge { .. }
                | Primitive::Extrude { .. }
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
            Primitive::Wedge { .. } => "wedge",
            Primitive::Extrude { .. } => "extrude",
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
        assert_eq!(Primitive::Wedge { size: [1.0; 3] }.kind_name(), "wedge");
    }
}
