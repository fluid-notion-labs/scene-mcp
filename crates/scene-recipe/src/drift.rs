//! Drift detection: compare a freshly rendered scene against the GLB
//! artifact currently on disk, keyed by `scene_id` (the stable id stored
//! in node extras). `--check` reports this without writing anything.

use std::collections::BTreeMap;

use serde::Serialize;

use scene_core::Scene;

/// One difference between the artifact on disk and a fresh render.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DriftEntry {
    /// `"added" | "removed" | "changed"`
    pub kind: &'static str,
    pub scene_id: u32,
    pub detail: String,
}

/// Summary of a drift comparison.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DriftReport {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub entries: Vec<DriftEntry>,
    /// Nodes with no `scene_id` (hand-built or foreign content in the
    /// artifact); counted, not compared.
    pub unkeyed: usize,
}

impl DriftReport {
    pub fn is_clean(&self) -> bool {
        self.added == 0 && self.removed == 0 && self.changed == 0
    }
}

/// Compare two scenes by `scene_id`. `new` is the fresh render, `old` is
/// the imported artifact. Both must have gone through an export/import
/// round trip so their nodes carry stable ids.
pub fn drift(new: &Scene, old: &Scene) -> DriftReport {
    let new_f = fingerprint(new);
    let old_f = fingerprint(old);
    let (new_map, old_map) = (&new_f.map, &old_f.map);

    let mut entries = Vec::new();
    let mut added = 0;
    let mut removed = 0;
    let mut changed = 0;

    for (id, fp) in new_map {
        match old_map.get(id) {
            None => {
                added += 1;
                entries.push(DriftEntry {
                    kind: "added",
                    scene_id: *id,
                    detail: format!("{} ({})", fp.name, fp.kind),
                });
            }
            Some(ofp) => {
                let mut diffs = Vec::new();
                if fp.name != ofp.name {
                    diffs.push(format!("name {:?} -> {:?}", ofp.name, fp.name));
                }
                if fp.kind != ofp.kind {
                    diffs.push(format!("kind {} -> {}", ofp.kind, fp.kind));
                }
                if fp.part_id != ofp.part_id {
                    diffs.push(format!(
                        "part {:?} -> {:?}",
                        ofp.part_id.as_deref().unwrap_or(""),
                        fp.part_id.as_deref().unwrap_or("")
                    ));
                }
                if fp.features != ofp.features {
                    diffs.push(format!(
                        "features {:?} -> {:?}",
                        ofp.features, fp.features
                    ));
                }
                if fp.joins != ofp.joins {
                    diffs.push(format!("joins {:?} -> {:?}", ofp.joins, fp.joins));
                }
                if fp.transform != ofp.transform {
                    diffs.push("transform".to_string());
                }
                if !diffs.is_empty() {
                    changed += 1;
                    entries.push(DriftEntry {
                        kind: "changed",
                        scene_id: *id,
                        detail: diffs.join("; "),
                    });
                }
            }
        }
    }
    for (id, fp) in old_map {
        if !new_map.contains_key(id) {
            removed += 1;
            entries.push(DriftEntry {
                kind: "removed",
                scene_id: *id,
                detail: format!("{} ({})", fp.name, fp.kind),
            });
        }
    }
    entries.sort_by_key(|e| e.scene_id);
    DriftReport {
        added,
        removed,
        changed,
        unkeyed: new_f.unkeyed + old_f.unkeyed,
        entries,
    }
}

/// Per-node fingerprint used for comparison.
#[derive(Clone, PartialEq)]
struct Fingerprint {
    name: String,
    kind: String,
    part_id: Option<String>,
    features: Vec<String>,
    joins: Vec<String>,
    /// Transform rounded to 0.1 mm so float noise never reads as drift.
    transform: [i64; 7],
}

struct Fingerprints {
    map: BTreeMap<u32, Fingerprint>,
    unkeyed: usize,
}

fn fingerprint(scene: &Scene) -> Fingerprints {
    let mut map = BTreeMap::new();
    let mut unkeyed = 0usize;
    walk(scene, scene_core::ROOT, &mut map, &mut unkeyed);
    Fingerprints { map, unkeyed }
}

