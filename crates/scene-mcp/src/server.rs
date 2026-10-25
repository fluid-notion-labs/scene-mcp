//! Tool surface: one MCP tool per scene-core operation, plus GLB
//! import/export (wired to scene-gltf) and the tree as a resource.

use std::path::{Path, PathBuf};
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

use crate::{logs, photos, picks, prep, push};
use scene_core::mesh::MeshData;
use scene_core::primitive::SketchProfile;
use scene_core::{
    BomEntry, FeatureRole, PartInfo, Primitive, Scene, SceneError,
    SpatialFeature, Transform, TreeNode,
};
use scene_geo::fetch_terrain;

/// 2D sketch profile for kind="extrude": line + arc contours in the XZ
/// plane (plan view, metres), extruded along Y.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExtrudeProfileParams {
    /// Outer contour vertices `[x, z, bulge]` (plan view, +X right, +Z up in
    /// plan). bulge = tan(θ/4) for the arc LEAVING the vertex; 0 = straight.
    pub outline: Vec<[f32; 3]>,
    /// Hole contours (same format), subtracted from the outline.
    #[serde(default)]
    pub holes: Vec<Vec<[f32; 3]>>,
    /// Extrusion height along +Y (metres), centred on origin.
    pub height: f32,
}

/// Params types — serde Deserialize + JsonSchema, so rmcp generates the
/// input schemas for us.

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ViewerLogsParams {
    /// Return at most this many of the most recent entries (default: all).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InferWallParams {
    /// Id of the pick to infer from (see get_picks). Omit for the most
    /// recent pick.
    pub pick_id: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InferTwoPicksParams {
    /// Id of the first pick (see get_picks). Required.
    pub pick_a: u64,
    /// Id of the second pick. Required.
    pub pick_b: u64,
}

/// Run the guided wall inference on a pick: POST /api/guided/wall.
fn pick_path(pick: &picks::Pick) -> String {
    // The viewer may send an absolute url; the server wants a cwd-relative path.
    if let Some(rest) = pick.url.strip_prefix("http://") {
        rest.find('/').map(|i| &rest[i..]).unwrap_or(&pick.url).trim_start_matches('/').to_string()
    } else {
        pick.url.trim_start_matches('/').to_string()
    }
}

fn call_infer_wall(pick: &picks::Pick) -> Result<String, String> {
    let base = crate::http::api_base().ok_or("scene-api url not configured")?;
    let path = pick_path(pick);
    let body = serde_json::json!({
        "url": path,
        "point": pick.point,
        "normal": pick.normal,
    });
    let resp = crate::http::http_post_json(&format!("{base}/api/guided/wall"), body.to_string().as_bytes())
        .map_err(|e| format!("infer request failed: {e}"))?;
    let text = String::from_utf8_lossy(&resp).into_owned();
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("bad infer response: {e} ({text})"))?;
    if let Some(err) = v.get("error") {
        return Err(format!("inference rejected: {err}"));
    }
    let has_t = v["has_thickness"].as_bool().unwrap_or(true);
    let thickness_line = if has_t {
        format!(
            "  thickness t = {:.1} mm, k = {} voxels, step = {:.1} mm",
            v["t"].as_f64().unwrap_or(0.0) * 1000.0,
            v["k"].as_u64().unwrap_or(0),
            v["step"].as_f64().unwrap_or(0.0) * 1000.0,
        )
    } else {
        "  thickness: NONE — single-surface wall (typical Meshy mesh); ask the user for the\n  construction thickness (e.g. double brick ~300 mm, brick veneer ~270 mm)".to_string()
    };
    Ok(format!(
        "Wall inferred from pick #{} ({}):\n  plane normal ({:.3}, {:.3}, {:.3}), offset {:.3}\n{}\n  {} samples, quality {:.0}%\n  extent (u0,u1,v0,v1) = {:.2}, {:.2}, {:.2}, {:.2} m around the pick\n  visible in the viewer as orange sample dots (toggle 'guided walls')",
        pick.id,
        pick.node.as_deref().unwrap_or("?"),
        v["normal"][0], v["normal"][1], v["normal"][2],
        v["offset"].as_f64().unwrap_or(0.0),
        thickness_line,
        v["samples"].as_u64().unwrap_or(0),
        v["quality"].as_f64().unwrap_or(0.0) * 100.0,
        v["extent"][0].as_f64().unwrap_or(0.0),
        v["extent"][1].as_f64().unwrap_or(0.0),
        v["extent"][2].as_f64().unwrap_or(0.0),
        v["extent"][3].as_f64().unwrap_or(0.0),
    ))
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
    /// Plane: [width, depth]. Ignored fields are OK. Not used by extrude
    /// (pass `profile` instead).
    #[serde(default)]
    pub dimensions: Vec<f32>,
    pub parent: Option<u32>,
    /// Optional position [x, y, z] in metres (Y-up).
    pub position: Option<Vec<f32>>,
    /// For kind="extrude": the 2D sketch profile.
    pub profile: Option<ExtrudeProfileParams>,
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
pub struct FeatureParams {
    /// Stable id within the part, e.g. "fix.head", "attach.lining".
    pub id: String,
    /// Semantic role: fix (fasteners go here), attach (another part
    /// fastens/bonds to this face), bear (load-transfer surface),
    /// support (edge/void must be backed), seal (junction to seal/tape),
    /// align (setting-out reference), service (keep-clear zone).
    pub role: String,
    /// Centre of the plane, node-local metres [x, y, z].
    pub origin: [f32; 3],
    /// Plane facing (unit normal), node-local axes [x, y, z].
    pub normal: [f32; 3],
    /// Width axis direction, node-local [x, y, z]. Orthogonalised against
    /// normal; the height axis is derived (normal × u).
    pub u: [f32; 3],
    /// Rectangle size [width, height] along u/v, metres.
    pub size: [f32; 2],
    /// Free-text note, e.g. "2 skew nails".
    pub note: Option<String>,
    /// Fastener/fix spacing in millimetres (validation fodder).
    pub spacing_mm: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetPartFeaturesParams {
    pub id: u32,
    /// The full replacement list of features for this part.
    pub features: Vec<FeatureParams>,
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
pub struct GetTerrainAreaParams {
    /// Latitude in decimal degrees (WGS84). Box center.
    pub lat: f64,
    /// Longitude in decimal degrees (WGS84). Box center.
    pub lon: f64,
    /// Patch size in metres (square, centered on lat/lon). E.g. 25000 = 25 km.
    /// Minimum 100 m.
    pub span_m: f64,
    /// Source zoom 0..19 (default: highest keeping ≤4 tiles/side, capped 18).
    /// Imagery is fetched at this zoom; DEM (terrarium) is clamped to z15.
    pub zoom: Option<u32>,
    /// Optional node name; default is "Terrain <lat>,<lon> <span>".
    pub name: Option<String>,
    /// Grid resolution, 32..=512 (default 256).
    pub samples: Option<u32>,
    /// Parent node id; omit for scene root.
    pub parent: Option<u32>,
    /// DEM provider id (see the provider registry; default "terrarium").
    pub provider: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetTerrainParams {
    /// Latitude in decimal degrees (WGS84).
    pub lat: f64,
    /// Longitude in decimal degrees (WGS84).
    pub lon: f64,
    /// Web-mercator zoom 0..15: higher = more detail, smaller patch.
    /// z12 ≈ 8 km patch, z14 ≈ 2 km, z15 ≈ 1 km. Default 13.
    pub zoom: Option<u32>,
    /// Grid resolution, 32..=256 (default 128; 256 = native DEM detail).
    pub samples: Option<u32>,
    /// Parent node id; omit for scene root.
    pub parent: Option<u32>,
    /// DEM provider id (see the provider registry; default "terrarium").
    pub provider: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportGlbParams {
    pub path: String,
    /// Parent for imported tree; omit for scene root.
    pub parent: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SweepBboxParams {
    /// GLB file to analyse (e.g. work/building-v2.glb).
    pub path: String,
    /// Number of slabs along the sweep axis (default 24).
    pub slabs: Option<u32>,
    /// Scale the report to real dimensions, e.g. "10x12" (width x depth, metres).
    pub footprint: Option<String>,
    /// Sweep axis: "y" (default, vertical), "x" or "z" (lateral).
    pub axis: Option<String>,
    /// Step detection threshold as fraction of max extent (default 0.05).
    pub threshold: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScanWallsParams {
    /// GLB file to analyse (e.g. work/decimated/building-v2-welded.glb).
    pub path: String,
    /// Scale the report to real dimensions, e.g. "10x12" (width x depth, metres).
    pub footprint: Option<String>,
    /// Probe cell size along the side and depth (metres, default 0.25).
    pub step: Option<f64>,
    /// Height slice thickness (metres, default 0.25).
    pub hstep: Option<f64>,
    /// Bottom of scanned band above bbox bottom (metres, default 0.3).
    pub hlo: Option<f64>,
    /// Top of scanned band above bbox bottom (metres, default 3.0).
    pub hhi: Option<f64>,
    /// How deep to probe inward from the bbox face (metres, default 4.0).
    pub margin: Option<f64>,
    /// Show the scan in the viewer: yellow wireframe box at the current
    /// probe position (throttled), plane boxes as sides complete. Boxes
    /// are drawn in the GLB's raw coordinate frame so they line up with
    /// the un-scaled model. Left visible after the scan; POST [] clears.
    pub visualize: Option<bool>,
    /// Pause per sweep step in ms when visualizing (default 200). 0 = run
    /// as fast as possible.
    pub pause_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct VoxelScanParams {
    /// GLB file to analyse (e.g. work/decimated/building-v2-welded-mat.glb).
    pub path: String,
    /// Scale to real dimensions, e.g. "10x12" (width x depth, metres).
    pub footprint: Option<String>,
    /// Voxel edge length in metres (default 0.5).
    pub voxel: Option<f64>,
    /// Spacing between voxel centers in metres (default = voxel).
    pub step: Option<f64>,
    /// Pause in ms after each solid voxel is found while visualizing
    /// (default 25; 0 = run without visualization pauses).
    /// Accepted for compatibility; no longer used for pacing.
    #[allow(dead_code)]
    pub sleep_ms: Option<u64>,
    /// Stream partial results while the sweep runs (printer animation).
    /// Default off: post once with the final set.
    pub animate: Option<bool>,
    /// Use the stored wall-grid fit (fit_wall_grid, same footprint scale):
    /// voxel edge = fitted step, grid anchored to the outer wall planes,
    /// plus interior-air flood fill in the report. Overrides voxel/step.
    pub align: Option<bool>,
    /// Include per-layer solid counts in the report.
    pub debug: Option<bool>,
}


#[derive(Debug, Deserialize, JsonSchema)]
pub struct LabelWallsParams {
    pub path: String,
    /// Scale to real dimensions, e.g. "10x12" (must match the fit).
    pub footprint: Option<String>,
    /// Draw the classified voxels in the viewer.
    pub visualize: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FitWallGridParams {
    pub path: String,
    /// Scale to real dimensions, e.g. "10x12" (width x depth, metres).
    pub footprint: Option<String>,
    /// Desired voxel edge in metres (default 0.09); k adapts.
    pub target_step: Option<f64>,
    /// Draw the fitted wall planes in the viewer.
    pub visualize: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DetectObjectsParams {
    pub image: String,
    /// Phrases to locate, e.g. ["the building", "bicycle"].
    pub targets: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PrepImageParams {
    pub image: String,
    /// Subject phrase to crop to. Defaults to "the building".
    pub target: Option<String>,
    /// Extra margin around the subject bbox (fraction of bbox size, 0.06 default).
    pub margin: Option<f64>,
    /// Clutter phrases to detect and remove with LaMa before cropping.
    pub remove: Option<Vec<String>>,
    /// Output directory. Defaults to tmp/prep.
    pub output: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InpaintImageParams {
    pub image: String,
    /// Mask image (white = remove), same dimensions as `image`.
    pub mask: String,
    /// Output directory for the cleaned image. Defaults to the image's directory.
    pub output: Option<String>,
}

#[derive(Debug, Serialize)]
struct ObjectSummary {
    id: u32,
    name: String,
    kind: String,
    part_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transform: Option<Transform>,
}

#[derive(Clone)]
pub struct SceneServer {
    tool_router: ToolRouter<Self>,
    state: std::sync::Arc<Mutex<SessionState>>,
}

struct SessionState {
    scene: Scene,
    path: Option<PathBuf>,
    /// Last successful `fit_wall_grid` result, consumed by `voxel_scan
    /// align: true`.
    fit: Option<scene_core::wallgrid::GridFit>,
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
        picks::start_poller();
        Self {
            tool_router: Self::tool_router(),
            state: std::sync::Arc::new(Mutex::new(SessionState {
                scene: Scene::new(),
                path: None,
                fit: None,
            })),
        }
    }

    #[tool(description = "Detect objects in a photo via text phrases (Workers AI moondream). Returns normalized bounding boxes per target: {target: [{x_min,y_min,x_max,y_max}]}.")]
    async fn detect_objects(
        &self,
        Parameters(p): Parameters<DetectObjectsParams>,
    ) -> Result<CallToolResult, McpError> {
        let image = PathBuf::from(&p.image);
        let targets = p.targets.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<serde_json::Value, String> {
            let mut out = serde_json::Map::new();
            for t in &targets {
                let boxes = prep::detect(t, &image).map_err(|e| e.to_string())?;
                out.insert(
                    t.clone(),
                    serde_json::to_value(&boxes).unwrap_or_default(),
                );
            }
            Ok(serde_json::Value::Object(out))
        })
        .await
        .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e.to_string()))?;
        let result = match result {
            Ok(v) => v,
            Err(e) => return Err(tool_err(ErrorCode::INTERNAL_ERROR, e)),
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::to_string_pretty(&result).unwrap(),
        )]))
    }

    #[tool(description = "Prep a photo for generative massing: detect the subject (e.g. 'the building'), optionally remove clutter (e.g. ['bicycle']) with LaMa inpainting, and crop to the subject. Writes cropped image (and mask/cleaned intermediates) to the output dir and returns the paths.")]
    async fn prep_image(
        &self,
        Parameters(p): Parameters<PrepImageParams>,
    ) -> Result<CallToolResult, McpError> {
        let target = p.target.clone().unwrap_or_else(|| "the building".into());
        let margin = p.margin.unwrap_or(0.06);
        let remove = p.remove.clone().unwrap_or_default();
        let out_dir = p.output.clone().unwrap_or_else(|| "tmp/prep".into());
        let image = PathBuf::from(&p.image);
        let result = tokio::task::spawn_blocking(move || -> Result<String, String> {
            prep::load_dotenv();
            std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
            let out = PathBuf::from(&out_dir);
            let (w, h) = prep::image_size(&image).map_err(|e| e.to_string())?;

            // 1. optional clutter removal on the full-res image
            let mut work_image = image.clone();
            let mut clutter_report = serde_json::Map::new();
            if !remove.is_empty() {
                let mut mask_boxes = Vec::new();
                for t in &remove {
                    let boxes = prep::detect(t, &image).map_err(|e| e.to_string())?;
                    clutter_report.insert(t.clone(), serde_json::json!(boxes));
                    mask_boxes.extend(boxes);
                }
                if !mask_boxes.is_empty() {
                    let mask = out.join(format!(
                        "{}-mask.png",
                        image.file_stem().unwrap().to_string_lossy()
                    ));
                    prep::make_mask(&image, &mask_boxes, &mask).map_err(|e| e.to_string())?;
                    work_image = prep::inpaint(&image, &mask, &out).map_err(|e| e.to_string())?;
                }
            }

            // 2. detect subject, crop with margin
            let boxes = prep::detect(&target, &work_image).map_err(|e| e.to_string())?;
            let subject = prep::largest(&boxes)
                .ok_or_else(|| format!("no detection for '{target}'"))?;
            let rect = subject.grown(margin).pixels(w, h);
            let stem = image.file_stem().unwrap().to_string_lossy();
            let cropped = out.join(format!("{stem}-prep.jpg"));
            prep::crop(&work_image, rect, &cropped).map_err(|e| e.to_string())?;

            let report = serde_json::json!({
                "image": image, "subject": target, "bbox": subject,
                "margin": margin, "clutter": clutter_report,
                "cleaned": work_image, "cropped": cropped,
            });
            let report_path = out.join(format!("{stem}-prep.json"));
            std::fs::write(&report_path, serde_json::to_string_pretty(&report).unwrap())
                .map_err(|e| e.to_string())?;
            Ok(format!(
                "cropped: {}\nbbox: {:?}\nclutter: {}\nreport: {}",
                cropped.display(),
                (rect.0, rect.1, rect.2, rect.3),
                if clutter_report.is_empty() { "none".into() } else { serde_json::to_string(&clutter_report).unwrap() },
                report_path.display(),
            ))
        })
        .await
        .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e.to_string()))?;
        let result = match result {
            Ok(text) => text,
            Err(e) => return Err(tool_err(ErrorCode::INTERNAL_ERROR, e)),
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(result)]))
    }

    #[tool(description = "Remove masked regions from a photo with LaMa inpainting (IOPaint in Docker, CPU). Mask: white = remove, same dimensions as the image. Returns the cleaned image path.")]
    async fn inpaint_image(
        &self,
        Parameters(p): Parameters<InpaintImageParams>,
    ) -> Result<CallToolResult, McpError> {
        let image = PathBuf::from(&p.image);
        let mask = PathBuf::from(&p.mask);
        let out_dir = p.output.clone().unwrap_or_else(|| {
            image
                .parent()
                .map(|d| d.to_path_buf())
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
        let result = tokio::task::spawn_blocking(move || {
            prep::inpaint(&image, &mask, Path::new(&out_dir))
                .map(|p| p.display().to_string())
        })
        .await
        .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e.to_string()))?;
        let result = match result {
            Ok(path) => path,
            Err(e) => return Err(tool_err(ErrorCode::INTERNAL_ERROR, e.to_string())),
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "cleaned: {result}"
        ))]))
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
                transform: n.transform.clone(),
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

    #[tool(description = "Add a parametric primitive. kind=box: dimensions=[sx,sy,sz]; cylinder: [radius,height]; plane: [width,depth]; corrugated-sheet: [width,length,thickness]; wedge: [sx,sy,sz] right-triangle prism — cross-section in XZ, right angle at (-sx/2,-sz/2), legs +X/+Z, hypotenuse (+sx/2,-sz/2)-(-sx/2,+sz/2), extruded along Y. kind=extrude: profile={outline:[[x,z,bulge],...], holes:[[...]], height:h} — 2D sketch of line+arc segments (DXF bulge=tan(θ/4): positive bulges RIGHT of travel, i.e. outward on a CCW outline; negative bulges into it; 0=straight; stored at the vertex the arc leaves) in the XZ plan view, extruded along Y, centred; holes subtract from the outline. Metres, Y-up.")]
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
            "corrugated-sheet" => {
                let d = dim3(&p.dimensions, "corrugated-sheet needs [width, length, thickness]")?;
                Primitive::CorrugatedSheet { width: d[0], length: d[1], thickness: d[2] }
            }
            "wedge" => {
                let d = dim3(&p.dimensions, "wedge needs [sx, sy, sz]")?;
                Primitive::Wedge { size: [d[0], d[1], d[2]] }
            }
            "extrude" => {
                let prof = p.profile.as_ref().ok_or_else(|| {
                    err(SceneError::UnknownKind(
                        "extrude needs a `profile` {outline, holes, height}".into(),
                    ))
                })?;
                let sketch = SketchProfile {
                    outline: prof.outline.clone(),
                    holes: prof.holes.clone(),
                    height: prof.height,
                };
                // Validate up front so agents get an immediate, readable
                // error instead of an empty mesh.
                MeshData::extrude_mesh(&sketch)
                    .map_err(|e| err(SceneError::UnknownKind(format!("extrude profile invalid: {e}"))))?;
                Primitive::Extrude { profile: sketch }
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
        // set_part_info is a full replace, but spatial features are managed
        // by set_part_features — keep whatever is already on the node.
        let existing_features = self
            .state
            .lock()
            .unwrap()
            .scene
            .get_node(p.id)
            .ok()
            .and_then(|n| n.part.as_ref())
            .map(|part| part.features.clone())
            .unwrap_or_default();
        let part = PartInfo {
            features: existing_features,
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

    #[tool(description = "Replace the spatial features (semantic plane regions) on a node's part: id, role (fix | attach | bear | support | seal | align | service), origin [x,y,z] node-local metres, normal [x,y,z], width axis u [x,y,z], size [width,height] along u/v, optional note and spacing_mm. The whole list is replaced each call. Planes are never rendered as solid geometry — the viewer shows them as translucent role-coloured overlays.")]
    fn set_part_features(
        &self,
        Parameters(p): Parameters<SetPartFeaturesParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut features = Vec::with_capacity(p.features.len());
        for f in &p.features {
            let role = FeatureRole::parse(&f.role)
                .ok_or_else(|| McpError::invalid_params(format!("unknown feature role: {} (expected fix | attach | bear | support | seal | align | service)", f.role), None))?;
            features.push(
                SpatialFeature::new(
                    &f.id,
                    role,
                    f.origin,
                    f.normal,
                    f.u,
                    f.size,
                    f.note.clone(),
                    f.spacing_mm,
                )
                .map_err(|e| McpError::invalid_params(format!("feature '{}': {e}", f.id), None))?,
            );
        }
        let mut st = self.state.lock().unwrap();
        st.scene.set_part_features(p.id, features).map_err(err)?;
        push::scene(&st.scene);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "{} feature(s) set on id={}",
            p.features.len(), p.id
        ))]))
    }

    #[tool(description = "Introspect the spatial features attached to a node's part: id, role, plane (origin/normal/u, size), note, spacing. Returns a text table plus JSON. Empty result means the node has no features yet — set them with set_part_features.")]
    fn get_part_features(
        &self,
        Parameters(p): Parameters<IdParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().unwrap();
        let node = st.scene.get_node(p.id).map_err(err)?;
        let features = node
            .part
            .as_ref()
            .map(|part| part.features.as_slice())
            .unwrap_or(&[]);
        if features.is_empty() {
            return Ok(CallToolResult::success(vec![ContentBlock::text(
                format!("No spatial features on id={p_id}.", p_id = p.id),
            )]));
        }
        let mut text = String::from("id | role | origin | normal | size (u x v) | note\n");
        for f in features {
            text.push_str(&format!(
                "{} | {} | ({:.3}, {:.3}, {:.3}) | ({:.2}, {:.2}, {:.2}) | {:.3} x {:.3} | {}\n",
                f.id,
                f.role,
                f.origin[0], f.origin[1], f.origin[2],
                f.normal[0], f.normal[1], f.normal[2],
                f.size[0], f.size[1],
                f.note.as_deref().unwrap_or("-"),
            ));
        }
        text.push_str(&serde_json::to_string_pretty(features).unwrap());
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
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

    #[tool(description = "Import a real-world terrain patch centred on a lat/lon: heightmap mesh from Mapzen/AWS terrain tiles with a draped Esri World Imagery texture. Metres, Y-up; the ground at the request point is y=0 (its real elevation is reported). Patch spans one web-mercator tile: z12 ≈ 8 km wide, z14 ≈ 2 km, z15 ≈ 1 km. Attribution is stored in the node's part notes.")]
    async fn get_terrain(
        &self,
        Parameters(p): Parameters<GetTerrainParams>,
    ) -> Result<CallToolResult, McpError> {
        let zoom = p.zoom.unwrap_or(13);
        let samples = p.samples.unwrap_or(128);
        let (lat, lon) = (p.lat, p.lon);
        let patch = tokio::task::spawn_blocking(move || {
            fetch_terrain(lat, lon, zoom, samples, p.provider.as_deref())
        })
            .await
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("terrain fetch panicked: {e}")))?
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("terrain fetch failed: {e}")));
        let patch = patch?;

        let name = format!("Terrain {:.4},{:.4} z{}", p.lat, p.lon, patch.zoom);
        let mut st = self.state.lock().unwrap();
        let id = st
            .scene
            .add_primitive(
                &name,
                Primitive::Imported { mesh: patch.mesh, texture: Some(patch.texture) },
                p.parent,
                Some(Transform::at(glam::Vec3::ZERO)),
            )
            .map_err(err)?;
        // Provenance + attribution ride the part record, so they survive
        // the GLB round trip in extras.part.
        st.scene
            .set_part_info(
                id,
                Some(PartInfo {
                    part_id: format!("terrain-z{}-x{}-y{}", patch.zoom, patch.tile_x, patch.tile_y),
                    notes: Some(patch.attribution.clone()),
                    ..Default::default()
                }),
            )
            .map_err(err)?;
        push::scene(&st.scene);
        let size_m = scene_geo::tile_size_meters(p.lat, patch.zoom);
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Added '{}' id={} — tile z{} x{} y{} ({} m wide), elevation at request point {:.1} m ASL (mesh y=0 there; terrain hangs below). {} verts, {} tris, textured. Attribution: {}",
            name, id, patch.zoom, patch.tile_x, patch.tile_y,
            (size_m * 10.0).round() / 10.0,
            patch.elevation_at_point,
            st.scene.node_mesh(id).ok().and_then(|m| m).map(|m| m.vertex_count()).unwrap_or(0),
            st.scene.node_mesh(id).ok().and_then(|m| m).map(|m| m.triangle_count()).unwrap_or(0),
            patch.attribution,
        ))]))
    }

    #[tool(description = "Import a real-world terrain patch covering a square area (span_m metres per side, 100..300000) centered on a lat/lon, stitched from multiple map tiles with one draped aerial-image mosaic. Metres, Y-up; ground at the request point is y=0 (its real elevation is reported). Imagery zoom 0..19 (default: highest keeping ≤4 tiles/side, capped 18); elevation data is clamped to z15 source tiles. Use for areas spanning several single-tile patches (e.g. span_m 25000 = 25 km) or sub-km lots with fine imagery. Attribution is stored in the node's part notes.")]
    async fn get_terrain_area(
        &self,
        Parameters(p): Parameters<GetTerrainAreaParams>,
    ) -> Result<CallToolResult, McpError> {
        let zoom = p.zoom.unwrap_or_else(|| scene_geo::default_area_zoom(p.lat, p.span_m));
        let samples = p.samples.unwrap_or(256);
        let (lat, lon, span) = (p.lat, p.lon, p.span_m);
        let patch = tokio::task::spawn_blocking(move || {
            scene_geo::fetch_terrain_area(lat, lon, span, zoom, samples, p.provider.as_deref())
        })
        .await
        .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("terrain fetch panicked: {e}")))?
        .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("terrain fetch failed: {e}")));
        let patch = patch?;

        let name = p.name.clone().unwrap_or_else(|| {
            if patch.span_m >= 1000.0 {
                format!(
                    "Terrain {:.4},{:.4} {:.0}km",
                    p.lat,
                    p.lon,
                    patch.span_m / 1000.0
                )
            } else {
                format!("Terrain {:.4},{:.4} {:.0}m", p.lat, p.lon, patch.span_m)
            }
        });
        let mut st = self.state.lock().unwrap();
        let id = st
            .scene
            .add_primitive(
                &name,
                Primitive::Imported { mesh: patch.mesh, texture: Some(patch.texture) },
                p.parent,
                Some(Transform::at(glam::Vec3::ZERO)),
            )
            .map_err(err)?;
        let (x0, y0, x1, y1) = patch.tiles;
        let tile_range = if (x0, y0) == (x1, y1) {
            format!("x{x0} y{y0}")
        } else {
            format!("x{x0}-{x1} y{y0}-{y1}")
        };
        st.scene
            .set_part_info(
                id,
                Some(PartInfo {
                    part_id: format!("terrain-area-z{}-{}", patch.zoom, tile_range.replace(' ', "")),
                    notes: Some(patch.attribution.clone()),
                    ..Default::default()
                }),
            )
            .map_err(err)?;
        push::scene(&st.scene);
        let span_txt = if patch.span_m >= 1000.0 {
            format!("{:.0} km", patch.span_m / 1000.0)
        } else {
            format!("{:.0} m", patch.span_m)
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Added '{}' id={} — {} square at z{} (tiles {}), elevation at request point {:.1} m ASL (mesh y=0 there). {} verts, {} tris, textured. Attribution: {}",
            name, id, span_txt, patch.zoom, tile_range,
            patch.elevation_at_point,
            st.scene.node_mesh(id).ok().and_then(|m| m).map(|m| m.vertex_count()).unwrap_or(0),
            st.scene.node_mesh(id).ok().and_then(|m| m).map(|m| m.triangle_count()).unwrap_or(0),
            patch.attribution,
        ))]))
    }

    #[tool(description = "Bounding-box sweep analysis of a GLB file's mesh. Slices the mesh into slabs along an axis and reports width/depth extent per slab, plus detected steps (feature boundaries: roof start, protrusions, wall-mounted units). Use axis \"y\" for the vertical profile, \"x\"/\"z\" for lateral profiles. Optionally scales the report to real dimensions via footprint \"WxD\" in metres.")]
    fn sweep_bbox(
        &self,
        Parameters(p): Parameters<SweepBboxParams>,
    ) -> Result<CallToolResult, McpError> {
        let scene = scene_gltf::import_glb(&PathBuf::from(&p.path))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}")))?;
        let slabs = p.slabs.unwrap_or(24).max(2) as usize;
        let threshold = p.threshold.unwrap_or(0.05) as f32;
        let axis = p
            .axis
            .as_deref()
            .and_then(|a| a.chars().next())
            .unwrap_or('y');
        let tris = scene_core::sweep::triangles(&scene)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("triangles failed: {e}")))?;
        if tris.is_empty() {
            return Err(tool_err(
                ErrorCode::INVALID_PARAMS,
                "no imported mesh triangles found",
            ));
        }
        let scale: [f64; 3] = match &p.footprint {
            Some(fp) => {
                let (w, d) = fp
                    .split_once(['x', 'X'])
                    .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, format!("footprint expects WxD, got {fp}")))?;
                let w: f64 = w.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint width: {fp}")))?;
                let d: f64 = d.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint depth: {fp}")))?;
                let (mins, maxs) = scene_core::sweep::bbox(&tris);
                let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                scene_core::sweep::suggested_scale(dims, [w, d])
            }
            None => [1.0; 3],
        };
        let scaled = p.footprint.is_some();
        let out = scene_core::sweep::report(&tris, axis, slabs, threshold, scale, scaled);
        Ok(CallToolResult::success(vec![ContentBlock::text(out)]))
    }

    #[tool(description = "Wall-plane search inside a GLB's bounding box. For each of the four vertical sides (x-, x+, z-, z+), probes small cells inward from the bounding-box face and records the first mesh hit per cell; then extracts the dominant distance clusters (planes). The dominant plane per side is where the wall mostly is. Returns per-side histograms, extracted planes (distance, coverage, height extent, extent along the side) and ASCII face maps. Use footprint \"10x12\" to scale to real dimensions.")]
    fn scan_walls(
        &self,
        Parameters(p): Parameters<ScanWallsParams>,
    ) -> Result<CallToolResult, McpError> {
        let scene = scene_gltf::import_glb(&PathBuf::from(&p.path))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}")))?;
        let tris = scene_core::sweep::triangles(&scene)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("triangles failed: {e}")))?;
        if tris.is_empty() {
            return Err(tool_err(
                ErrorCode::INVALID_PARAMS,
                "no imported mesh triangles found",
            ));
        }
        let scale: [f64; 3] = match &p.footprint {
            Some(fp) => {
                let (w, d) = fp
                    .split_once(['x', 'X'])
                    .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, format!("footprint expects WxD, got {fp}")))?;
                let w: f64 = w.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint width: {fp}")))?;
                let d: f64 = d.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint depth: {fp}")))?;
                let (mins, maxs) = scene_core::sweep::bbox(&tris);
                let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                scene_core::sweep::suggested_scale(dims, [w, d])
            }
            None => [1.0; 3],
        };
        let params = scene_core::scan::ScanParams {
            step: p.step.unwrap_or(0.25),
            hstep: p.hstep.unwrap_or(0.25),
            hlo: p.hlo.unwrap_or(0.3),
            hhi: p.hhi.unwrap_or(3.0),
            margin: p.margin.unwrap_or(4.0),
        };
        // Visualization: yellow probe box at the current column (throttled
        // to ~4 Hz), plane boxes as sides complete. Coordinates are
        // divided by the scale so boxes line up with the raw GLB the
        // viewer displays.
        let base = if p.visualize.unwrap_or(false) { crate::http::api_base() } else { None };
        let mut planes: Vec<serde_json::Value> = Vec::new();
        // The viewer's Stop button sets a stop flag on the API; poll it and
        // trip the cancel signal so the scan actually ends.
        let cancel_flag = std::sync::atomic::AtomicBool::new(false);
        let mut last_stop_check = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let pause = std::time::Duration::from_millis(p.pause_ms.unwrap_or(200));
        // Sweep visualization state: a full-height yellow bar that marches
        // along the current wall, one strip per step with a deliberate
        // pause so the sweep is watchable. The bar's height covers the
        // whole scan band, computed from the mesh bbox + hlo/hhi.
        let (bmin, _) = scene_core::sweep::bbox(&tris);
        let band_y0 = bmin[1] * scale[1] + params.hlo;
        let band_y1 = bmin[1] * scale[1] + params.hhi;
        let mut last_side = String::new();
        let mut last_move = f64::NEG_INFINITY;
        let mut cb = |ev: &scene_core::scan::ScanEvent| {
            use scene_core::scan::ScanEvent;
            let Some(base) = &base else { return };
            let div = |v: &[f32; 3]| {
                [v[0] as f64 / scale[0], v[1] as f64 / scale[1], v[2] as f64 / scale[2]]
            };
            match ev {
                ScanEvent::Probe { side, center, size } => {
                    if last_stop_check.elapsed() >= std::time::Duration::from_millis(500) {
                        last_stop_check = std::time::Instant::now();
                        if crate::http::http_get_text(&format!("{base}/api/scan/stop"))
                            .map(|t| t.contains("true"))
                            .unwrap_or(false)
                        {
                            cancel_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    if cancel_flag.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    // Moving axis: along z for x sides, along x for z sides.
                    let axis = if side.starts_with('x') { 2 } else { 0 };
                    if *side != last_side {
                        last_side = side.clone();
                        last_move = f64::NEG_INFINITY;
                    }
                    // Post only during the first height row's pass over each
                    // strip (strip coords increase monotonically there;
                    // later rows restart lower, so cur <= last_move).
                    let cur = center[axis] as f64;
                    if cur <= last_move + 1e-6 {
                        return;
                    }
                    last_move = cur;
                    // Pause so the sweep is visible.
                    std::thread::sleep(pause);
                    let mut c = div(center);
                    let mut s = div(size);
                    c[1] = (band_y0 + band_y1) / 2.0 / scale[1];
                    s[1] = (band_y1 - band_y0) / scale[1];
                    let mut list = planes.clone();
                    list.push(json!({
                        "id": "probe", "color": "#ffd94f",
                        "center": c, "size": s,
                    }));
                    let body = serde_json::to_vec(&list).unwrap_or_default();
                    let _ = crate::http::http_post_json(&format!("{base}/api/annotations"), &body);
                }
                ScanEvent::Plane { side, center, size, .. } => {
                    let color = match side.as_str() {
                        "x-" => "#ff6b6b",
                        "x+" => "#4d8dff",
                        "z-" => "#46d17a",
                        _ => "#35d6e0",
                    };
                    planes.push(json!({
                        "id": format!("plane-{side}-{}", planes.len()), "color": color,
                        "center": div(center), "size": div(size),
                    }));
                }
            }
        };
        let scans = scene_core::scan::scan(&scene, scale, &params, Some(&mut cb), Some(&cancel_flag))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("scan failed: {e}")))?;
        // Leave the found planes on screen (drop the probe box).
        if let Some(base) = &base {
            let body = serde_json::to_vec(&planes).unwrap_or_default();
            let _ = crate::http::http_post_json(&format!("{base}/api/annotations"), &body);
        }
        let out = format!(
            "scale: [{:.4}, {:.4}, {:.4}]\n{}",
            scale[0], scale[1], scale[2],
            scene_core::scan::report(&scans, &params, 0.25)
        );
        Ok(CallToolResult::success(vec![ContentBlock::text(out)]))
    }

    #[tool(description = "Label wall sheets on the wall-anchored voxel grid (run fit_wall_grid first, then voxel_scan or this tool). Requires the stored fit (same footprint scale). Classifies wall voxels as outer sheet / core / inner sheet per facade using the anchored column endpoints; columns where an endpoint is missing are reported as mismatches (openings, slab overlaps). Optionally visualizes: green outer sheet, amber core, blue inner sheet, grey other solid. Returns per-side column counts and class totals.")]
    fn label_walls(
        &self,
        Parameters(p): Parameters<LabelWallsParams>,
    ) -> Result<CallToolResult, McpError> {
        let fit = self
            .state
            .lock()
            .unwrap()
            .fit
            .clone()
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no wall-grid fit: run fit_wall_grid first"))?;
        let scene = scene_gltf::import_glb(&PathBuf::from(&p.path))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}")))?;
        let tris = scene_core::sweep::triangles(&scene)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("triangles failed: {e}")))?;
        if tris.is_empty() {
            return Err(tool_err(ErrorCode::INVALID_PARAMS, "no imported mesh triangles found"));
        }
        let scale: [f64; 3] = match &p.footprint {
            Some(fp) => {
                let (w, d) = fp
                    .split_once(['x', 'X'])
                    .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, format!("footprint expects WxD, got {fp}")))?;
                let w: f64 = w.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint width: {fp}")))?;
                let d: f64 = d.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint depth: {fp}")))?;
                let (mins, maxs) = scene_core::sweep::bbox(&tris);
                let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                scene_core::sweep::suggested_scale(dims, [w, d])
            }
            None => [1.0; 3],
        };
        let params = scene_core::voxels::VoxelParams {
            voxel: fit.step,
            step: fit.step,
            origin: Some(fit.origin),
        };
        let result = scene_core::voxels::voxel_scan(&scene, scale, &params, None, None)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("voxel scan failed: {e}")))?;
        let labels = scene_core::wallgrid::label_walls(&fit, &result);
        if p.visualize.unwrap_or(false) {
            if let Some(base) = crate::http::api_base() {
                // Color every solid voxel by class. Boxes are centered at
                // grid coordinates, divided by scale for the viewer.
                let colors = [
                    (1u8, "#46d17a"), (2u8, "#b5892f"), (3u8, "#4d8dff"), (4u8, "#888888"),
                ];
                let [dx, dy, dz] = labels.dims;
                let origin = result.origin;
                let step = result.step;
                let mut boxes = Vec::new();
                'outer: for xi in 0..dx {
                    for yi in 0..dy {
                        for zi in 0..dz {
                            let c = labels.class[(xi * dy + yi) * dz + zi];
                            if c == 0 {
                                continue;
                            }
                            if boxes.len() >= 120_000 {
                                // escape hatch: too many voxels to draw
                                boxes.push(serde_json::json!({"id": "truncated", "color": "#ff0000", "center": [0, 0, 0], "size": [0, 0, 0]}));
                                break 'outer;
                            }
                            let center = [
                                (origin[0] + (xi as f64 + 0.5) * step) / scale[0],
                                (origin[1] + (yi as f64 + 0.5) * step) / scale[1],
                                (origin[2] + (zi as f64 + 0.5) * step) / scale[2],
                            ];
                            let size = [step / scale[0], step / scale[1], step / scale[2]];
                            let color = colors.iter().find(|(cc, _)| *cc == c).map(|(_, hex)| *hex).unwrap_or("#888888");
                            boxes.push(serde_json::json!({
                                "id": format!("sheet-{xi}-{yi}-{zi}"), "color": color,
                                "center": center, "size": size,
                            }));
                        }
                    }
                }
                let body = serde_json::to_vec(&boxes).unwrap_or_default();
                let _ = crate::http::http_post_json(&format!("{base}/api/annotations"), &body);
            }
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(scene_core::wallgrid::label_report(&fit, &labels))]))
    }

    #[tool(description = "Fit a wall-anchored voxel grid to a GLB building model. Finds the dominant outer wall plane per side (like scan_walls), measures the wall slab thickness per side with fine inward rays, and derives a grid whose voxel edge is thickness/k (k chosen near a 90 mm target), with the origin shifted so the outer wall planes land on voxel boundary planes. Stores the fit for voxel_scan align:true and reports thickness (mm), k, step, per-side medians and plane residuals. Use footprint \"10x12\" to scale to real dimensions.")]
    fn fit_wall_grid(
        &self,
        Parameters(p): Parameters<FitWallGridParams>,
    ) -> Result<CallToolResult, McpError> {
        let scene = scene_gltf::import_glb(&PathBuf::from(&p.path))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}")))?;
        let scale: [f64; 3] = match &p.footprint {
            Some(fp) => {
                let (w, d) = fp
                    .split_once(['x', 'X'])
                    .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, format!("footprint expects WxD, got {fp}")))?;
                let w: f64 = w.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint width: {fp}")))?;
                let d: f64 = d.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint depth: {fp}")))?;
                let tris = scene_core::sweep::triangles(&scene)
                    .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("triangles failed: {e}")))?;
                let (mins, maxs) = scene_core::sweep::bbox(&tris);
                let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                scene_core::sweep::suggested_scale(dims, [w, d])
            }
            None => [1.0; 3],
        };
        let fp = scene_core::wallgrid::FitParams {
            target_step: p.target_step.unwrap_or(0.09),
            ..Default::default()
        };
        let fit = scene_core::wallgrid::fit(&scene, scale, &fp, None)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("fit failed: {e}")))?;
        self.state.lock().unwrap().fit = Some(fit.clone());
        // Visualization: full-height thin slabs on the fitted outer wall
        // planes, one color per side, divided by scale like scan_walls.
        if p.visualize.unwrap_or(false) {
            if let Some(base) = crate::http::api_base() {
                let tris = scene_core::sweep::triangles(&scene)
                    .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("triangles failed: {e}")))?;
                let (mins, maxs) = scene_core::sweep::bbox(&tris);
                let colors = ["#ff6b6b", "#4d8dff", "#46d17a", "#35d6e0"];
                let mut list = Vec::new();
                for (i, s) in fit.sides.iter().enumerate() {
                    let (a, b, _) = {
                        let axis = match s.side.as_bytes()[0] {
                            b'x' => 0usize,
                            _ => 2usize,
                        };
                        (axis, if axis == 0 { 2 } else { 0 }, s.side.as_bytes()[1] as char)
                    };
                    let mut center = [0.0f64; 3];
                    let mut size = [0.0f64; 3];
                    center[a] = s.plane / scale[a];
                    size[a] = 0.06;
                    center[b] = (mins[b] / scale[b] + maxs[b] / scale[b]) / 2.0;
                    size[b] = (maxs[b] - mins[b]) / scale[b];
                    center[1] = (mins[1] / scale[1] + maxs[1] / scale[1]) / 2.0;
                    size[1] = (maxs[1] - mins[1]) / scale[1];
                    list.push(json!({
                        "id": format!("fit-{}", s.side), "color": colors[i % 4],
                        "center": center, "size": size,
                    }));
                }
                let body = serde_json::to_vec(&list).unwrap_or_default();
                let _ = crate::http::http_post_json(&format!("{base}/api/annotations"), &body);
            }
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(scene_core::wallgrid::report(&fit))]))
    }

    #[tool(description = "Exhaustive voxel occupancy scan of a GLB mesh's bounding box. Sweeps a grid of voxels through the whole bbox (layers bottom-up, like a printer), classifying each as solid (intersects the mesh, exact triangle-voxel clipping) or open. Visualizes in the viewer: solid voxels appear as yellow wireframe boxes as the sweep progresses. Use footprint \"10x12\" to scale to real dimensions.")]
    fn voxel_scan(
        &self,
        Parameters(p): Parameters<VoxelScanParams>,
    ) -> Result<CallToolResult, McpError> {
        let scene = scene_gltf::import_glb(&PathBuf::from(&p.path))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("import failed: {e}")))?;
        let tris = scene_core::sweep::triangles(&scene)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("triangles failed: {e}")))?;
        if tris.is_empty() {
            return Err(tool_err(ErrorCode::INVALID_PARAMS, "no imported mesh triangles found"));
        }
        let scale: [f64; 3] = match &p.footprint {
            Some(fp) => {
                let (w, d) = fp
                    .split_once(['x', 'X'])
                    .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, format!("footprint expects WxD, got {fp}")))?;
                let w: f64 = w.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint width: {fp}")))?;
                let d: f64 = d.trim().parse().map_err(|_| tool_err(ErrorCode::INVALID_PARAMS, format!("bad footprint depth: {fp}")))?;
                let (mins, maxs) = scene_core::sweep::bbox(&tris);
                let dims = [maxs[0] - mins[0], maxs[1] - mins[1], maxs[2] - mins[2]];
                scene_core::sweep::suggested_scale(dims, [w, d])
            }
            None => [1.0; 3],
        };
        let params = if p.align.unwrap_or(false) {
            let fit = self
                .state
                .lock()
                .unwrap()
                .fit
                .clone()
                .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no wall-grid fit: run fit_wall_grid first (same footprint scale)"))?;
            scene_core::voxels::VoxelParams {
                voxel: fit.step,
                step: fit.step,
                origin: Some(fit.origin),
            }
        } else {
            scene_core::voxels::VoxelParams {
                voxel: p.voxel.unwrap_or(0.5),
                step: p.step.unwrap_or_else(|| p.voxel.unwrap_or(0.5)),
                origin: None,
            }
        };
        let base = crate::http::api_base();
        let animate = p.animate.unwrap_or(false);
        let mut solid_boxes: Vec<serde_json::Value> = Vec::new();
        let mut layer_counts: Vec<usize> = Vec::new();
        let mut last_post = std::time::Instant::now();
        let cancel_flag = std::sync::atomic::AtomicBool::new(false);
        let mut last_stop_check = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let mut cb = |ev: &scene_core::voxels::VoxelEvent| {
            use scene_core::voxels::VoxelEvent;
            let VoxelEvent::Voxel { index, center, size, solid } = ev;
            while layer_counts.len() <= index[1] {
                layer_counts.push(0);
            }
            if !*solid {
                return;
            }
            if last_stop_check.elapsed() >= std::time::Duration::from_millis(500) {
                last_stop_check = std::time::Instant::now();
                if let Some(base) = &base {
                    if crate::http::http_get_text(&format!("{base}/api/scan/stop"))
                        .map(|t| t.contains("true"))
                        .unwrap_or(false)
                    {
                        cancel_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            if cancel_flag.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            layer_counts[index[1]] += 1;
            if base.is_none() {
                return;
            }
            solid_boxes.push(json!({
                "id": format!("vox-{}-{}-{}", index[0], index[1], index[2]),
                "color": "#ffd94f",
                "center": [center[0] as f64 / scale[0], center[1] as f64 / scale[1], center[2] as f64 / scale[2]],
                "size": [size[0] as f64 / scale[0], size[1] as f64 / scale[1], size[2] as f64 / scale[2]],
            }));
            // Post the accumulated box list so it grows in the viewer.
            // Only in animate mode; otherwise the final post after the
            // scan covers it.
            if animate && last_post.elapsed() >= std::time::Duration::from_millis(15) {
                last_post = std::time::Instant::now();
                let body = serde_json::to_vec(&solid_boxes).unwrap_or_default();
                if let Some(base) = &base {
                    let _ = crate::http::http_post_json(&format!("{base}/api/annotations"), &body);
                }
            }
        };
        let result = scene_core::voxels::voxel_scan(&scene, scale, &params, Some(&mut cb), Some(&cancel_flag))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("voxel scan failed: {e}")))?;
        // Interior air classification for anchored scans.
        let mut result = result;
        if p.align.unwrap_or(false) {
            result.interior = scene_core::voxels::interior_fill(&result);
        }
        // Final post with the complete solid set.
        if let Some(base) = &base {
            let body = serde_json::to_vec(&solid_boxes).unwrap_or_default();
            let _ = crate::http::http_post_json(&format!("{base}/api/annotations"), &body);
        }
        let mut out = format!(
            "scale: [{:.4}, {:.4}, {:.4}]\n{}",
            scale[0], scale[1], scale[2],
            scene_core::voxels::report(&result)
        );
        if p.debug.unwrap_or(false) {
            out.push_str("layer solid counts (y bottom-up):\n");
            for (y, n) in layer_counts.iter().enumerate() {
                out.push_str(&format!("  y{y}: {n}\n"));
            }
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(out)]))
    }

    #[tool(description = "Get recent log messages from the browser viewer's console. The viewer posts its logs to scene-api; this tool relays them, so you can debug the viewer (load errors, SSE status, GLB parses) without a browser. Empty result means no viewer is connected or nothing has been logged.")]
    fn get_viewer_logs(
        &self,
        Parameters(p): Parameters<ViewerLogsParams>,
    ) -> Result<CallToolResult, McpError> {
        let text = logs::render(p.limit.map(|n| n as usize));
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(description = "Get the user's picks: spots they Shift+clicked on the model in the viewer, each with the exact hit point and face normal. This is the guided-annotation channel — e.g. the user marks a wall (1 click), a roof plane (2 clicks), or junk to exclude (fence/bikes/aircon). Poll it after asking the user to click. Empty result means no picks yet.")]
    fn get_picks(
        &self,
        Parameters(p): Parameters<ViewerLogsParams>,
    ) -> Result<CallToolResult, McpError> {
        let text = picks::render(p.limit.map(|n| n as usize));
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(description = "Clear the server-side pick list so a fresh guided session starts empty. Does not erase history already shown to you.")]
    fn clear_picks(&self) -> Result<CallToolResult, McpError> {
        picks::clear_remote().map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "pick list cleared".to_string(),
        )]))
    }

    #[tool(description = "Infer a wall from a user pick (Shift+click): plane orientation from local triangle normals around the pick, thickness from inward rays, extent from where the thickness holds. This replaces the auto pipeline's dominant-plane guess as the anchor for the wall grid. Ask the user to click on a wall face, then call get_picks to find the pick, then this tool. The result is stored in the guided session and shown in the viewer as orange dots.")]
    fn infer_wall(
        &self,
        Parameters(p): Parameters<InferWallParams>,
    ) -> Result<CallToolResult, McpError> {
        let pick = picks::find(p.pick_id)
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no such pick — call get_picks first"))?;
        let text = call_infer_wall(&pick).map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(description = "Infer a ROOF plane from TWO user picks (Shift+click) on the same roof surface: the two points give the ridge/eave direction and the two face normals average to the slab normal - this is how roofs get measured despite not fitting wall/OOBB methods. Call get_picks first, then this with the two pick ids. Ask the user to click two well-separated spots on one roof plane. Result shown in the viewer as violet dots. If the roof is single-surfaced (common on generative meshes), ask the user for the roofing type/thickness.")]
    fn infer_roof(
        &self,
        Parameters(p): Parameters<InferTwoPicksParams>,
    ) -> Result<CallToolResult, McpError> {
        let a = picks::find(Some(p.pick_a))
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no such pick A - call get_picks first"))?;
        let b = picks::find(Some(p.pick_b))
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no such pick B - call get_picks first"))?;
        let base = crate::http::api_base()
            .ok_or_else(|| tool_err(ErrorCode::INTERNAL_ERROR, "scene-api url not configured"))?;
        let body = serde_json::json!({
            "url": pick_path(&a),
            "p1": a.point, "n1": a.normal,
            "p2": b.point, "n2": b.normal,
        });
        let resp = crate::http::http_post_json(&format!("{base}/api/guided/roof"), body.to_string().as_bytes())
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("roof infer failed: {e}")))?;
        let v: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&resp))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e.to_string()))?;
        if let Some(err) = v.get("error") {
            return Err(tool_err(ErrorCode::INVALID_PARAMS, format!("roof inference rejected: {err}")));
        }
        let thickness_line = if v["has_thickness"].as_bool().unwrap_or(true) {
            format!(
                "  slab thickness t = {:.1} mm, k = {}, step = {:.1} mm",
                v["t"].as_f64().unwrap_or(0.0) * 1000.0,
                v["k"].as_u64().unwrap_or(0),
                v["step"].as_f64().unwrap_or(0.0) * 1000.0,
            )
        } else {
            "  thickness: NONE - single-surface roof; ask the user for the roofing type".to_string()
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Roof plane inferred from picks #{} + #{}:\n  slab normal ({:.3}, {:.3}, {:.3}), offset {:.3}\n  ridge direction ({:.3}, {:.3}, {:.3}), normal agreement {:.2}\n{}\n  {} samples, quality {:.0}%\n  extent along ridge {:.2}..{:.2} m (rel. pick A), across {:.2}..{:.2} m\n  visible in the viewer as violet dots",
            p.pick_a, p.pick_b,
            v["normal"][0].as_f64().unwrap_or(0.0), v["normal"][1].as_f64().unwrap_or(0.0), v["normal"][2].as_f64().unwrap_or(0.0),
            v["offset"].as_f64().unwrap_or(0.0),
            v["axis_u"][0].as_f64().unwrap_or(0.0), v["axis_u"][1].as_f64().unwrap_or(0.0), v["axis_u"][2].as_f64().unwrap_or(0.0),
            v["agreement"].as_f64().unwrap_or(0.0),
            thickness_line,
            v["samples"].as_u64().unwrap_or(0),
            v["quality"].as_f64().unwrap_or(0.0) * 100.0,
            v["extent_u"][0].as_f64().unwrap_or(0.0), v["extent_u"][1].as_f64().unwrap_or(0.0),
            v["extent_v"][0].as_f64().unwrap_or(0.0), v["extent_v"][1].as_f64().unwrap_or(0.0),
        ))]))
    }

    #[tool(description = "Mark a junk region as EXCLUDED from guided inference: fence, bikes, aircon units, garden clutter. The user Shift+clicks two corners of the region (e.g. both ends of a fence section at ground level); the box between them is padded to a 0.5 m minimum per axis. Call get_picks first, then this with the two pick ids. Exclusion boxes apply automatically to every subsequent infer_wall/infer_roof call. Shown in the viewer as a red translucent box.")]
    fn infer_exclude(
        &self,
        Parameters(p): Parameters<InferTwoPicksParams>,
    ) -> Result<CallToolResult, McpError> {
        let a = picks::find(Some(p.pick_a))
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no such pick A - call get_picks first"))?;
        let b = picks::find(Some(p.pick_b))
            .ok_or_else(|| tool_err(ErrorCode::INVALID_PARAMS, "no such pick B - call get_picks first"))?;
        let base = crate::http::api_base()
            .ok_or_else(|| tool_err(ErrorCode::INTERNAL_ERROR, "scene-api url not configured"))?;
        let body = serde_json::json!({
            "url": pick_path(&a),
            "a": a.point,
            "b": b.point,
        });
        let resp = crate::http::http_post_json(&format!("{base}/api/guided/exclude"), body.to_string().as_bytes())
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, format!("exclude failed: {e}")))?;
        let v: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(&resp))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e.to_string()))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Exclusion region added (box min ({:.2}, {:.2}, {:.2}) max ({:.2}, {:.2}, {:.2})).\nJunk inside is now ignored by all guided inferences; red box in the viewer.",
            v["min"][0].as_f64().unwrap_or(0.0), v["min"][1].as_f64().unwrap_or(0.0), v["min"][2].as_f64().unwrap_or(0.0),
            v["max"][0].as_f64().unwrap_or(0.0), v["max"][1].as_f64().unwrap_or(0.0), v["max"][2].as_f64().unwrap_or(0.0),
        ))]))
    }

    #[tool(description = "Show the guided segmentation session: every wall, roof plane and exclusion region inferred so far. Inferences accumulate across clicks; several clicks refine or add facades/planes.")]
    fn get_guided(&self) -> Result<CallToolResult, McpError> {
        let base = crate::http::api_base()
            .ok_or_else(|| tool_err(ErrorCode::INTERNAL_ERROR, "scene-api url not configured"))?;
        let resp = crate::http::http_get_text(&format!("{base}/api/guided"))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e))?;
        let v: serde_json::Value = serde_json::from_str(&resp)
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e.to_string()))?;
        let walls = v["walls"].as_array().cloned().unwrap_or_default();
        let roofs = v["roofs"].as_array().cloned().unwrap_or_default();
        let excludes = v["excludes"].as_array().cloned().unwrap_or_default();
        if walls.is_empty() && roofs.is_empty() && excludes.is_empty() {
            return Ok(CallToolResult::success(vec![ContentBlock::text(
                "guided session empty — the user Shift+clicks in the viewer, then you call infer_wall / infer_roof / infer_exclude".to_string(),
            )]));
        }
        let mut out = format!(
            "guided session (model {}): {} wall(s), {} roof plane(s), {} exclusion region(s)\n",
            v["url"].as_str().unwrap_or("?"),
            walls.len(),
            roofs.len(),
            excludes.len(),
        );
        for (i, w) in walls.iter().enumerate() {
            let t_desc = if w["has_thickness"].as_bool().unwrap_or(true) {
                format!(
                    "t = {:.0} mm, k = {}, step = {:.1} mm",
                    w["t"].as_f64().unwrap_or(0.0) * 1000.0,
                    w["k"].as_u64().unwrap_or(0),
                    w["step"].as_f64().unwrap_or(0.0) * 1000.0,
                )
            } else {
                "no thickness (single surface)".to_string()
            };
            out.push_str(&format!(
                "  wall [{}] {}, {} samples, quality {:.0}%\n      normal ({:.3}, {:.3}, {:.3}) through ({:.2}, {:.2}, {:.2})\n",
                i + 1,
                t_desc,
                w["samples"].as_u64().unwrap_or(0),
                w["quality"].as_f64().unwrap_or(0.0) * 100.0,
                w["normal"][0].as_f64().unwrap_or(0.0),
                w["normal"][1].as_f64().unwrap_or(0.0),
                w["normal"][2].as_f64().unwrap_or(0.0),
                w["point"][0].as_f64().unwrap_or(0.0),
                w["point"][1].as_f64().unwrap_or(0.0),
                w["point"][2].as_f64().unwrap_or(0.0),
            ));
        }
        for (i, r) in roofs.iter().enumerate() {
            let t_desc = if r["has_thickness"].as_bool().unwrap_or(true) {
                format!(
                    "t = {:.0} mm, k = {}, step = {:.1} mm",
                    r["t"].as_f64().unwrap_or(0.0) * 1000.0,
                    r["k"].as_u64().unwrap_or(0),
                    r["step"].as_f64().unwrap_or(0.0) * 1000.0,
                )
            } else {
                "no thickness (single surface)".to_string()
            };
            out.push_str(&format!(
                "  roof [{}] {}, agreement {:.2}, {} samples, quality {:.0}%\n      normal ({:.3}, {:.3}, {:.3}), ridge ({:.3}, {:.3}, {:.3})\n",
                i + 1,
                t_desc,
                r["agreement"].as_f64().unwrap_or(0.0),
                r["samples"].as_u64().unwrap_or(0),
                r["quality"].as_f64().unwrap_or(0.0) * 100.0,
                r["normal"][0].as_f64().unwrap_or(0.0),
                r["normal"][1].as_f64().unwrap_or(0.0),
                r["normal"][2].as_f64().unwrap_or(0.0),
                r["axis_u"][0].as_f64().unwrap_or(0.0),
                r["axis_u"][1].as_f64().unwrap_or(0.0),
                r["axis_u"][2].as_f64().unwrap_or(0.0),
            ));
        }
        for (i, e) in excludes.iter().enumerate() {
            out.push_str(&format!(
                "  exclude [{}] min ({:.2}, {:.2}, {:.2}) max ({:.2}, {:.2}, {:.2})\n",
                i + 1,
                e["min"][0].as_f64().unwrap_or(0.0),
                e["min"][1].as_f64().unwrap_or(0.0),
                e["min"][2].as_f64().unwrap_or(0.0),
                e["max"][0].as_f64().unwrap_or(0.0),
                e["max"][1].as_f64().unwrap_or(0.0),
                e["max"][2].as_f64().unwrap_or(0.0),
            ));
        }
        Ok(CallToolResult::success(vec![ContentBlock::text(out)]))
    }

    #[tool(description = "Clear the guided segmentation session (all inferred walls). Use before starting a fresh guided run.")]
    fn clear_guided(&self) -> Result<CallToolResult, McpError> {
        let base = crate::http::api_base()
            .ok_or_else(|| tool_err(ErrorCode::INTERNAL_ERROR, "scene-api url not configured"))?;
        crate::http::http_delete(&format!("{base}/api/guided"))
            .map_err(|e| tool_err(ErrorCode::INTERNAL_ERROR, e))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "guided session cleared".to_string(),
        )]))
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
             bill_of_materials, export with export_glb. Metres, Y-up. \
             Attach semantic plane regions to parts with set_part_features \
             (roles: fix/attach/bear/support/seal/align/service) and read \
             them back with get_part_features.",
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
