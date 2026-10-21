//! scene-gltf — GLB export/import for scene-core scenes.
//!
//! glTF is the single source of truth: nodes nest (groups are parent
//! nodes), part metadata lives in node `extras.part`, and the stable
//! node id lives in `extras.scene_id`. Units metres, Y-up.

use std::path::Path;

use anyhow::{Context, bail};
use gltf_json::validation::{Checked, USize64};
use gltf_json::{Accessor, Buffer, Root as GltfRoot, Scene as GltfScene, Index};
use serde_json::{Value as JsonValue, json};

use scene_core::{MeshData, NodeArena, PartInfo, Primitive, ROOT, TextureData};

const JSON_CHUNK: u32 = 0x4E4F534A; // "JSON"
const BIN_CHUNK: u32 = 0x004E4942; // "BIN\0"
const GLB_MAGIC: u32 = 0x46546C67; // "glTF"

/// Export the scene as a single-file GLB, in memory. This is what HTTP
/// endpoints (local API server, later Cloudflare) return.
pub fn export_glb_bytes(scene: &scene_core::Scene) -> anyhow::Result<Vec<u8>> {
    let (root, bin) = build_gltf_root(scene)?;
    let mut json_bytes = Vec::new();
    if root.nodes.is_empty() {
        // gltf-json skips an empty `nodes` (root and per-scene) when
        // serializing, but its own deserializer requires the key — patch it
        // back in so mesh-less artifacts (boundaries-only recipe renders)
        // round-trip through import.
        let mut value = serde_json::to_value(&root)?;
        let obj = value.as_object_mut().ok_or_else(|| anyhow::anyhow!("gltf root is not an object"))?;
        obj.entry("nodes").or_insert_with(|| json!([]));
        if let Some(scenes) = obj.get_mut("scenes").and_then(|s| s.as_array_mut()) {
            for sc in scenes.iter_mut().filter_map(|s| s.as_object_mut()) {
                sc.entry("nodes").or_insert_with(|| json!([]));
            }
        }
        serde_json::to_writer(&mut json_bytes, &value)?;
    } else {
        root.to_writer(&mut json_bytes)?;
    }
    write_glb(&json_bytes, &bin)
}

/// Export the scene as a single-file GLB file. Returns the bytes written.
pub fn export_glb(scene: &scene_core::Scene, path: &Path) -> anyhow::Result<Vec<u8>> {
    let bytes = export_glb_bytes(scene)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
    }
    std::fs::write(path, &bytes).with_context(|| format!("writing {}", path.display()))?;
    Ok(bytes)
}

/// Import a GLB (or .gltf with external buffers unsupported in v0 — GLB
/// only) into a fresh scene. The imported root's children hang off the
/// new scene root.
pub fn import_glb(path: &Path) -> anyhow::Result<scene_core::Scene> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    import_glb_bytes(&bytes)
}