fn walk(scene: &Scene, id: u32, map: &mut BTreeMap<u32, Fingerprint>, unkeyed: &mut usize) {
    let Ok(node) = scene.get_node(id) else { return };
    let scene_id = node.scene_id.unwrap_or(id); // export falls back to arena id
    if node.scene_id.is_none() && id != scene_core::ROOT {
        *unkeyed += 1;
    }
    let fp = Fingerprint {
        name: node.name.clone(),
        kind: node
            .mesh
            .as_ref()
            .map(|p| p.kind_name().to_string())
            .unwrap_or_else(|| "group".into()),
        part_id: node.part.as_ref().map(|p| p.part_id.clone()),
        features: node
            .part
            .as_ref()
            .map(|p| {
                let mut ids: Vec<String> = p.features.iter().map(|f| f.id.clone()).collect();
                ids.sort();
                ids
            })
            .unwrap_or_default(),
        joins: node
            .joins
            .iter()
            .map(|j| {
                let mut targets = j.to.clone();
                targets.sort();
                format!("{} -> {:?}", j.mine, targets)
            })
            .collect(),
        transform: round_transform(&node.transform),
    };
    map.insert(scene_id, fp);
    for &child in &node.children {
        walk(scene, child, map, unkeyed);
    }
}

/// Translation at 0.1 mm; quaternion at 1e-4, sign-normalized so q and
/// -q (the same rotation) never read as drift.
fn round_transform(t: &scene_core::Transform) -> [i64; 7] {
    const QS: f32 = 10_000.0;
    let mut r = t.rotation;
    // First significant component positive => canonical sign.
    let first = if r.w != 0.0 {
        r.w
    } else if r.x != 0.0 {
        r.x
    } else if r.y != 0.0 {
        r.y
    } else {
        r.z
    };
    if first < 0.0 {
        r = glam::Quat::from_xyzw(-r.x, -r.y, -r.z, -r.w);
    }
    [
        (t.translation.x * 10.0).round() as i64,
        (t.translation.y * 10.0).round() as i64,
        (t.translation.z * 10.0).round() as i64,
        (r.x * QS).round() as i64,
        (r.y * QS).round() as i64,
        (r.z * QS).round() as i64,
        (r.w * QS).round() as i64,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::JoinSpec;
    use crate::{check, parse, render};

    const SHED: &str = include_str!("../tests/shed.recipe.scene");

    /// Render a recipe, export, re-import — the round trip every drift
    /// comparison runs through.
    fn roundtrip(recipe: &crate::model::Recipe) -> Scene {
        let mut scene = Scene::new();
        render::render(recipe, &mut scene).unwrap();
        let bytes = scene_gltf::export_glb_bytes(&scene).unwrap();
        scene_gltf::import_glb_bytes(&bytes).unwrap()
    }

    #[test]
    fn identical_renders_have_no_drift() {
        let recipe = parse::parse_str(SHED).unwrap();
        assert!(check::validate(&recipe).is_empty());
        let a = roundtrip(&recipe);
        let b = roundtrip(&recipe);
        let report = drift(&a, &b);
        assert!(report.is_clean(), "{:?}", report.entries);
        assert_eq!((report.added, report.removed, report.changed), (0, 0, 0));
    }

    #[test]
    fn edited_recipe_shows_changed_and_added_nodes() {
        let recipe = parse::parse_str(SHED).unwrap();
        let old = roundtrip(&recipe);

        // Longer north wall: its studs move (changed) and one more stud
        // appears (added).
        let mut edited = parse::parse_str(SHED).unwrap();
        for s in &mut edited.surfaces {
            for st in &mut s.structures {
                if st.id.as_deref() == Some("shed") {
                    for w in &mut st.children {
                        if w.id.as_deref() == Some("wall-north") {
                            w.params.length = Some(7.0);
                        }
                    }
                }
            }
        }
        let new = roundtrip(&edited);
        let report = drift(&new, &old);
        assert!(report.added > 0, "expected added nodes, got {:?}", report.entries);
        assert!(report.changed > 0, "expected changed nodes, got {:?}", report.entries);
    }

    #[test]
    fn joined_posts_round_trip_without_drift() {
        let mut recipe = parse::parse_str(SHED).unwrap();
        recipe.surfaces[0].structures.push(crate::model::Node {
            node_type: crate::model::NodeType::Post,
            id: Some("post-a".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![JoinSpec { mine: "bear.head".into(), to: vec!["post-b".into()] }],
            inst: None,
            mirror: None,
            params: crate::model::Params { height: Some(2.0), ..Default::default() },
        });
        recipe.surfaces[0].structures.push(crate::model::Node {
            node_type: crate::model::NodeType::Post,
            id: Some("post-b".into()),
            name: None,
            transform: None,
            children: vec![],
            part: None,
            features: vec![],
            joins: vec![],
            inst: None,
            mirror: None,
            params: crate::model::Params { height: Some(2.0), ..Default::default() },
        });
        let a = roundtrip(&recipe);
        let b = roundtrip(&recipe);
        assert!(drift(&a, &b).is_clean());
    }
}
