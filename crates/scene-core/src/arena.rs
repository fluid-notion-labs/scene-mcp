use serde::{Deserialize, Serialize};

use crate::part::PartInfo;
use crate::primitive::Primitive;
use crate::transform::Transform;

/// Handle into the arena. Slot 0 is always the implicit scene root.
pub type NodeId = u32;

/// The implicit root node's id.
pub const ROOT: NodeId = 0;

/// A join pairing: which feature of this node's part mates with which
/// feature of which other part. Pure data — `validate_scene` (#7) checks
/// pairings geometrically (planes coincide/overlap within tolerance).
/// Target addressing: node ids ("lining-wall-north"), instance copies
/// ("stud-bay@3"), or node-qualified feature ids ("stud-bay@3.fix.head").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Join {
    /// Feature id on this node's part, e.g. "attach.lining".
    pub mine: String,
    /// Target addresses (see above).
    pub to: Vec<String>,
}

/// A scene node: a named entry in the tree, optionally carrying a mesh
/// (parametric primitive or imported blob) and part metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub transform: Transform,
    /// None for group nodes.
    pub mesh: Option<Primitive>,
    /// Part metadata, stored in glTF node `extras` on export.
    pub part: Option<PartInfo>,
    /// Stable id from a previous export (node `extras.scene_id`), so
    /// identity survives export/import round trips. New nodes are None;
    /// export falls back to the arena id.
    pub scene_id: Option<NodeId>,
    /// Join pairings for this node's part; stored in glTF node `extras`
    /// (absent when empty, so foreign files and simple scenes stay clean).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<Join>,
}

/// Arena of nodes. Removal frees the slot for reuse; ids stay unique for
/// the lifetime of the arena. Export puts the stable id in node `extras`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeArena {
    nodes: Vec<Option<Node>>,
    free: Vec<u32>,
}

impl Default for NodeArena {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeArena {
    /// A fresh arena containing only the root node ("Scene").
    pub fn new() -> Self {
        let mut this = Self { nodes: Vec::new(), free: Vec::new() };
        let root = Node {
            name: "Scene".into(),
            parent: None,
            children: Vec::new(),
            transform: Transform::IDENTITY,
            mesh: None,
            part: None,
            scene_id: None,
            joins: Vec::new(),
        };
        this.nodes.push(Some(root));
        this
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.get(id as usize).map_or(false, |s| s.is_some())
    }

    pub fn get(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id as usize)?.as_ref()
    }

    pub fn get_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.get_mut(id as usize)?.as_mut()
    }

    /// Insert a node with the given parent; returns its new id.
    pub fn insert(&mut self, mut node: Node, parent: NodeId) -> NodeId {
        let id = match self.free.pop() {
            Some(slot) => {
                node.parent = Some(parent);
                self.nodes[slot as usize] = Some(node);
                slot
            }
            None => {
                node.parent = Some(parent);
                self.nodes.push(Some(node));
                (self.nodes.len() - 1) as u32
            }
        };
        self.get_mut(parent).expect("parent exists").children.push(id);
        id
    }

    /// Remove a node and its whole subtree. The root cannot be removed.
    pub fn remove_subtree(&mut self, id: NodeId) -> Result<(), crate::SceneError> {
        if id == ROOT {
            return Err(crate::SceneError::DeleteRoot);
        }
        let node = self.get(id).ok_or(crate::SceneError::NotFound(id))?;
        let parent = node.parent.expect("non-root has a parent");
        let children = std::mem::take(&mut self.get_mut(id).unwrap().children);
        for child in children {
            self.remove_subtree(child)?;
        }
        if let Some(p) = self.get_mut(parent) {
            p.children.retain(|&c| c != id);
        }
        self.nodes[id as usize] = None;
        self.free.push(id);
        Ok(())
    }

    /// Detach `id` from its parent (used by reparent before reattaching).
    pub fn detach(&mut self, id: NodeId) {
        if let Some(node) = self.get_mut(id) {
            if let Some(parent) = node.parent.take() {
                if let Some(p) = self.get_mut(parent) {
                    p.children.retain(|&c| c != id);
                }
            }
        }
    }

    /// Attach `id` as the last child of `parent` (already detached).
    pub fn attach(&mut self, id: NodeId, parent: NodeId) {
        self.get_mut(parent).expect("parent exists").children.push(id);
        self.get_mut(id).expect("node exists").parent = Some(parent);
    }

    pub fn root(&self) -> &Node {
        self.get(ROOT).expect("root always exists")
    }

    /// First node whose stable id (`extras.scene_id`) matches.
    pub fn find_by_scene_id(&self, scene_id: NodeId) -> Option<NodeId> {
        self.nodes
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|n| n.scene_id == Some(scene_id)))
            .map(|i| i as NodeId)
    }

    /// Depth-first walk of ids below (and including) `start`.
    pub fn subtree_ids(&self, start: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(node) = self.get(id) {
                for &c in &node.children {
                    stack.push(c);
                }
            }
        }
        out
    }

    /// Depth of a node from the root (root is depth 0).
    pub fn depth(&self, id: NodeId) -> usize {
        let mut d = 0;
        let mut cur = id;
        while let Some(node) = self.get(cur) {
            match node.parent {
                Some(p) => {
                    cur = p;
                    d += 1;
                }
                None => break,
            }
        }
        d
    }

    /// Number of live nodes (including root).
    pub fn len(&self) -> usize {
        self.nodes.iter().filter(|s| s.is_some()).count()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arena_with_groups() -> (NodeArena, NodeId, NodeId) {
        let mut arena = NodeArena::new();
        let a = arena.insert(Node::group("Wall A"), ROOT);
        let b = arena.insert(Node::group("Stud"), a);
        (arena, a, b)
    }

    #[test]
    fn insert_and_traverse() {
        let (arena, a, b) = arena_with_groups();
        assert_eq!(arena.subtree_ids(ROOT), vec![ROOT, a, b]);
        assert_eq!(arena.depth(b), 2);
    }

    #[test]
    fn remove_subtree_detaches_from_parent() {
        let (mut arena, a, _b) = arena_with_groups();
        arena.remove_subtree(a).unwrap();
        assert!(!arena.contains(a));
        assert!(arena.root().children.is_empty());
        assert_eq!(arena.len(), 1);
    }

    #[test]
    fn remove_root_errors() {
        let mut arena = NodeArena::new();
        assert!(matches!(
            arena.remove_subtree(ROOT),
            Err(crate::SceneError::DeleteRoot)
        ));
    }

    #[test]
    fn freed_slots_are_reused() {
        let (mut arena, a, _b) = arena_with_groups();
        arena.remove_subtree(a).unwrap();
        let c = arena.insert(Node::group("C"), ROOT);
        assert_eq!(c, a, "slot should be reused");
    }
}

impl Node {
    /// A group node: no mesh, identity transform.
    pub fn group(name: impl Into<String>) -> Node {
        Node {
            name: name.into(),
            parent: None,
            children: Vec::new(),
            transform: Transform::IDENTITY,
            mesh: None,
            part: None,
            scene_id: None,
            joins: Vec::new(),
        }
    }

    /// A node carrying a parametric primitive.
    pub fn primitive(name: impl Into<String>, mesh: Primitive) -> Node {
        Node { mesh: Some(mesh), ..Node::group(name) }
    }
}