pub fn import_glb_bytes(bytes: &[u8]) -> anyhow::Result<scene_core::Scene> {
    let gltf = gltf::Gltf::from_slice(bytes).context("parsing GLB")?;
    // A blob-less GLB is accepted when it carries no mesh data — our own
    // boundaries-only artifacts export with an empty buffer and no BIN
    // chunk. Anything with meshes but no binary chunk is an external-buffer
    // .gltf, which stays unsupported in v0.
    if gltf.blob.is_none() && gltf.document.meshes().next().is_some() {
        bail!("GLB has no binary chunk; external-buffer .gltf files are not supported in v0");
    }
    let document = &gltf.document;
    let scene = document
        .default_scene()
        .or_else(|| document.scenes().next())
        .context("GLB has no scene")?;

    let mut out = scene_core::Scene::new();
    let blob = gltf.blob.as_deref();
    for node in scene.nodes() {
        import_node(node, blob, &mut out, ROOT)?;
    }
    // Scene-level extras: our own exports carry boundaries here.
    if let Some(raw) = scene.extras() {
        let parsed: serde_json::Value =
            serde_json::from_str(raw.get()).context("parsing scene extras")?;
        if let Some(list) = parsed.get("boundaries") {
            out.boundaries =
                serde_json::from_value(list.clone()).context("parsing scene boundaries")?;
        }
        if let Some(list) = parsed.get("recipe_owned") {
            out.recipe_owned =
                serde_json::from_value(list.clone()).context("parsing recipe_owned scope")?;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- export

struct BufferState {
    data: Vec<u8>,
    views: Vec<gltf_json::buffer::View>,
    accessors: Vec<Accessor>,
    images: Vec<gltf_json::image::Image>,
    textures: Vec<gltf_json::Texture>,
    samplers: Vec<gltf_json::texture::Sampler>,
    /// Dedup: (mime, bytes) -> texture index. Imported models often share
    /// one texture across nodes; identical bytes become one image.
    texture_dedup: std::collections::HashMap<(String, Vec<u8>), u32>,
}

impl BufferState {
    /// Align to 4 bytes, push a buffer view, return its index.
    fn push_view(&mut self, bytes: &[u8], target: Option<gltf_json::buffer::Target>) -> usize {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
        let offset = self.data.len() as u64;
        self.data.extend_from_slice(bytes);
        let index = self.views.len();
        self.views.push(gltf_json::buffer::View {
            buffer: Index::new(0),
            byte_length: USize64(bytes.len() as u64),
            byte_offset: Some(USize64(offset)),
            byte_stride: None,
            target: target.map(Checked::Valid),
            extensions: None,
            extras: None,
            name: None,
        });
        index
    }

    fn push_f32_accessor(&mut self, values: &[f32], components: u32) -> Index<Accessor> {
        let mut bytes = Vec::with_capacity(values.len() * 4);
        for v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let view = self.push_view(&bytes, Some(gltf_json::buffer::Target::ArrayBuffer));
        let count = (values.len() / components as usize) as u64;
        // min/max over components for POSITION only; safe to include always.
        let mut min = vec![f32::INFINITY; components as usize];
        let mut max = vec![f32::NEG_INFINITY; components as usize];
        for chunk in values.chunks(components as usize) {
            for (i, v) in chunk.iter().enumerate() {
                min[i] = min[i].min(*v);
                max[i] = max[i].max(*v);
            }
        }
        let (ctype, atype) = match components {
            2 => (
                gltf_json::accessor::GenericComponentType(
                    gltf_json::accessor::ComponentType::F32,
                ),
                gltf_json::accessor::Type::Vec2,
            ),
            3 => (
                gltf_json::accessor::GenericComponentType(
                    gltf_json::accessor::ComponentType::F32,
                ),
                gltf_json::accessor::Type::Vec3,
            ),
            _ => bail_unreachable(),
        };
        let index = self.accessors.len();
        self.accessors.push(Accessor {
            buffer_view: Some(Index::new(view as u32)),
            byte_offset: None,
            count: USize64(count),
            component_type: Checked::Valid(ctype),
            extensions: None,
            extras: None,
            type_: Checked::Valid(atype),
            min: Some(JsonValue::Array(min.into_iter().map(|v| json!(v)).collect())),
            max: Some(JsonValue::Array(max.into_iter().map(|v| json!(v)).collect())),
            name: None,
            normalized: false,
            sparse: None,
        });
        Index::new(index as u32)
    }

    /// Embed an encoded image and return the texture index referencing
    /// it. Samplers are shared: one repeat/linear sampler for all images.
    fn push_texture(&mut self, mime: &str, bytes: &[u8]) -> u32 {
        let key = (mime.to_string(), bytes.to_vec());
        if let Some(&idx) = self.texture_dedup.get(&key) {
            return idx;
        }
        let view = self.push_view(bytes, None);
        let image_index = self.images.len() as u32;
        self.images.push(gltf_json::image::Image {
            name: None,
            uri: None,
            mime_type: Some(gltf_json::image::MimeType(mime.to_string())),
            buffer_view: Some(Index::new(view as u32)),
            extensions: None,
            extras: None,
        });
        if self.samplers.is_empty() {
            self.samplers.push(gltf_json::texture::Sampler {
                name: None,
                mag_filter: Some(Checked::Valid(gltf_json::texture::MagFilter::Linear)),
                min_filter: Some(Checked::Valid(gltf_json::texture::MinFilter::Linear)),
                wrap_s: Checked::Valid(gltf_json::texture::WrappingMode::Repeat),
                wrap_t: Checked::Valid(gltf_json::texture::WrappingMode::Repeat),
                extensions: None,
                extras: None,
            });
        }
        let texture_index = self.textures.len() as u32;
        self.textures.push(gltf_json::Texture {
            name: None,
            sampler: Some(Index::new(0)),
            source: Index::new(image_index),
            extensions: None,
            extras: None,
        });
        self.texture_dedup.insert(key, texture_index);
        texture_index
    }

    fn push_u32_index_accessor(&mut self, indices: &[u32]) -> Index<Accessor> {
        let mut bytes = Vec::with_capacity(indices.len() * 4);
        for i in indices {
            bytes.extend_from_slice(&i.to_le_bytes());
        }
        let view = self.push_view(&bytes, Some(gltf_json::buffer::Target::ElementArrayBuffer));
        let index = self.accessors.len();
        self.accessors.push(Accessor {
            buffer_view: Some(Index::new(view as u32)),
            byte_offset: None,
            count: USize64(indices.len() as u64),
            component_type: gltf_json::validation::Checked::Valid(
                gltf_json::accessor::GenericComponentType(
                    gltf_json::accessor::ComponentType::U32,
                ),
            ),
            extensions: None,
            extras: None,
            type_: gltf_json::validation::Checked::Valid(gltf_json::accessor::Type::Scalar),
            min: None,
            max: None,
            name: None,
            normalized: false,
            sparse: None,
        });
        Index::new(index as u32)
    }
}

fn bail_unreachable() -> ! {
    unreachable!("only VEC2 and VEC3 accessors are pushed")
}

fn build_gltf_root(scene: &scene_core::Scene) -> anyhow::Result<(GltfRoot, Vec<u8>)> {
    let arena = &scene.arena;
    // Depth-first order over live non-root nodes.
    let mut order: Vec<u32> = Vec::new();
    let mut stack: Vec<u32> = arena.root().children.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        order.push(id);
        if let Some(node) = arena.get(id) {
            for &c in node.children.iter().rev() {
                stack.push(c);
            }
        }
    }
    let id_to_index: std::collections::HashMap<u32, u32> =
        order.iter().enumerate().map(|(i, &id)| (id, i as u32)).collect();

    let mut buffer_state = BufferState {
        data: Vec::new(),
        views: Vec::new(),
        accessors: Vec::new(),
        images: Vec::new(),
        textures: Vec::new(),
        samplers: Vec::new(),
        texture_dedup: std::collections::HashMap::new(),
    };
    let mut meshes: Vec<gltf_json::Mesh> = Vec::new();
    let mut materials: Vec<gltf_json::Material> = Vec::new();
    let mut material_index: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut nodes: Vec<gltf_json::scene::Node> = Vec::with_capacity(order.len());

    // Material for a node: base color from its part material family, else
    // neutral gray. Always written explicitly: the glTF default for an
    // omitted material is metallicFactor 1.0, which renders black under
    // ambient-only light (no environment map in viewers).
    let mut mat_for = |node: &scene_core::arena::Node, buffer_state: &mut BufferState| -> u32 {
        // Imported nodes with a preserved base-color texture: white material
        // bound to that texture, so the source image renders unmodulated.
        // Dedup keyed on the texture index, not the node name.
        if let Some(Primitive::Imported { texture: Some(tex), .. }) = &node.mesh {
            let tex_index = buffer_state.push_texture(&tex.mime, &tex.bytes);
            let key = format!("tex:{tex_index}");
            return *material_index.entry(key).or_insert_with(|| {
                let mut mat = gltf_json::Material::default();
                mat.name = Some(node.name.clone());
                mat.pbr_metallic_roughness.base_color_factor =
                    gltf_json::material::PbrBaseColorFactor([1.0, 1.0, 1.0, 1.0]);
                mat.pbr_metallic_roughness.metallic_factor = gltf_json::material::StrengthFactor(0.0);
                mat.pbr_metallic_roughness.roughness_factor = gltf_json::material::StrengthFactor(0.9);
                mat.pbr_metallic_roughness.base_color_texture = Some(gltf_json::texture::Info {
                    index: Index::new(tex_index),
                    tex_coord: 0,
                    extensions: None,
                    extras: None,
                });
                materials.push(mat);
                (materials.len() - 1) as u32
            });
        }
        let material = node.part.as_ref().and_then(|p| p.material.as_ref());
        let (name, rgb) = material
            .map(|m| (format!("{}", m.kind), m.kind.base_color()))
            .unwrap_or_else(|| ("default".to_string(), [0.72f32, 0.72, 0.72]));
        // Glass renders translucent: BLEND alpha mode with a semi-transparent
        // base colour alpha.
        let is_glass = material.is_some_and(|m| m.kind == scene_core::MaterialKind::Glass);
        *material_index.entry(name.clone()).or_insert_with(|| {
            let mut mat = gltf_json::Material::default();
            mat.name = Some(name);
            mat.pbr_metallic_roughness.base_color_factor = gltf_json::material::PbrBaseColorFactor([
                rgb[0],
                rgb[1],
                rgb[2],
                if is_glass { 0.3 } else { 1.0 },
            ]);
            mat.pbr_metallic_roughness.metallic_factor = gltf_json::material::StrengthFactor(0.0);
            mat.pbr_metallic_roughness.roughness_factor = gltf_json::material::StrengthFactor(if is_glass { 0.1 } else { 0.9 });
            if is_glass {
                mat.alpha_mode = Checked::Valid(gltf_json::material::AlphaMode::Blend);
            }
            materials.push(mat);
            (materials.len() - 1) as u32
        })
    };

    for &id in &order {
        let node = arena.get(id).expect("live node");
        let mesh_index = node.mesh.as_ref().map(|primitive| {
            let md: MeshData = primitive.mesh();
            let pos_acc = buffer_state.push_f32_accessor(&md.positions, 3);
            let nrm_acc = buffer_state.push_f32_accessor(&md.normals, 3);
            let idx_acc = buffer_state.push_u32_index_accessor(&md.indices);
            let mut attributes = std::collections::BTreeMap::new();
            attributes.insert(
                gltf_json::validation::Checked::Valid(gltf_json::mesh::Semantic::Positions),
                pos_acc,
            );
            attributes.insert(
                gltf_json::validation::Checked::Valid(gltf_json::mesh::Semantic::Normals),
                nrm_acc,
            );
            // TEXCOORD_0 only when the full vertex set has UVs; partial
            // coverage (some merged primitives UV-less) means no usable set.
            if md.tex_coords.len() == md.vertex_count() * 2 && !md.tex_coords.is_empty() {
                let uv_acc = buffer_state.push_f32_accessor(&md.tex_coords, 2);
                attributes.insert(
                    gltf_json::validation::Checked::Valid(
                        gltf_json::mesh::Semantic::TexCoords(0),
                    ),
                    uv_acc,
                );
            }
            let mesh_index = meshes.len() as u32;
            meshes.push(gltf_json::Mesh {
                extensions: None,
                extras: None,
                name: Some(node.name.clone()),
                primitives: vec![gltf_json::mesh::Primitive {
                    attributes,
                    extensions: None,
                    extras: None,
                    indices: Some(idx_acc),
                    material: Some(Index::new(mat_for(node, &mut buffer_state))),
                    mode: gltf_json::validation::Checked::Valid(gltf_json::mesh::Mode::Triangles),
                    targets: None,
                }],
                weights: None,
            });
            mesh_index
        });

        let children: Vec<Index<gltf_json::scene::Node>> = node
            .children
            .iter()
            .filter_map(|c| id_to_index.get(c).map(|&i| Index::new(i)))
            .collect();

        // Stable id: prefer a scene_id restored by import; else arena id.
        let stable_id = node.scene_id.unwrap_or(id);
        let mut extras = json!({ "scene_id": stable_id });
        if let Some(part) = &node.part {
            extras["part"] = serde_json::to_value(part)?;
        }
        // Join pairings (empty vec stays absent, so simple scenes keep a
        // clean extras map).
        if !node.joins.is_empty() {
            extras["joins"] = serde_json::to_value(&node.joins)?;
        }
        // Parametric dimensions so our own exports round trip as
        // parametric nodes, not opaque meshes.
        match &node.mesh {
            Some(Primitive::Box { size }) => {
                extras["primitive"] = json!({ "kind": "box", "size": size })
            }
            Some(Primitive::Cylinder { radius, height, segments }) => {
                extras["primitive"] = json!({
                    "kind": "cylinder", "radius": radius,
                    "height": height, "segments": segments
                })
            }
            Some(Primitive::Plane { width, depth }) => {
                extras["primitive"] = json!({ "kind": "plane", "width": width, "depth": depth })
            }
            Some(Primitive::CorrugatedSheet { width, length, thickness }) => {
                extras["primitive"] = json!({
                    "kind": "corrugated-sheet", "width": width,
                    "length": length, "thickness": thickness
                })
            }
            Some(Primitive::Wedge { size }) => {
                extras["primitive"] = json!({ "kind": "wedge", "size": size })
            }
            Some(Primitive::Extrude { profile }) => {
                extras["primitive"] = json!({ "kind": "extrude", "profile": profile })
            }
            Some(Primitive::Imported { .. }) | None => {}
        }

        nodes.push(gltf_json::scene::Node {
            camera: None,
            children: if children.is_empty() { None } else { Some(children) },
            extensions: None,
            extras: Some(serde_json::value::RawValue::from_string(
                serde_json::to_string(&extras)?,
            )?),
            matrix: None,
            mesh: mesh_index.map(Index::new),
            name: Some(node.name.clone()),
            rotation: Some(gltf_json::scene::UnitQuaternion(
                node.transform.rotation.to_array(),
            )),
            scale: Some(node.transform.scale.to_array()),
            translation: Some(node.transform.translation.to_array()),
            skin: None,
            weights: None,
        });
    }

    let root_nodes: Vec<Index<gltf_json::scene::Node>> = arena
        .root()
        .children
        .iter()
        .filter_map(|c| id_to_index.get(c).map(|&i| Index::new(i)))
        .collect();

    let mut root = GltfRoot::default();
    root.asset = gltf_json::Asset {
        version: "2.0".into(),
        generator: Some(concat!("scene-mcp ", env!("CARGO_PKG_VERSION")).into()),
        copyright: None,
        min_version: None,
        extensions: None,
        extras: None,
    };
    root.scene = Some(Index::new(0));
    // Scene-level extras: boundaries + recipe-owned scope (empty ones stay
    // absent, so foreign files and simple scenes keep a clean extras map).
    let scene_extras = (!scene.boundaries.is_empty() || !scene.recipe_owned.is_empty())
        .then(|| {
            let mut extras = serde_json::Map::new();
            if !scene.boundaries.is_empty() {
                extras.insert("boundaries".into(), json!(scene.boundaries));
            }
            if !scene.recipe_owned.is_empty() {
                extras.insert("recipe_owned".into(), json!(scene.recipe_owned));
            }
            serde_json::value::RawValue::from_string(serde_json::to_string(&extras)?)
        })
        .transpose()?;
    root.scenes = vec![GltfScene {
        extensions: None,
        extras: scene_extras,
        name: Some("Scene".into()),
        nodes: root_nodes,
    }];
    root.nodes = nodes;
    root.meshes = meshes;
    root.materials = materials;
    root.images = buffer_state.images;
    root.textures = buffer_state.textures;
    root.samplers = buffer_state.samplers;
    root.accessors = buffer_state.accessors;
    root.buffer_views = buffer_state.views;
    root.buffers = vec![Buffer { byte_length: USize64(buffer_state.data.len() as u64), name: None, uri: None, extensions: None, extras: None }];
    Ok((root, buffer_state.data))
}

fn write_glb(json_bytes: &[u8], bin: &[u8]) -> anyhow::Result<Vec<u8>> {
    let pad_json = (4 - json_bytes.len() % 4) % 4;
    let json_len = json_bytes.len() + pad_json;
    let bin_len = bin.len(); // GLB requires BIN chunk padded to 4 too
    let bin_pad = (4 - bin_len % 4) % 4;
    let bin_len_padded = bin_len + bin_pad;
    let total = 12 + 8 + json_len + 8 + bin_len_padded;

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_len as u32).to_le_bytes());
    out.extend_from_slice(&JSON_CHUNK.to_le_bytes());
    out.extend_from_slice(json_bytes);
    out.extend(std::iter::repeat(b' ').take(pad_json));
    // glTF 2.0 spec allows omitting the BIN chunk when empty, but the
    // import side requires `blob` (an absent chunk reads as an external
    // .gltf), so the chunk header is always emitted — even with zero
    // length for mesh-less scenes.
    out.extend_from_slice(&(bin_len_padded as u32).to_le_bytes());
    out.extend_from_slice(&BIN_CHUNK.to_le_bytes());
    if bin_len > 0 {
        out.extend_from_slice(bin);
        out.extend(std::iter::repeat(0u8).take(bin_pad));
    }
    Ok(out)
}

