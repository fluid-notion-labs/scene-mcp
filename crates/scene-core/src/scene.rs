use serde::{Deserialize, Serialize};

use crate::arena::{Node, NodeArena, NodeId, ROOT};
use crate::feature::SpatialFeature;
use crate::part::PartInfo;
use crate::primitive::Primitive;
use crate::transform::Transform;
use crate::{SceneError, mesh};

/// The whole scene: an arena with an implicit root ("Scene").
/// Serialisable; the glTF layer turns this into GLB on save.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Scene {
    pub arena: NodeArena,
    /// Property/lot boundaries drawn over the terrain. Empty for foreign
    /// files and fresh scenes.
    #[serde(default)]
    pub boundaries: Vec<Boundary>,
    /// Root node ids of the recipe-owned generation scope: content a
    /// recipe render created and may clear on the next run. Persisted in
    /// glTF scene extras so a later render clears exactly these and
    /// preserves hand-built content. Empty for fresh scenes, foreign
    /// files, and artifacts not (yet) recipe-backed.
    #[serde(default)]
    pub recipe_owned: Vec<NodeId>,
}

/// One settable boundary line: a closed polygon on the ground plane
/// (points are [x, z]; the y is terrain-dependent and resolved at render
/// time). Persisted in glTF scene-level `extras.boundaries` so it
/// survives file copies and round trips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub points: Vec<[f64; 2]>,
}

/// Summary of a node for `get_tree`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeNode {
    pub id: NodeId,
    pub name: String,
    /// "group" | "box" | "cylinder" | "plane" | "imported"
    pub kind: String,
    pub part_id: Option<String>,
    /// Present only when non-identity, so default trees stay compact.
    pub transform: Option<Transform>,
    pub children: Vec<TreeNode>,
}

/// One aggregated line of a bill of materials.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BomEntry {
    pub part_id: String,
    pub category: Option<String>,
    pub unit: Option<String>,
    /// Rendered material ("timber MGP10 (H2F)") when the nodes carrying
    /// this part_id that have a material agree on it; None when no node has
    /// one or they disagree.
    pub material: Option<String>,
    /// Sum of per-node quantities.
    pub quantity: f64,
    /// How many nodes carry this part id.
    pub node_count: u32,
}

impl Scene {
    pub fn new() -> Self {
        Scene { arena: NodeArena::new(), boundaries: Vec::new(), recipe_owned: Vec::new() }
    }

    /// Replace all boundaries; returns the previous count.
    pub fn set_boundaries(&mut self, boundaries: Vec<Boundary>) -> usize {
        let prev = self.boundaries.len();
        self.boundaries = boundaries;
        prev
    }

    pub fn add_group(&mut self, name: &str, parent: Option<NodeId>) -> Result<NodeId, SceneError> {
        let parent = parent.unwrap_or(ROOT);
        self.check_parent(parent)?;
        Ok(self.arena.insert(Node::group(name), parent))
    }

    pub fn add_primitive(
        &mut self,
        name: &str,
        primitive: Primitive,
        parent: Option<NodeId>,
        transform: Option<Transform>,
    ) -> Result<NodeId, SceneError> {
        let parent = parent.unwrap_or(ROOT);
        self.check_parent(parent)?;
        let mut node = Node::primitive(name, primitive);
        node.transform = transform.unwrap_or(Transform::IDENTITY);
        let id = self.arena.insert(node, parent);
        // Parametric meshes have dimensions baked in; reject scale before
        // the caller ever sees the id.
        if self
            .arena
            .get(id)
            .and_then(|n| n.mesh.as_ref().map(|m| m.is_parametric()))
            .unwrap_or(false)
            && !is_unit_scale(&self.arena.get(id).unwrap().transform.scale)
        {
            self.arena.remove_subtree(id)?;
            return Err(SceneError::ScaleOnParametric(id));
        }
        Ok(id)
    }

    /// Find a node by its stable exported id (`extras.scene_id` in the
    /// GLB). This is the identity external clients (viewers) address
    /// nodes by across export/import round trips.
    pub fn find_by_scene_id(&self, scene_id: NodeId) -> Option<NodeId> {
        self.arena.find_by_scene_id(scene_id)
    }

