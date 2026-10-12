use crate::feature::SpatialFeature;
use crate::material::Material;
use serde::{Deserialize, Serialize};

/// Part metadata for a node, exported into glTF node `extras` under the
/// key `part`. Catalogue data (prices, suppliers) stays outside the glTF
/// and links by `part_id`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PartInfo {
    /// Stable identity, survives export/import round trips.
    pub part_id: String,
    pub category: Option<String>,
    pub sku: Option<String>,
    pub supplier: Option<String>,
    pub nominal_dimensions: Option<NominalDimensions>,
    /// Unit of sale, e.g. "each", "lm", "m2", "sheet".
    pub unit: Option<String>,
    /// Count for this node in a bill of materials.
    pub quantity: f64,
    /// What the part is made of; omitted for parts without a known material.
    pub material: Option<Material>,
    /// Short display text rendered by the viewer on the part itself
    /// (diagram node labels, signage). Distinct from `name` (tree label,
    /// always set) and `notes` (hover-only detail).
    pub label: Option<String>,
    pub notes: Option<String>,
    /// Semantic plane regions on this part (docs/materials.md §1–2).
    /// Never solid geometry — viewer overlays and validation rules.
    #[serde(default)]
    pub features: Vec<SpatialFeature>,
}

/// Nominal size in metres (l, w, h), matching how the item is sold.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NominalDimensions {
    pub l: f32,
    pub w: f32,
    pub h: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::FeatureRole;
    use crate::material::{Material, MaterialKind};

    #[test]
    fn part_info_round_trips() {
        let p = PartInfo {
            part_id: "timber-stud-90x45".into(),
            category: Some("stud walls".into()),
            sku: Some("BUN-123".into()),
            supplier: Some("Bunnings".into()),
            nominal_dimensions: Some(NominalDimensions { l: 2.4, w: 0.09, h: 0.045 }),
            unit: Some("each".into()),
            quantity: 12.0,
            material: Some(
                Material::new(MaterialKind::Timber, "MGP10")
                    .treated("H2F"),
            ),
            label: Some("Stud".into()),
            notes: None,
            features: vec![SpatialFeature::new(
                "fix.head",
                crate::feature::FeatureRole::Fix,
                [0.0, 2.4, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.09, 0.045],
                Some("2 skew nails".into()),
                None,
            )
            .unwrap()],
        };
        let back: PartInfo = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(p, back);
    }
}