// ---------------------------------------------------------------- import

fn import_node(
    node: gltf::scene::Node,
    blob: Option<&[u8]>,
    out: &mut scene_core::Scene,
    parent: u32,
) -> anyhow::Result<u32> {
    let mut new_node = scene_core::Node::group(node.name().unwrap_or("node"));
    new_node.transform = decompose(node.transform().matrix());

    let mut extras: Option<serde_json::Value> = None;
    if let Some(raw) = node.extras() {
        let parsed: serde_json::Value =
            serde_json::from_str(raw.get()).context("parsing node extras")?;
        if let Some(id) = parsed.get("scene_id").and_then(|v| v.as_u64()) {
            new_node.scene_id = Some(id as u32);
        }
        if let Some(part_value) = parsed.get("part") {
            new_node.part = Some(serde_json::from_value::<PartInfo>(part_value.clone())?);
        }
        if let Some(joins_value) = parsed.get("joins") {
            new_node.joins = serde_json::from_value::<Vec<scene_core::Join>>(joins_value.clone())?;
        }
        extras = Some(parsed);
    }

    if let Some(mesh) = node.mesh() {
        // Prefer parametric restoration when extras carry dimensions.
        new_node.mesh = extras
            .as_ref()
            .and_then(|e| e.get("primitive"))
            .and_then(primitive_from_extras);
        if new_node.mesh.is_none() {
            let (md, texture) = read_mesh(&mesh, blob)?;
            new_node.mesh = Some(Primitive::Imported { mesh: md, texture });
        }
    }

    let id = out.arena.insert(new_node, parent);
    for child in node.children() {
        import_node(child, blob, out, id)?;
    }
    Ok(id)
}