    pub fn get_node(&self, id: NodeId) -> Result<&Node, SceneError> {
        self.arena.get(id).ok_or(SceneError::NotFound(id))
    }

    pub fn rename(&mut self, id: NodeId, name: &str) -> Result<(), SceneError> {
        self.arena.get_mut(id).ok_or(SceneError::NotFound(id))?.name = name.into();
        Ok(())
    }

    pub fn set_transform(&mut self, id: NodeId, transform: Transform) -> Result<(), SceneError> {
        {
            let node = self.arena.get(id).ok_or(SceneError::NotFound(id))?;
            if node.mesh.as_ref().is_some_and(|m| m.is_parametric())
                && !is_unit_scale(&transform.scale)
            {
                return Err(SceneError::ScaleOnParametric(id));
            }
        }
        self.arena.get_mut(id).ok_or(SceneError::NotFound(id))?.transform = transform;
        Ok(())
    }

    pub fn set_part_info(&mut self, id: NodeId, part: Option<PartInfo>) -> Result<(), SceneError> {
        self.arena.get_mut(id).ok_or(SceneError::NotFound(id))?.part = part;
        Ok(())
    }

    /// Replace a node's join pairings. Joins are node-level data (they
    /// reference the node's own features and other nodes' addresses).
    pub fn set_joins(&mut self, id: NodeId, joins: Vec<crate::arena::Join>) -> Result<(), SceneError> {
        self.arena.get_mut(id).ok_or(SceneError::NotFound(id))?.joins = joins;
        Ok(())
    }

    /// Replace the spatial features on a node's part. A node without part
    /// info gets a default one (empty part_id — BOM skips those), so
    /// features can be attached before a part is fully specified.
    pub fn set_part_features(
        &mut self,
        id: NodeId,
        features: Vec<SpatialFeature>,
    ) -> Result<(), SceneError> {
        let node = self.arena.get_mut(id).ok_or(SceneError::NotFound(id))?;
        node.part.get_or_insert_with(PartInfo::default).features = features;
        Ok(())
    }

    /// Move `id` under `new_parent` (None = root), refusing cycles.
    pub fn reparent(
        &mut self,
        id: NodeId,
        new_parent: Option<NodeId>,
    ) -> Result<(), SceneError> {
        let target = new_parent.unwrap_or(ROOT);
        if id == ROOT {
            return Err(SceneError::Cycle { moved: id, target });
        }
        if !self.arena.contains(id) {
            return Err(SceneError::NotFound(id));
        }
        if !self.arena.contains(target) {
            return Err(SceneError::NotFound(target));
        }
        // The target may not be the node itself or one of its descendants.
        if self.arena.subtree_ids(id).contains(&target) {
            return Err(SceneError::Cycle { moved: id, target });
        }
        self.arena.detach(id);
        self.arena.attach(id, target);
        Ok(())
    }

    /// Delete a node and its subtree.
    pub fn delete(&mut self, id: NodeId) -> Result<(), SceneError> {
        self.arena.remove_subtree(id)
    }

    /// Aggregated parts over the subtree rooted at `root` (None = whole scene).
    pub fn bill_of_materials(&self, root: Option<NodeId>) -> Result<Vec<BomEntry>, SceneError> {
        let start = root.unwrap_or(ROOT);
        if !self.arena.contains(start) {
            return Err(SceneError::NotFound(start));
        }
        let mut order: Vec<BomEntry> = Vec::new();
        let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        // part_id -> (material if nodes agree, conflict flag). Nodes without
        // a material don't conflict with ones that have one.
        let mut mats: std::collections::HashMap<String, (Option<String>, bool)> =
            std::collections::HashMap::new();
        for id in self.arena.subtree_ids(start) {
            let Some(node) = self.arena.get(id) else { continue };
            let Some(part) = &node.part else { continue };
            if part.part_id.is_empty() {
                continue;
            }
            let m = part.material.as_ref().map(|m| m.to_string());
            mats
                .entry(part.part_id.clone())
                .and_modify(|e| {
                    if let Some(m) = &m {
                        if e.1 {
                            return;
                        }
                        match &e.0 {
                            Some(prev) if prev != m => e.1 = true,
                            Some(_) => {}
                            None => e.0 = Some(m.clone()),
                        }
                    }
                })
                .or_insert((m, false));
            let entry = match index.get(&part.part_id) {
                Some(&i) => &mut order[i],
                None => {
                    order.push(BomEntry {
                        part_id: part.part_id.clone(),
                        category: part.category.clone(),
                        unit: part.unit.clone(),
                        material: part.material.as_ref().map(|m| m.to_string()),
                        quantity: 0.0,
                        node_count: 0,
                    });
                    index.insert(part.part_id.clone(), order.len() - 1);
                    order.last_mut().unwrap()
                }
            };
            entry.quantity += part.quantity;
            entry.node_count += 1;
        }
        for e in &mut order {
            e.material = match mats.get(&e.part_id) {
                Some((m, false)) => m.clone(),
                _ => None,
            };
        }
        order.sort_by(|a, b| a.part_id.cmp(&b.part_id));
        Ok(order)
    }

