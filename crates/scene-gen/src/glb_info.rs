//! Minimal GLB inspection: parse the JSON chunk and report the model's
//! bounding box from the POSITION accessor `min`/`max` fields, plus a
//! suggested scale to match a known real-world footprint.
//!
//! Note: accessor min/max is the *local* geometry bounds; generated models
//! typically have (near-)identity node transforms, so this is a good
//! approximation of the exported model's extents. Good enough for scale
//! reporting; the authoritative check is visual, in the viewer.

use std::path::Path;

use serde_json::Value;

use crate::error::{Error, Result};

/// Bounding box `[min, max]` as `[x, y, z]` each, from POSITION accessors.
pub fn glb_bounds(path: impl AsRef<Path>) -> Result<([f64; 3], [f64; 3])> {
    let json = glb_json(path)?;
    let accessors = json
        .get("accessors")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Api("glb: no accessors".into()))?;

    // Map accessor index -> (min, max) for POSITION accessors.
    let mut pos_bounds: Vec<(Option<[f64; 3]>, Option<[f64; 3]>)> = Vec::new();
    for acc in accessors {
        let is_position = acc
            .get("type")
            .and_then(Value::as_str)
            .map(|t| t == "VEC3")
            .unwrap_or(false)
            && acc.get("min").is_some()
            && acc.get("max").is_some();
        // Heuristic: we cannot see the attribute name from the accessor
        // alone, so we take min/max pairs from VEC3 accessors that the mesh
        // primitives reference as POSITION (resolved below).
        let _ = is_position;
        let min = acc.get("min").and_then(parse_vec3);
        let max = acc.get("max").and_then(parse_vec3);
        pos_bounds.push((min, max));
    }

    let mut used: Option<([f64; 3], [f64; 3])> = None;
    if let Some(meshes) = json.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            for prim in mesh.get("primitives").and_then(Value::as_array).unwrap_or(&vec![]) {
                if let Some(idx) = prim
                    .pointer("/attributes/POSITION")
                    .and_then(Value::as_u64)
                {
                    if let Some((Some(min), Some(max))) =
                        pos_bounds.get(idx as usize).map(|b| (b.0, b.1))
                    {
                        used = Some(match used {
                            None => (min, max),
                            Some((mn, mx)) => (
                                [mn[0].min(min[0]), mn[1].min(min[1]), mn[2].min(min[2])],
                                [mx[0].max(max[0]), mx[1].max(max[1]), mx[2].max(max[2])],
                            ),
                        });
                    }
                }
            }
        }
    }

    used.ok_or_else(|| Error::Api("glb: no POSITION min/max found".into()))
}

/// Raw model dimensions `[x, y, z]` in model units.
pub fn glb_dims(path: impl AsRef<Path>) -> Result<[f64; 3]> {
    let (min, max) = glb_bounds(path)?;
    Ok([max[0] - min[0], max[1] - min[1], max[2] - min[2]])
}

/// Suggested non-uniform scale `[x, y, z]` so the model's x/z footprint
/// matches the given real-world `[width, depth]` in metres. Height is
/// scaled by the geometric mean of the two footprint factors, keeping
/// proportions plausible.
pub fn suggested_scale(dims: [f64; 3], footprint: [f64; 2]) -> [f64; 3] {
    let sx = if dims[0] > 1e-6 { footprint[0] / dims[0] } else { 1.0 };
    let sz = if dims[2] > 1e-6 { footprint[1] / dims[2] } else { 1.0 };
    let sy = (sx * sz).sqrt();
    [sx, sy, sz]
}

fn glb_json(path: impl AsRef<Path>) -> Result<Value> {
    let bytes = std::fs::read(path)?;
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err(Error::Api("not a GLB file".into()));
    }
    // GLB layout: 12-byte header, then chunks. Chunk = u32 length + u32
    // type + data. Chunk 0 (JSON, type 0x4E4F534A) data starts at byte 20.
    let chunk_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    if &bytes[16..20] != b"JSON" {
        return Err(Error::Api("glb: first chunk is not JSON".into()));
    }
    let end = (20 + chunk_len).min(bytes.len());
    serde_json::from_slice(&bytes[20..end]).map_err(|e| Error::Api(format!("glb json: {e}")))
}

fn parse_vec3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    if a.len() < 3 {
        return None;
    }
    Some([
        a[0].as_f64()?,
        a[1].as_f64()?,
        a[2].as_f64()?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggested_scale_matches_footprint() {
        // model is 2 x 1.5 x 3 (x, y, z), footprint target 10 x 12
        let s = suggested_scale([2.0, 1.5, 3.0], [10.0, 12.0]);
        assert!((s[0] - 5.0).abs() < 1e-9);
        assert!((s[2] - 4.0).abs() < 1e-9);
        assert!((s[1] - 20_f64.sqrt()).abs() < 1e-9);
    }
}
