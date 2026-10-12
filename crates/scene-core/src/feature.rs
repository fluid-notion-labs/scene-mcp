//! Spatial features (feature #21): small oriented plane regions attached to
//! a part that carry meaning a naked box doesn't — where to nail, which
//! face takes lining, where a sheet edge must land. Design and role
//! vocabulary live in `docs/materials.md` §1–2; features are never rendered
//! as solid geometry, only as viewer overlays and (later, #7) validation
//! rules.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Semantic role of a feature plane. Deliberately small; roles earn their
/// place by being checkable by `validate_scene` (#7). Meanings in
/// `docs/materials.md` §1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeatureRole {
    /// Fasteners go here (nail/screw centres).
    Fix,
    /// Another part fastens or bonds to this face.
    Attach,
    /// Load-transfer / seating surface.
    Bear,
    /// An edge or void here must be backed by another part.
    Support,
    /// Junction to be sealed, gapped or taped.
    Seal,
    /// Setting-out reference (e.g. stud centres).
    Align,
    /// Keep-clear / service routing zone.
    Service,
}

impl FeatureRole {
    pub fn parse(s: &str) -> Option<FeatureRole> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "fix" => FeatureRole::Fix,
            "attach" => FeatureRole::Attach,
            "bear" => FeatureRole::Bear,
            "support" => FeatureRole::Support,
            "seal" => FeatureRole::Seal,
            "align" => FeatureRole::Align,
            "service" => FeatureRole::Service,
            _ => return None,
        })
    }
}

impl fmt::Display for FeatureRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FeatureRole::Fix => "fix",
            FeatureRole::Attach => "attach",
            FeatureRole::Bear => "bear",
            FeatureRole::Support => "support",
            FeatureRole::Seal => "seal",
            FeatureRole::Align => "align",
            FeatureRole::Service => "service",
        })
    }
}

/// A rectangle in the part's local space (metres, Y-up). The plane is given
/// by a centre (`origin`), a unit `normal` and a unit width axis `u`; the
/// height axis is always derived as `v = normal × u`, so the stored triple
/// can never skew. `size` is `[width, height]` along `u`/`v`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpatialFeature {
    /// Stable identity within the part, e.g. "fix.head", "attach.lining".
    pub id: String,
    pub role: FeatureRole,
    /// Centre of the plane, local metres.
    pub origin: [f32; 3],
    /// Unit normal (the plane's facing), local axes.
    pub normal: [f32; 3],
    /// Unit width axis, local axes. Orthogonalised against `normal` on
    /// construction; `v = normal × u`.
    pub u: [f32; 3],
    /// [width, height] along u/v, metres.
    pub size: [f32; 2],
    /// Free-text note ("2 skew nails", "lining fix spacing").
    pub note: Option<String>,
    /// Fastener/fix spacing in millimetres, for validation checks (#7).
    pub spacing_mm: Option<f64>,
}

impl SpatialFeature {
    /// Validate and build a feature: non-empty id, non-zero normal and
    /// width axis, positive size. `normal` is normalised; `u` is
    /// orthogonalised against `normal` and normalised; `v` is derived.
    pub fn new(
        id: &str,
        role: FeatureRole,
        origin: [f32; 3],
        normal: [f32; 3],
        u: [f32; 3],
        size: [f32; 2],
        note: Option<String>,
        spacing_mm: Option<f64>,
    ) -> Result<SpatialFeature, String> {
        if id.trim().is_empty() {
            return Err("feature id must not be empty".into());
        }
        if !origin.iter().all(|v| v.is_finite()) {
            return Err("origin must be finite".into());
        }
        if size.iter().any(|&s| !s.is_finite() || s <= 0.0) {
            return Err("size must be positive and finite".into());
        }
        let normal = normalize(normal).ok_or("normal must be non-zero")?;
        // Orthogonalise u against the normal, then normalise (Gram-Schmidt
        // step); falls back to any perpendicular axis when u is parallel
        // to the normal.
        let u = {
            let projected = sub(u, scale(normal, dot(u, normal)));
            match normalize(projected) {
                Some(u) => u,
                None => return Err("u must not be parallel to normal (pick a width axis in the plane)".into()),
            }
        };
        Ok(SpatialFeature {
            id: id.trim().to_string(),
            role,
            origin,
            normal,
            u,
            size,
            note,
            spacing_mm,
        })
    }

    /// Height axis, derived so it can never disagree with normal/u.
    pub fn v(&self) -> [f32; 3] {
        cross(self.normal, self.u)
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(a: [f32; 3]) -> Option<[f32; 3]> {
    let len = dot(a, a).sqrt();
    if len <= f32::EPSILON || !len.is_finite() {
        return None;
    }
    Some([a[0] / len, a[1] / len, a[2] / len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(origin: [f32; 3], normal: [f32; 3], u: [f32; 3]) -> Result<SpatialFeature, String> {
        SpatialFeature::new("fix.head", FeatureRole::Fix, origin, normal, u, [0.09, 0.045], None, None)
    }

    #[test]
    fn builds_and_orthonormalises() {
        // u not perpendicular to normal, unnormalised — constructor fixes it.
        let feat = f(
            [0.0, 1.2, 0.0],
            [0.0, 0.0, 2.0],
            [3.0, 0.0, 3.0],
        )
        .unwrap();
        assert_eq!(feat.normal, [0.0, 0.0, 1.0]);
        assert!((dot(feat.u, feat.u) - 1.0).abs() < 1e-6);
        assert!(dot(feat.u, feat.normal).abs() < 1e-6);
        let v = feat.v();
        assert!(dot(v, feat.normal).abs() < 1e-6 && dot(v, feat.u).abs() < 1e-6);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(f([0.0; 3], [0.0; 3], [1.0, 0.0, 0.0]).is_err(), "zero normal");
        assert!(f([0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]).is_err(), "u parallel to normal");
        assert!(SpatialFeature::new("", FeatureRole::Fix, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.1, 0.1], None, None).is_err());
        assert!(SpatialFeature::new("x", FeatureRole::Fix, [0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.1], None, None).is_err(), "zero width");
        assert!(SpatialFeature::new("x", FeatureRole::Fix, [f32::NAN, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.1, 0.1], None, None).is_err());
    }

    #[test]
    fn role_round_trips() {
        for (text, role) in [
            ("fix", FeatureRole::Fix),
            ("attach", FeatureRole::Attach),
            ("bear", FeatureRole::Bear),
            ("support", FeatureRole::Support),
            ("seal", FeatureRole::Seal),
            ("align", FeatureRole::Align),
            ("service", FeatureRole::Service),
        ] {
            assert_eq!(FeatureRole::parse(text), Some(role));
            assert_eq!(role.to_string(), text);
            assert_eq!(
                serde_json::from_str::<FeatureRole>(&format!("\"{text}\"")).unwrap(),
                role
            );
            assert_eq!(serde_json::to_string(&role).unwrap(), format!("\"{text}\""));
        }
        assert_eq!(FeatureRole::parse("nope"), None);
    }

    #[test]
    fn feature_round_trips_through_json() {
        let feat = SpatialFeature::new(
            "attach.lining",
            FeatureRole::Attach,
            [0.0, 1.2, 0.045],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0],
            [0.09, 2.4],
            Some("lining fix spacing".into()),
            Some(300.0),
        )
        .unwrap();
        let back: SpatialFeature =
            serde_json::from_str(&serde_json::to_string(&feat).unwrap()).unwrap();
        assert_eq!(feat, back);
    }
}