    /// Tree summary, optionally pruned at `max_depth` (1 = immediate children).
    pub fn get_tree(&self, root: Option<NodeId>, max_depth: Option<u32>) -> Result<TreeNode, SceneError> {
        let start = root.unwrap_or(ROOT);
        fn walk(
            arena: &NodeArena,
            id: NodeId,
            depth: u32,
            max_depth: Option<u32>,
        ) -> Result<TreeNode, SceneError> {
            let node = arena.get(id).ok_or(SceneError::NotFound(id))?;
            let kind = match &node.mesh {
                Some(p) => p.kind_name().to_string(),
                None => "group".to_string(),
            };
            let children = if max_depth.map_or(false, |md| depth + 1 >= md) {
                Vec::new()
            } else {
                node.children
                    .iter()
                    .filter_map(|&c| walk(arena, c, depth + 1, max_depth).ok())
                    .collect()
            };
            Ok(TreeNode {
                id,
                name: node.name.clone(),
                kind,
                part_id: node.part.as_ref().map(|p| p.part_id.clone()),
                transform: if node.transform == Transform::default() {
                    None
                } else {
                    Some(node.transform.clone())
                },
                children,
            })
        }
        walk(&self.arena, start, 0, max_depth)
    }

    /// Generate the mesh for a parametric node (None for groups/imported).
    pub fn node_mesh(&self, id: NodeId) -> Result<Option<mesh::MeshData>, SceneError> {
        let node = self.get_node(id)?;
        Ok(node.mesh.as_ref().map(|p| p.mesh()))
    }

    fn check_parent(&self, parent: NodeId) -> Result<(), SceneError> {
        if self.arena.contains(parent) {
            Ok(())
        } else {
            Err(SceneError::NotFound(parent))
        }
    }
}