/// Restore a parametric primitive from `extras.primitive` (written by our
/// own exports). Returns None for foreign files — those come in as opaque.
fn primitive_from_extras(value: &serde_json::Value) -> Option<Primitive> {
    let map = value.as_object()?;
    match map.get("kind").and_then(|v| v.as_str())? {
        "box" => {
            let size: [f32; 3] = serde_json::from_value(map.get("size")?.clone()).ok()?;
            Some(Primitive::Box { size })
        }
        "cylinder" => Some(Primitive::Cylinder {
            radius: map.get("radius")?.as_f64()? as f32,
            height: map.get("height")?.as_f64()? as f32,
            segments: map.get("segments").and_then(|v| v.as_u64()).unwrap_or(32) as u32,
        }),
        "plane" => Some(Primitive::Plane {
            width: map.get("width")?.as_f64()? as f32,
            depth: map.get("depth")?.as_f64()? as f32,
        }),
        "corrugated-sheet" => Some(Primitive::CorrugatedSheet {
            width: map.get("width")?.as_f64()? as f32,
            length: map.get("length")?.as_f64()? as f32,
            thickness: map.get("thickness")?.as_f64()? as f32,
        }),
        "wedge" => Some(Primitive::Wedge {
            size: serde_json::from_value(map.get("size")?.clone()).ok()?,
        }),
        "extrude" => Some(Primitive::Extrude {
            profile: serde_json::from_value(map.get("profile")?.clone()).ok()?,
        }),
        _ => None,
    }
}

