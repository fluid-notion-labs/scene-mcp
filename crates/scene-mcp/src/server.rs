//! Tool surface: one MCP tool per scene-core operation, plus GLB
//! import/export (wired to scene-gltf) and the tree as a resource.

use std::path::PathBuf;
use std::sync::Mutex;

use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, ContentBlock, ErrorCode, ListResourcesResult, PaginatedRequestParams,
        ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
        ResourceContents, ServerCapabilities, ServerConfig,
    },
    schemars, tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{logs, photos, push};
use scene_core::{BomEntry, PartInfo, Primitive, Scene, SceneError, Transform, TreeNode};

/// Params types — serde Deserialize + JsonSchema, so rmcp generates the
/// input schemas for us.

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ViewerLogsParams {
    /// Return at most this many of the most recent entries (default: all).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PhotoParams {
    /// Photo id, as listed by get_viewer_photos.
    pub id: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetPhotoCameraParams {
    /// Photo id, as listed by get_viewer_photos.
    pub id: u32,
    /// Where the camera was when the photo was taken: [x, y, z] in scene metres.
    pub position: [f32; 3],
    /// Point in the scene the camera was looking at: [x, y, z] in metres.
    pub target: [f32; 3],
    /// Vertical field of view in degrees (default 50). Wider (e.g. 70+) for
    /// phone wide-angle shots, narrower (e.g. 30) for zoomed-in shots.
    pub fov: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SceneNewParams {
    /// Where the scene will be saved (GLB path).
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PathParams {
    /// Path to a GLB file.
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdParams {
    pub id: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateGroupParams {
    pub name: String,
    /// Parent node id; omit for scene root.
    pub parent: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddPrimitiveParams {
    /// "box" | "cylinder" | "plane"
    pub kind: String,
    pub name: String,
    /// Box: full [x, y, z] extents in metres. Cylinder: [radius, height].
    /// Plane: [width, depth]. Ignored fields are OK.
    pub dimensions: Vec<f32>,
    pub parent: Option<u32>,
    /// Optional position [x, y, z] in metres (Y-up).
    pub position: Option<Vec<f32>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetTransformParams {
    pub id: u32,
    pub translation: Option<Vec<f32>>,
    /// Rotation as [x, y, z, w] quaternion.
    pub rotation: Option<Vec<f32>>,
    pub scale: Option<Vec<f32>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RenameParams {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReparentParams {
    pub id: u32,
    /// New parent; omit to move to scene root.
    pub parent: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetPartInfoParams {
    pub id: u32,
    /// Stable part identity, e.g. "stud-90x45-mgp10".
    pub part_id: String,
    pub category: Option<String>,
    pub sku: Option<String>,
    pub supplier: Option<String>,
    /// Nominal size in metres [l, w, h].
    pub nominal_dimensions: Option<Vec<f32>>,
    /// Unit of sale: "each", "sheet", "lm", "m2"...
    pub unit: Option<String>,
    pub quantity: Option<f64>,
    pub material: Option<MaterialParams>,
    /// Short display text rendered by the viewer on the part itself
    /// (diagram labels, signage).
    pub label: Option<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MaterialParams {
    /// Material family: timber, steel, metal-sheet, fibre-cement,
    /// plasterboard, wood-panel, insulation, membrane, concrete, masonry,
    /// aac, plastic, glass, other.
    pub kind: String,
    /// As-sold designation: "MGP10", "0.42 BMT Colorbond", "R2.5 glasswool",
    /// "13 mm standard".
    pub spec: String,
    /// Treatment/finish: "H2F", "galvanised", "fire-rated".
    pub treatment: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetTreeParams {
    /// Root node id; omit for the whole scene.
    pub root: Option<u32>,
    /// Max depth (1 = children only).
    pub depth: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct BomParams {
    /// Aggregate over this subtree; omit for the whole scene.
    pub root: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListObjectsParams {
    /// Substring filter on names.
    pub filter: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExportGlbParams {
    /// Omit to save to the scene's current path.
    pub path: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportGlbParams {
    pub path: String,
    /// Parent for imported tree; omit for scene root.
    pub parent: Option<u32>,
}

#[derive(Debug, Serialize)]
struct ObjectSummary {
    id: u32,
    name: String,
    kind: String,
    part_id: Option<String>,
}

#[derive(Clone)]
pub struct SceneServer {
    tool_router: ToolRouter<Self>,
    state: std::sync::Arc<Mutex<SessionState>>,
}

struct SessionState {
    scene: Scene,
    path: Option<PathBuf>,
}

fn err(e: SceneError) -> McpError {
    McpError::new(ErrorCode::INVALID_PARAMS, e.to_string(), None)
}

fn tool_err(code: ErrorCode, msg: impl Into<String>) -> McpError {
    McpError::new(code, msg.into(), None)
}

/// Compact, greppable summary of a subtree.
fn tree_summary(node: &TreeNode) -> String {
    fn walk(n: &TreeNode, depth: usize, out: &mut String) {
        let indent = "  ".repeat(depth);
        let part = n.part_id.as_deref().map(|p| format!("  [{}]", p)).unwrap_or_default();
        out.push_str(&format!("{}{}#{} {}\n", indent, n.name, n.id, part));
        for c in &n.children {
            walk(c, depth + 1, out);
        }
    }
    let mut out = String::new();
    walk(node, 0, &mut out);
    out
}

#[tool_router(router = tool_router)]
impl SceneServer {
    pub fn new() -> Self {
        logs::start_poller();
        Self {
            tool_router: Self::tool_router(),
            state: std::sync::Arc::new(Mutex::new(SessionState {
                scene: Scene::new(),
                path: None,
            })),
        }
    }

    #[tool(description = "Start a new empty scene that will be saved to the given GLB path.")]
    fn scene_new(&self, Parameters(p): Parameters<SceneNewParams>) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().unwrap();
        st.scene = Scene::new();
        st.path = Some(PathBuf::from(&p.path));
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "New scene created. Save path: {}. Use add_primitive / create_group to build it.",
            p.path
        ))]))
    }

    #[tool(description = "Save the scene to its GLB path (or given path). Writes a single-file GLB.")]
    fn scene_save(&self) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let path = st.path.clone().ok_or_else(|| {
            tool_err(ErrorCode::INVALID_PARAMS, "no scene path set; call scene_new first")
        })?;
        scene_gltf::export_glb(&st.scene, &path).map_err(|e| {
            tool_err(ErrorCode::INTERNAL_ERROR, format!("export failed: {e}"))
        })?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("Saved {}", path.display()))]))
    }

    #[tool(description = "Open an existing GLB file as the current scene.")]
    fn scene_open(&self, Parameters(p): Parameters<PathParams>) -> Result<CallToolResult, McpError> {
        let scene = scene_gltf::import_glb(&PathBuf::from(&p.path)).map_err(|e| {
            tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}"))
        })?;
        let mut st = self.state.lock().unwrap();
        st.scene = scene;
        st.path = Some(PathBuf::from(&p.path));
        push::scene(&st.scene);
        let tree = tree_summary(&st.scene.get_tree(None, None).unwrap());
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Opened {}:\n{}", p.path, tree
        ))]))
    }

    #[tool(description = "List objects in the scene, optionally filtered by name substring.")]
    fn list_objects(
        &self,
        Parameters(p): Parameters<ListObjectsParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let tree = st.scene.get_tree(None, None).map_err(err)?;
        let mut objs: Vec<ObjectSummary> = Vec::new();
        fn collect(n: &TreeNode, objs: &mut Vec<ObjectSummary>) {
            objs.push(ObjectSummary {
                id: n.id,
                name: n.name.clone(),
                kind: n.kind.clone(),
                part_id: n.part_id.clone(),
            });
            n.children.iter().for_each(|c| collect(c, objs));
        }
        collect(&tree, &mut objs);
        let objs: Vec<_> = objs
            .into_iter()
            .filter(|o| p.filter.as_ref().map_or(true, |f| o.name.to_lowercase().contains(&f.to_lowercase())))
            .collect();
        let text = if objs.is_empty() {
            "No objects match.".to_string()
        } else {
            serde_json::to_string_pretty(&objs).unwrap()
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(description = "Get the scene tree as text (name#id, indented) and as JSON.")]
    fn get_tree(&self, Parameters(p): Parameters<GetTreeParams>) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let tree = st.scene.get_tree(p.root, p.depth).map_err(err)?;
        Ok(CallToolResult::success(vec![
            ContentBlock::text(tree_summary(&tree)),
            ContentBlock::text(serde_json::to_string_pretty(&tree).unwrap()),
        ]))
    }

    #[tool(description = "Get full details of one node by id (transform, mesh, part info).")]
    fn get_node(&self, Parameters(p): Parameters<IdParams>) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let node = st.scene.get_node(p.id).map_err(err)?;
        // Never serialize the raw mesh blob (imported meshes can be huge); a
        // summary keeps the response small and fast.
        let mesh = node.mesh.as_ref().map(|prim| {
            let (vertices, triangles) = prim.mesh_summary();
            json!({ "kind": prim.kind_name(), "vertices": vertices, "triangles": triangles })
        });
        let body = json!({
            "name": node.name,
            "parent": node.parent,
            "children": node.children,
            "transform": node.transform,
            "mesh": mesh,
            "part": node.part,
            "scene_id": node.scene_id,
        });
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(&body).unwrap(),
        )]))
    }

    #[tool(description = "Create a group node (container in the tree, e.g. 'Wall North').")]
    fn create_group(
        &self,
        Parameters(p): Parameters<CreateGroupParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().unwrap();
        let id = st.scene.add_group(&p.name, p.parent).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("Created group '{}' id={}", p.name, id))]))
    }

    #[tool(description = "Add a parametric primitive. kind=box: dimensions=[sx,sy,sz]; cylinder: [radius,height]; plane: [width,depth]. Metres, Y-up.")]
    fn add_primitive(
        &self,
        Parameters(p): Parameters<AddPrimitiveParams>,
    ) -> Result<CallToolResult, McpError> {
        let primitive = match p.kind.as_str() {
            "box" => Primitive::Box {
                size: dim3(&p.dimensions, "box needs [x, y, z]")?,
            },
            "cylinder" => {
                let d = dim2(&p.dimensions, "cylinder needs [radius, height]")?;
                Primitive::Cylinder { radius: d.0, height: d.1, segments: 32 }
            }
            "plane" => {
                let d = dim2(&p.dimensions, "plane needs [width, depth]")?;
                Primitive::Plane { width: d.0, depth: d.1 }
            }
            other => return Err(err(SceneError::UnknownKind(other.into()))),
        };
        let mut st = self.state.lock().unwrap();
        let transform = p
            .position
            .clone()
            .map(|v| Transform::at(glam::Vec3::from_slice(&v)));
        let id = st
            .scene
            .add_primitive(&p.name, primitive, p.parent, transform)
            .map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Added {} '{}' id={} ({})", p.kind, p.name, id,
            describe_position(&p.position),
        ))]))
    }

    #[tool(description = "Set a node's transform: translation [x,y,z] and/or rotation quaternion [x,y,z,w] and/or scale.")]
    fn set_transform(
        &self,
        Parameters(p): Parameters<SetTransformParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().unwrap();
        let mut t = st.scene.get_node(p.id).map_err(err)?.transform.clone();
        if let Some(v) = &p.translation {
            t.translation = glam::Vec3::from_slice(v);
        }
        if let Some(v) = &p.rotation {
            t.rotation = glam::Quat::from_xyzw(v[0], v[1], v[2], v[3]);
        }
        if let Some(v) = &p.scale {
            t.scale = glam::Vec3::from_slice(v);
        }
        st.scene.set_transform(p.id, t.clone()).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("Transform set on id={} (t={:?})", p.id, t.translation))]))
    }

    #[tool(description = "Rename a node.")]
    fn rename(&self, Parameters(p): Parameters<RenameParams>) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().unwrap();
        st.scene.rename(p.id, &p.name).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("Renamed id={} to '{}'", p.id, p.name))]))
    }

    #[tool(description = "Move a node under a new parent. Refuses cycles (cannot move into own subtree).")]
    fn reparent(&self, Parameters(p): Parameters<ReparentParams>) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().unwrap();
        st.scene.reparent(p.id, p.parent).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Moved id={} under {}",
            p.id,
            p.parent.map(|i| i.to_string()).unwrap_or_else(|| "root".into())
        ))]))
    }

    #[tool(description = "Delete a node and everything under it.")]
    fn delete(&self, Parameters(p): Parameters<IdParams>) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().unwrap();
        st.scene.delete(p.id).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("Deleted id={}", p.id))]))
    }

    #[tool(description = "Attach part metadata to a node (part_id, category, sku, supplier, nominal_dimensions [l,w,h] m, unit, quantity, material {kind, spec, treatment?}, label — short text rendered on the part in the viewer, notes).")]
    fn set_part_info(
        &self,
        Parameters(p): Parameters<SetPartInfoParams>,
    ) -> Result<CallToolResult, McpError> {
        let part = PartInfo {
            part_id: p.part_id.clone(),
            category: p.category.clone(),
            sku: p.sku.clone(),
            supplier: p.supplier.clone(),
            nominal_dimensions: p
                .nominal_dimensions
                .as_ref()
                .map(|v| scene_core::part::NominalDimensions {
                    l: v[0],
                    w: v[1],
                    h: v[2],
                }),
            unit: p.unit.clone(),
            quantity: p.quantity.unwrap_or(1.0),
            material: p
                .material
                .map(|m| {
                    Ok::<_, String>(scene_core::Material {
                        kind: scene_core::MaterialKind::parse(&m.kind)
                            .ok_or_else(|| format!("unknown material kind: {}", m.kind))?,
                        spec: m.spec.clone(),
                        treatment: m.treatment.clone(),
                    })
                })
                .transpose()
                .map_err(|e| McpError::invalid_params(e, None))?,
            label: p.label.clone(),
            notes: p.notes.clone(),
        };
        let mut st = self.state.lock().unwrap();
        st.scene.set_part_info(p.id, Some(part)).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Part '{}' set on id={}", p.part_id, p.id
        ))]))
    }

    #[tool(description = "Aggregate bill of materials over a subtree (or the whole scene): part_id, quantity, unit, material, node count.")]
    fn bill_of_materials(
        &self,
        Parameters(p): Parameters<BomParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let bom: Vec<BomEntry> = st.scene.bill_of_materials(p.root).map_err(err)?;
        let text = if bom.is_empty() {
            "No parts in this subtree.".to_string()
        } else {
            let mut out = String::from("part_id | qty | unit | material | nodes\n");
            for e in &bom {
                out.push_str(&format!(
                    "{} | {} | {} | {} | {}\n",
                    e.part_id,
                    fmt_qty(e.quantity),
                    e.unit.as_deref().unwrap_or("-"),
                    e.material.as_deref().unwrap_or("-"),
                    e.node_count
                ));
            }
            out.push_str(&serde_json::to_string_pretty(&bom).unwrap());
            out
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(description = "Export the current scene to a GLB file (defaults to the scene's save path).")]
    fn export_glb(
        &self,
        Parameters(p): Parameters<ExportGlbParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let path = p
            .path
            .map(PathBuf::from)
            .or_else(|| st.path.clone())
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no path given and no scene path set"))?;
        scene_gltf::export_glb(&st.scene, &path)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("export failed: {e}")))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!("Exported {}", path.display()))]))
    }

    #[tool(description = "Import a GLB file into the scene under a parent. Imported meshes are opaque in v0 (no geometry editing).")]
    fn import_glb(
        &self,
        Parameters(p): Parameters<ImportGlbParams>,
    ) -> Result<CallToolResult, McpError> {
        let imported = scene_gltf::import_glb(&PathBuf::from(&p.path))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}")))?;
        let mut st = self.state.lock().unwrap();
        // Merge: attach imported root's children under target parent.
        let target = p.parent.unwrap_or(scene_core::ROOT);
        let mut merged = st.scene.clone();
        let imported_root = imported.arena.root().children.clone();
        for child in imported_root {
            insert_subtree(&imported.arena, child, &mut merged, target)?;
        }
        st.scene = merged;
        push::scene(&st.scene);
        let tree = tree_summary(&st.scene.get_tree(None, None).unwrap());
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Imported {}:\n{}", p.path, tree
        ))]))
    }

    #[tool(description = "Get recent log messages from the browser viewer's console. The viewer posts its logs to scene-api; this tool relays them, so you can debug the viewer (load errors, SSE status, GLB parses) without a browser. Empty result means no viewer is connected or nothing has been logged.")]
    fn get_viewer_logs(
        &self,
        Parameters(p): Parameters<ViewerLogsParams>,
    ) -> Result<CallToolResult, McpError> {
        let text = logs::render(p.limit.map(|n| n as usize));
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(description = "List the reference photos the user uploaded in the viewer (\u{1f4f7} Picture button). Use get_viewer_photo to view one. Photos are the user's reference images of the real-world scene being recreated.")]
    fn get_viewer_photos(&self) -> Result<CallToolResult, McpError> {
        Ok(CallToolResult::success(vec![ContentBlock::text(photos::list())]))
    }

    #[tool(description = "View one reference photo uploaded in the viewer. Use get_viewer_photos first to list available photos and their ids. Returns the image itself, so you can actually see what the user photographed.")]
    fn get_viewer_photo(
        &self,
        Parameters(p): Parameters<PhotoParams>,
    ) -> Result<CallToolResult, McpError> {
        let (data, mime) = photos::fetch(p.id)
            .map_err(|e| tool_err(ErrorCode::INVALID_PARAMS, e))?;
        Ok(CallToolResult::success(vec![ContentBlock::Image(
            rmcp::model::ImageContent::new(data, mime),
        )]))
    }

    #[tool(description = "Set your estimated camera pose for a reference photo (where you judge the camera was when the photo was taken: position [x,y,z] metres, target [x,y,z] it looked at, optional vertical fov degrees, default 50). Study the photo first with get_viewer_photo. The viewer renders each posed photo as a camera frustum with the image attached; the user can toggle them with the viewer's \u{1f4d0} Cameras button.")]
    fn set_photo_camera(
        &self,
        Parameters(p): Parameters<SetPhotoCameraParams>,
    ) -> Result<CallToolResult, McpError> {
        photos::set_camera(p.id, p.position, p.target, p.fov)
            .map_err(|e| tool_err(ErrorCode::INVALID_PARAMS, e))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Camera pose set for photo #{} (position {:?} → target {:?}, fov {:.0})",
            p.id, p.position, p.target, p.fov.unwrap_or(50.0),
        ))]))
    }

    #[tool(description = "Remove the camera pose from a reference photo (the photo itself is kept).")]
    fn clear_photo_camera(
        &self,
        Parameters(p): Parameters<PhotoParams>,
    ) -> Result<CallToolResult, McpError> {
        photos::clear_camera(p.id)
            .map_err(|e| tool_err(ErrorCode::INVALID_PARAMS, e))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Camera pose cleared for photo #{}",
            p.id,
        ))]))
    }
}

