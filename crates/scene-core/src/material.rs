//! Material families and designations attached to parts (feature #20).
//! The kind is a deliberately small family enum; the as-sold `spec` string
//! carries the detail (grade, thickness/BMT, R-value). Families and the
//! reasoning behind them live in `docs/materials.md`.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Broad material family. `spec` carries the detail, so the enum only needs
/// to distinguish families that behave differently downstream (rendering
/// tint, BOM grouping, validation rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MaterialKind {
    Timber,
    Steel,
    MetalSheet,
    FibreCement,
    Plasterboard,
    WoodPanel,
    Insulation,
    Membrane,
    Concrete,
    Masonry,
    Aac,
    Plastic,
    Glass,
    Other,
}

impl MaterialKind {
    /// Parse from the kebab-case serde form (also accepts camelCase and
    /// underscores), e.g. "fibre-cement", "FibreCement", "aac".
    pub fn parse(s: &str) -> Option<MaterialKind> {
        // camelCase -> kebab-case before normalising ("FibreCement" ->
        // "fibre-cement"), but keep acronym runs intact ("AAC" -> "aac").
        let mut kebab = String::with_capacity(s.len() + 2);
        for (i, ch) in s.trim().chars().enumerate() {
            if ch.is_uppercase() {
                let next_lower = s.trim()[i + 1..].chars().next().is_some_and(|n| n.is_lowercase());
                if i > 0 && next_lower {
                    kebab.push('-');
                }
                kebab.extend(ch.to_lowercase());
            } else if ch == '_' {
                kebab.push('-');
            } else {
                kebab.push(ch);
            }
        }
        let norm = kebab.to_ascii_lowercase();
        Some(match norm.as_str() {
            "timber" => MaterialKind::Timber,
            "steel" => MaterialKind::Steel,
            "metal-sheet" | "metalsheet" => MaterialKind::MetalSheet,
            "fibre-cement" => MaterialKind::FibreCement,
            "plasterboard" => MaterialKind::Plasterboard,
            "wood-panel" => MaterialKind::WoodPanel,
            "insulation" => MaterialKind::Insulation,
            "membrane" => MaterialKind::Membrane,
            "concrete" => MaterialKind::Concrete,
            "masonry" => MaterialKind::Masonry,
            "aac" => MaterialKind::Aac,
            "plastic" => MaterialKind::Plastic,
            "glass" => MaterialKind::Glass,
            "other" => MaterialKind::Other,
            _ => return None,
        })
    }
}

impl MaterialKind {
    /// Presentation tint used by GLB export and clients (sRGB [r,g,b] 0-1).
    /// Deliberately muted; values only need to be stable and
    /// distinguishable between families.
    pub fn base_color(self) -> [f32; 3] {
        match self {
            MaterialKind::Timber => [0.55, 0.40, 0.26],
            MaterialKind::Steel => [0.60, 0.63, 0.68],
            MaterialKind::MetalSheet => [0.45, 0.52, 0.60],
            MaterialKind::FibreCement => [0.78, 0.78, 0.74],
            MaterialKind::Plasterboard => [0.92, 0.92, 0.90],
            MaterialKind::WoodPanel => [0.62, 0.48, 0.32],
            MaterialKind::Insulation => [0.95, 0.85, 0.45],
            MaterialKind::Membrane => [0.35, 0.38, 0.42],
            MaterialKind::Concrete => [0.70, 0.70, 0.68],
            MaterialKind::Masonry => [0.60, 0.45, 0.38],
            MaterialKind::Aac => [0.88, 0.88, 0.84],
            MaterialKind::Plastic => [0.30, 0.55, 0.70],
            MaterialKind::Glass => [0.55, 0.75, 0.80],
            MaterialKind::Other => [0.62, 0.62, 0.62],
        }
    }
}

impl fmt::Display for MaterialKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            MaterialKind::Timber => "timber",
            MaterialKind::Steel => "steel",
            MaterialKind::MetalSheet => "metal sheet",
            MaterialKind::FibreCement => "fibre cement",
            MaterialKind::Plasterboard => "plasterboard",
            MaterialKind::WoodPanel => "wood panel",
            MaterialKind::Insulation => "insulation",
            MaterialKind::Membrane => "membrane",
            MaterialKind::Concrete => "concrete",
            MaterialKind::Masonry => "masonry",
            MaterialKind::Aac => "AAC",
            MaterialKind::Plastic => "plastic",
            MaterialKind::Glass => "glass",
            MaterialKind::Other => "other",
        })
    }
}

/// What a part is made of: family + as-sold designation + optional
/// treatment. Serialised inside the `part` extras blob via `PartInfo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub kind: MaterialKind,
    /// As-sold designation, e.g. "MGP10", "0.42 BMT Colorbond",
    /// "R2.5 glasswool", "13 mm standard".
    pub spec: String,
    /// Treatment/finish, e.g. "H2F", "galvanised", "fire-rated".
    pub treatment: Option<String>,
}

impl Material {
    pub fn new(kind: MaterialKind, spec: impl Into<String>) -> Self {
        Material { kind, spec: spec.into(), treatment: None }
    }

    /// Builder-style treatment setter.
    pub fn treated(mut self, treatment: impl Into<String>) -> Self {
        self.treatment = Some(treatment.into());
        self
    }
}

impl fmt::Display for Material {
    /// "timber MGP10", "steel 0.42 BMT (galvanised)".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind, self.spec)?;
        if let Some(t) = &self.treatment {
            write!(f, " ({t})")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_round_trips_kebab_case() {
        for (text, kind) in [
            ("timber", MaterialKind::Timber),
            ("fibre-cement", MaterialKind::FibreCement),
            ("metal-sheet", MaterialKind::MetalSheet),
            ("aac", MaterialKind::Aac),
            ("wood-panel", MaterialKind::WoodPanel),
        ] {
            let back: MaterialKind = serde_json::from_str(&format!("\"{text}\"")).unwrap();
            assert_eq!(back, kind);
            assert_eq!(serde_json::to_string(&kind).unwrap(), format!("\"{text}\""));
            assert_eq!(MaterialKind::parse(text), Some(kind));
        }
        assert_eq!(MaterialKind::parse("FibreCement"), Some(MaterialKind::FibreCement));
        assert_eq!(MaterialKind::parse("nope"), None);
    }

    #[test]
    fn material_displays_and_round_trips() {
        let m = Material::new(MaterialKind::Timber, "MGP10").treated("H2F");
        assert_eq!(m.to_string(), "timber MGP10 (H2F)");
        let back: Material = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(m, back);
        assert_eq!(
            Material::new(MaterialKind::MetalSheet, "0.42 BMT").to_string(),
            "metal sheet 0.42 BMT"
        );
    }
}