/// Scale within epsilon of identity.
fn is_unit_scale(scale: &glam::Vec3) -> bool {
    (scale.x - 1.0).abs() < 1e-6
        && (scale.y - 1.0).abs() < 1e-6
        && (scale.z - 1.0).abs() < 1e-6
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{Material, MaterialKind};
    use glam::Vec3;

    fn wall_scene() -> (Scene, NodeId) {
        let mut scene = Scene::new();
        let wall = scene.add_group("Wall", None).unwrap();
        let stud = scene
            .add_primitive(
                "Stud 1",
                Primitive::Box { size: [0.045, 0.09, 2.4] },
                Some(wall),
                Some(Transform::at(glam::Vec3::new(0.0, 1.2, 0.0))),
            )
            .unwrap();
        scene
            .set_part_info(
                stud,
                Some(PartInfo {
                    part_id: "stud-90x45-mgp10".into(),
                    quantity: 1.0,
                    unit: Some("each".into()),
                    category: Some("stud walls".into()),
                    ..Default::default()
                }),
            )
            .unwrap();
        (scene, wall)
    }

    #[test]
    fn find_by_scene_id_round_trip() {
        // Fresh nodes have no stable id; after export+import the exported
        // scene_id comes back and is findable.
        let mut scene = Scene::new();
        let wall = scene.add_group("Wall", None).unwrap();
        assert!(scene.find_by_scene_id(wall).is_none());
        scene.arena.get_mut(wall).unwrap().scene_id = Some(7);
        assert_eq!(scene.find_by_scene_id(7), Some(wall));
        assert_eq!(scene.find_by_scene_id(8), None);
    }

    #[test]
    fn scale_rejected_on_parametric_nodes() {
        let (mut scene, wall) = wall_scene();
        let stud = scene.get_tree(None, None).unwrap().children[0].children[0].id;
        let t = Transform {
            scale: glam::Vec3::new(2.0, 1.0, 1.0),
            ..Transform::IDENTITY
        };
        assert!(matches!(
            scene.set_transform(stud, t.clone()),
            Err(SceneError::ScaleOnParametric(_))
        ));
        // scale on a group node is fine
        assert!(scene.set_transform(wall, t).is_ok());
        // identity-ish scale on a parametric node is fine
        let ident = Transform {
            scale: glam::Vec3::new(1.0, 1.0, 1.0),
            ..Transform::IDENTITY
        };
        assert!(scene.set_transform(stud, ident).is_ok());
    }

    #[test]
    fn add_primitive_rejects_scale_parametric() {
        let mut scene = Scene::new();
        let t = Transform {
            scale: glam::Vec3::new(1.0, 2.0, 1.0),
            ..Transform::IDENTITY
        };
        assert!(matches!(
            scene.add_primitive(
                "Fat stud",
                Primitive::Box { size: [0.045, 0.09, 2.4] },
                None,
                Some(t.clone()),
            ),
            Err(SceneError::ScaleOnParametric(_))
        ));
        // rolled back: arena back to root only
        assert_eq!(scene.get_tree(None, None).unwrap().children.len(), 0);
        // but scale on an imported node is allowed
        let imported = scene
            .add_primitive(
                "Imported",
                Primitive::Imported { mesh: mesh::MeshData::default(), texture: None },
                None,
                Some(t),
            )
            .unwrap();
        assert_eq!(scene.get_node(imported).unwrap().transform.scale.y, 2.0);
    }

    #[test]
    fn add_and_tree() {
        let (scene, wall) = wall_scene();
        let tree = scene.get_tree(None, None).unwrap();
        assert_eq!(tree.children.len(), 1);
        assert_eq!(tree.children[0].name, "Wall");
        assert_eq!(tree.children[0].children.len(), 1);
        assert_eq!(tree.children[0].children[0].kind, "box");
        assert!(scene.node_mesh(wall).unwrap().is_none());
    }

    #[test]
    fn tree_max_depth_prunes() {
        let (scene, wall) = wall_scene();
        let tree = scene.get_tree(Some(wall), Some(1)).unwrap();
        assert!(tree.children.is_empty());
    }

    #[test]
    fn tree_transform_only_when_non_identity() {
        let mut scene = Scene::new();
        let moved = scene
            .add_primitive(
                "moved",
                Primitive::Box { size: [1.0, 1.0, 1.0] },
                None,
                Some(Transform::at(Vec3::new(1.0, 2.0, 3.0))),
            )
            .unwrap();
        scene.add_primitive("plain", Primitive::Box { size: [1.0, 1.0, 1.0] }, None, None)
            .unwrap();
        let tree = scene.get_tree(None, None).unwrap();
        let by_id = |id: NodeId| tree.children.iter().find(|n| n.id == id).unwrap();
        assert_eq!(by_id(moved).transform.as_ref().unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
        assert!(tree.children.iter().find(|n| n.name == "plain").unwrap().transform.is_none());
    }

    #[test]
    fn bom_aggregates() {
        let (mut scene, wall) = wall_scene();
        // add a second stud with the same part id, quantity 2
        let s2 = scene
            .add_primitive("Stud 2", Primitive::Box { size: [0.045, 0.09, 2.4] }, Some(wall), None)
            .unwrap();
        scene
            .set_part_info(
                s2,
                Some(PartInfo { part_id: "stud-90x45-mgp10".into(), quantity: 2.0, ..Default::default() }),
            )
            .unwrap();
        let bom = scene.bill_of_materials(None).unwrap();
        assert_eq!(bom.len(), 1);
        assert_eq!(bom[0].part_id, "stud-90x45-mgp10");
        assert_eq!(bom[0].quantity, 3.0);
        assert_eq!(bom[0].node_count, 2);
    }

    #[test]
    fn bom_surfaces_material_when_consistent() {
        let (mut scene, wall) = wall_scene();
        // Second node, same part id and same material -> surfaced.
        let s2 = scene
            .add_primitive("Stud 2", Primitive::Box { size: [0.045, 0.09, 2.4] }, Some(wall), None)
            .unwrap();
        let mat = Material::new(MaterialKind::Timber, "MGP10").treated("H2F");
        scene
            .set_part_info(
                s2,
                Some(PartInfo {
                    part_id: "stud-90x45-mgp10".into(),
                    quantity: 2.0,
                    material: Some(mat.clone()),
                    ..Default::default()
                }),
            )
            .unwrap();
        let bom = scene.bill_of_materials(None).unwrap();
        assert_eq!(bom[0].material.as_deref(), Some("timber MGP10 (H2F)"));

        // Third node, same part id but a different material -> dropped.
        let s3 = scene
            .add_primitive("Stud 3", Primitive::Box { size: [0.045, 0.09, 2.4] }, Some(wall), None)
            .unwrap();
        scene
            .set_part_info(
                s3,
                Some(PartInfo {
                    part_id: "stud-90x45-mgp10".into(),
                    quantity: 1.0,
                    material: Some(Material::new(MaterialKind::Steel, "0.95 BMT")),
                    ..Default::default()
                }),
            )
            .unwrap();
        let bom = scene.bill_of_materials(None).unwrap();
        assert_eq!(bom[0].material, None);
    }

    #[test]
    fn bom_scoped_to_subtree() {
        let (mut scene, wall) = wall_scene();
        let other = scene.add_group("Other", None).unwrap();
        let _ = other;
        let bom = scene.bill_of_materials(Some(wall)).unwrap();
        assert_eq!(bom.len(), 1);
    }

    #[test]
    fn reparent_moves_node() {
        let (mut scene, wall) = wall_scene();
        let other = scene.add_group("Other", None).unwrap();
        scene.reparent(wall, Some(other)).unwrap();
        assert_eq!(scene.get_node(wall).unwrap().parent, Some(other));
        // root now has only "Other"
        assert_eq!(scene.arena.root().children, vec![other]);
    }

    #[test]
    fn reparent_into_own_subtree_is_cycle() {
        let (mut scene, wall) = wall_scene();
        let stud = scene.get_node(wall).unwrap().children[0];
        // wall into its own child
        assert!(matches!(
            scene.reparent(wall, Some(stud)),
            Err(SceneError::Cycle { .. })
        ));
        // and into itself
        assert!(matches!(
            scene.reparent(wall, Some(wall)),
            Err(SceneError::Cycle { .. })
        ));
        // scene state is unchanged
        assert_eq!(scene.get_node(wall).unwrap().parent, Some(crate::arena::ROOT));
        assert_eq!(scene.get_node(stud).unwrap().parent, Some(wall));
    }

    #[test]
    fn delete_removes_subtree() {
        let (mut scene, wall) = wall_scene();
        scene.delete(wall).unwrap();
        assert!(scene.get_node(wall).is_err());
        assert_eq!(scene.arena.len(), 1);
        let bom = scene.bill_of_materials(None).unwrap();
        assert!(bom.is_empty());
    }

    #[test]
    fn scene_round_trips_through_serde() {
        let (scene, _) = wall_scene();
        let json = serde_json::to_string(&scene).unwrap();
        let back: Scene = serde_json::from_str(&json).unwrap();
        assert_eq!(back.bill_of_materials(None).unwrap(), scene.bill_of_materials(None).unwrap());
        assert_eq!(back.get_tree(None, None).unwrap(), scene.get_tree(None, None).unwrap());
    }

    #[test]
    fn missing_ids_are_not_found() {
        let mut scene = Scene::new();
        assert!(matches!(
            scene.add_group("x", Some(42)),
            Err(SceneError::NotFound(_))
        ));
        assert!(matches!(scene.rename(42, "x"), Err(SceneError::NotFound(_))));
    }
}