fn read_mesh(
    mesh: &gltf::Mesh,
    blob: Option<&[u8]>,
) -> anyhow::Result<(MeshData, Option<TextureData>)> {
    // Merge all primitives into one MeshData. UVs survive only when every
    // primitive has TEXCOORD_0 (a merged mesh with partial UVs would map
    // arbitrary vertices to garbage coordinates). Texture: the first
    // primitive's base-color image is kept — multi-material meshes lose
    // the rest in v0 (geometry-only merge, same as before).
    let mut out = MeshData::default();
    let mut uv_complete = true;
    let mut texture: Option<TextureData> = None;
    for prim in mesh.primitives() {
        let reader = prim.reader(|_| blob);
        if let Some(positions) = reader.read_positions() {
            let base = out.vertex_count() as u32;
            for p in positions {
                out.positions.extend_from_slice(&[p[0], p[1], p[2]]);
            }
            if let Some(normals) = reader.read_normals() {
                for n in normals {
                    out.normals.extend_from_slice(&[n[0], n[1], n[2]]);
                }
            } else {
                out.normals.extend(std::iter::repeat(0.0f32).take(out.positions.len() - out.normals.len()));
            }
            if let Some(uvs) = reader.read_tex_coords(0) {
                for uv in uvs.into_f32() {
                    out.tex_coords.extend_from_slice(&[uv[0], uv[1]]);
                }
            } else {
                uv_complete = false;
            }
            if let Some(indices) = reader.read_indices() {
                for i in indices.into_u32() {
                    out.indices.push(base + i);
                }
            } else {
                // No indices: emit sequential index buffer.
                out.indices.extend(base..base + out.vertex_count() as u32);
            }
        }
        if texture.is_none() {
            if let Some(info) = prim.material().pbr_metallic_roughness().base_color_texture() {
                texture = read_texture(&info.texture(), blob);
            }
        }
    }
    if !uv_complete {
        out.tex_coords.clear();
    }
    Ok((out, texture))
}