fn insert_subtree(
    src: &scene_core::NodeArena,
    src_id: u32,
    dst: &mut Scene,
    dst_parent: u32,
) -> Result<(), McpError> {
    let node = src.get(src_id).ok_or_else(|| tool_err(ErrorCode::INTERNAL_ERROR, "bad import"))?;
    let mut copy = node.clone();
    copy.parent = None;
    copy.children = Vec::new();
    let new_id = dst.arena.insert(copy, dst_parent);
    for child in node.children.clone() {
        insert_subtree(src, child, dst, new_id)?;
    }
    Ok(())
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for SceneServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
        .with_server_info(rmcp::model::Implementation::new(
            "scene-mcp",
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(
            "3D scene authoring server. Build scenes with create_group and \
             add_primitive, tag nodes with set_part_info, aggregate with \
             bill_of_materials, export with export_glb. Metres, Y-up.",
        )
    }

    async fn list_resources(
        &self,
        _params: Option<PaginatedRequestParams>,
        _context: rmcp::service::RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, McpError> {
        let mut res = Resource::new("scene://tree", "Scene tree");
        res.description = Some("Current scene tree as JSON".into());
        res.mime_type = Some("application/json".into());
        Ok(ListResourcesResult::with_all_items(vec![res]))
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        _context: rmcp::service::RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, McpError> {
        if params.uri != "scene://tree" {
            return Err(tool_err(
                ErrorCode::RESOURCE_NOT_FOUND,
                format!("unknown resource {}", params.uri),
            ));
        }
        let st = self.state.lock().unwrap();
        let tree = st.scene.get_tree(None, None).map_err(err)?;
        let json = serde_json::to_string_pretty(&tree).unwrap();
        Ok(ReadResourceResult::new(vec![ResourceContents::TextResourceContents {
            uri: "scene://tree".into(),
            mime_type: Some("application/json".into()),
            text: json,
            meta: None,
        }])
        .into())
    }
}

fn dim3(v: &[f32], msg: &str) -> Result<[f32; 3], McpError> {
    if v.len() == 3 {
        Ok([v[0], v[1], v[2]])
    } else {
        Err(tool_err(ErrorCode::INVALID_PARAMS, msg))
    }
}

fn dim2(v: &[f32], msg: &str) -> Result<(f32, f32), McpError> {
    if v.len() == 2 {
        Ok((v[0], v[1]))
    } else {
        Err(tool_err(ErrorCode::INVALID_PARAMS, msg))
    }
}

fn describe_position(pos: &Option<Vec<f32>>) -> String {
    pos.as_ref()
        .map(|p| format!("at [{:.3}, {:.3}, {:.3}]", p[0], p[1], p[2]))
        .unwrap_or_else(|| "at origin".into())
}

fn fmt_qty(q: f64) -> String {
    if q.fract() == 0.0 {
        format!("{}", q as i64)
    } else {
        format!("{q}")
    }
}