/// Extract the encoded image bytes of a texture's source image. Only
/// embedded (buffer-view) images are supported in v0 — same GLB-only
/// policy as geometry; external URIs are skipped.
fn read_texture(texture: &gltf::Texture, blob: Option<&[u8]>) -> Option<TextureData> {
    match texture.source().source() {
        gltf::image::Source::View { view, mime_type } => {
            let blob = blob?;
            let start = view.offset() as usize;
            let end = start.checked_add(view.length() as usize)?;
            if end > blob.len() {
                return None;
            }
            Some(TextureData {
                mime: mime_type.to_string(),
                bytes: blob[start..end].to_vec(),
            })
        }
        gltf::image::Source::Uri { .. } => None,
    }
}

/// glTF column-major 4x4 -> TRS via glam.
fn decompose(m: [[f32; 4]; 4]) -> scene_core::Transform {
    let mat = glam::Mat4::from_cols_array_2d(&m);
    let translation = mat.w_axis.truncate();
    let sx = mat.x_axis.length();
    let sy = mat.y_axis.length();
    let sz = mat.z_axis.length();
    let scale = glam::Vec3::new(sx, sy, sz);
    let rot_mat = glam::Mat3::from_cols(
        mat.x_axis.truncate() / sx,
        mat.y_axis.truncate() / sy,
        mat.z_axis.truncate() / sz,
    );
    let rotation = glam::Quat::from_mat3(&rot_mat);
    scene_core::Transform { translation, rotation, scale }
}

#[allow(dead_code)]
fn unused(_: &NodeArena) {}
