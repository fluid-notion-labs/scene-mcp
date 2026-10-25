//! The egui UI: top bar, Overview side panel (Projects, Settings, Scan,
//! Scene, Photos, Videos, Debug), status line, toasts, info card, and
//! the settings applier. Port of ../scene-mcp/docs/viewer-ui-spec.md.

use bevy::prelude::*;
use bevy_egui::egui;
use bevy_egui::EguiContexts;

use crate::api::{Api, ApiRequest, ProjectNode};
use crate::scene::{LoadModel, SceneNodeId};
use crate::state::{find_outliner, resolve_node_target, App, OutlinerNode, Persist, PendingWrite, XfEdit};

// Palette matches the web viewer's CSS (viewer/src/App.svelte) so the
// native client and the browser client read as the same product
// (features.md #65: parity with the web viewer, styled like it).
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0xff, 0xd9, 0x4f); // .sel-count amber
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xee, 0xee, 0xee); // body text
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x88, 0x88, 0x88); // .muted
const LABEL: egui::Color32 = egui::Color32::from_rgb(0xaa, 0xaa, 0xaa); // summary/label text
const OK: egui::Color32 = egui::Color32::from_rgb(0x46, 0xd1, 0x7a); // status dot up
const DANGER: egui::Color32 = egui::Color32::from_rgb(0xff, 0x88, 0x88); // .error

// --- top bar ---------------------------------------------------------------

/// egui 0.34 removed `Panel::show(ctx)`: panels are shown inside a
/// manually built root Ui (see bevy_egui 0.40's examples).
fn root_ui(ctx: &egui::Context, id: &'static str) -> egui::Ui {
    egui::Ui::new(
        ctx.clone(),
        id.into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    )
}

/// Fixed top-left bar: hamburger, open-model, sfm upload, hint text.
pub fn top_bar(
    mut contexts: EguiContexts,
    mut app: ResMut<App>,
    mut persist: ResMut<Persist>,
    api: Res<Api>,
    mut loads: MessageWriter<LoadModel>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    // Web: the open/sfm buttons are hidden (rfd is native-only), so app,
    // api and loads go unused there.
    #[cfg(target_arch = "wasm32")]
    let _ = (&mut app, &api, &mut loads);
    let mut root = root_ui(ctx, "root-top");
    // Web header: bg #1f2328, 1px bottom border, padding 8px 12px.
    egui::Panel::top("top_bar")
        .frame(
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 8))
                .fill(HEADER_FILL),
        )
        .show_inside(&mut root, |ui| {
        ui.horizontal(|ui| {
            if ui.button("☰").clicked() {
                persist.data.overview_open = !persist.data.overview_open;
                persist.mark_dirty();
            }
            // Web: no local file dialogs (rfd is native-only); a browser
            // <input type=file> path is future work. Hide both buttons.
            #[cfg(not(target_arch = "wasm32"))]
            if ui.button("open model").clicked() {
                let picked = rfd::FileDialog::new()
                    .add_filter("glTF binary", &["glb"])
                    .pick_file();
                if let Some(path) = picked {
                    load_local_path(&path, &mut app, &mut loads);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if ui.button("sfm").clicked() {
                pick_and_upload(&mut app, &api);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new("drag & drop a .glb anywhere").color(MUTED));
            });
        });
    });
}

/// Local GLB content → LoadModel (not persisted; the web viewer only
/// remembers same-origin models). Shared by the native file picker and
/// web drag & drop (which delivers bytes, not paths).
fn load_local_bytes(name: &str, bytes: Vec<u8>, app: &mut App, loads: &mut MessageWriter<LoadModel>) {
    let label = name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name)
        .to_string();
    app.model_label = label.clone();
    app.model_url = None; // local file: nothing to refetch on change
    app.status = format!("loaded {label}");
    loads.write(LoadModel { url: label, bytes });
}

/// Native path variant (file picker, drag & drop with a real path).
#[cfg(not(target_arch = "wasm32"))]
fn load_local_path(path: &std::path::Path, app: &mut App, loads: &mut MessageWriter<LoadModel>) {
    match std::fs::read(path) {
        Ok(bytes) => {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("model.glb")
                .to_string();
            load_local_bytes(&name, bytes, app, loads);
        }
        Err(e) => app.toasts.push((format!("read failed: {e}"), 4.0)),
    }
}

/// File picker → split into images/videos → upload as reference media.
/// Web: the sfm button is hidden (no local file dialog); a browser
/// <input type=file> replacement is future work.
#[cfg(not(target_arch = "wasm32"))]
fn pick_and_upload(app: &mut App, api: &Api) {
    let Some(files) = rfd::FileDialog::new().pick_files() else {
        return;
    };
    let mut photos = Vec::new();
    let mut videos = Vec::new();
    for path in files {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let Ok(bytes) = std::fs::read(&path) else {
            app.toasts.push((format!("read failed: {name}"), 4.0));
            continue;
        };
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "webp" => photos.push((name, bytes)),
            "mp4" | "mov" | "webm" | "avi" => videos.push((name, bytes)),
            other => app
                .toasts
                .push((format!("skipped .{other}: not media"), 3.0)),
        }
    }
    if !photos.is_empty() {
        let n = photos.len();
        let _ = api.tx.send(ApiRequest::UploadPhotos { files: photos });
        app.toasts.push((format!("{n} photo(s) uploading…"), 2.6));
    }
    if !videos.is_empty() {
        let n = videos.len();
        let _ = api.tx.send(ApiRequest::UploadVideos { files: videos });
        app.toasts.push((format!("{n} video(s) uploading…"), 2.6));
    }
}

// --- overview panel --------------------------------------------------------

/// Floating left panel with the accordions (280px, like the web viewer).
/// Accordion open state lives in `Persist`; bodies are written inline
/// (not as closures) so state can be borrowed one piece at a time.
pub fn overview_panel(
    mut contexts: EguiContexts,
    mut app: ResMut<App>,
    mut persist: ResMut<Persist>,
    api: Res<Api>,
    mut loads: MessageWriter<LoadModel>,
) {
    if !persist.data.overview_open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else { return };
    let mut root = root_ui(ctx, "root-side");
    egui::Panel::left("overview")
        .exact_size(280.0)
        .resizable(false)
        .frame(egui::Frame::new().inner_margin(6.0).fill(PANEL_FILL))
        .show_inside(&mut root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // --- Projects (header carries the ✎ edit-mode toggle)
                let mut open = persist.data.projects_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    let edit = persist.data.edit_mode;
                    if ui
                        // ✎ has no glyph in egui's default fonts; ✏ does.
                        .add(egui::Button::selectable(edit, "✏"))
                        .clicked()
                    {
                        persist.data.edit_mode = !edit;
                        persist.mark_dirty();
                    }
                    ui.label(section_label("Projects"));
                });
                sync_open(&mut persist, |d| &mut d.projects_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-projects"), |ui| {
                        projects_ui(ui, &mut app, persist.data.edit_mode, &api, &mut loads);
                    });
                }
                ui.add_space(4.0);

                // --- Settings
                let mut open = persist.data.settings_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(section_label("Settings"));
                });
                sync_open(&mut persist, |d| &mut d.settings_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-settings"), |ui| {
                        let before = (persist.data.ambient, persist.data.directional);
                        // egui 0.34 has no Slider::step; round to the web
                        // viewer's 0.05 grid after the fact.
                        ui.add(egui::Slider::new(&mut persist.data.ambient, 0.0..=3.0).text("ambient"));
                        persist.data.ambient = (persist.data.ambient * 20.0).round() / 20.0;
                        ui.checkbox(&mut persist.data.directional, "directional");
                        if (persist.data.ambient, persist.data.directional) != before {
                            persist.mark_dirty();
                        }
                    });
                }
                ui.add_space(4.0);

                // --- Scan
                let mut open = persist.data.scan_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(section_label("Scan"));
                });
                sync_open(&mut persist, |d| &mut d.scan_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-scan"), |ui| {
                        scan_ui(ui, &mut app, &api);
                    });
                }
                ui.add_space(4.0);

                // --- Scene (outliner)
                let mut open = persist.data.tree_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(section_label("Scene"));
                });
                sync_open(&mut persist, |d| &mut d.tree_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-scene"), |ui| {
                        outliner_ui(ui, &mut app);
                    });
                }
                ui.add_space(4.0);

                // --- Photos (debug-* excluded)
                let n = app
                    .photos
                    .iter()
                    .filter(|p| !p.name.starts_with("debug-"))
                    .count();
                let mut open = persist.data.photos_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(section_label(&format!("Photos ({n})")));
                });
                sync_open(&mut persist, |d| &mut d.photos_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-photos"), |ui| {
                        photos_ui(ui, &app, &api, false);
                    });
                }
                ui.add_space(4.0);

                // --- Videos
                let n = app.videos.len();
                let mut open = persist.data.videos_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(section_label(&format!("Videos ({n})")));
                });
                sync_open(&mut persist, |d| &mut d.videos_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-videos"), |ui| {
                        videos_ui(ui, &app, &api);
                    });
                }
                ui.add_space(4.0);

                // --- Debug (photos named debug-*)
                let n = app
                    .photos
                    .iter()
                    .filter(|p| p.name.starts_with("debug-"))
                    .count();
                let mut open = persist.data.debug_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(format!("Debug ({n})"));
                });
                sync_open(&mut persist, |d| &mut d.debug_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-debug"), |ui| {
                        photos_ui(ui, &app, &api, true);
                    });
                }
            });
        });
}

/// The ▾/▸ accordion toggle.
/// Accordion toggle. Painted triangle (same shape egui's collapsing
/// headers draw) rather than a glyph: the default egui fonts have no
/// ▸/▾ — those render as tofu squares.
fn arrow(ui: &mut egui::Ui, open: &mut bool) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::click());
    let visuals = ui.style().interact(&resp);
    let rect =
        egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0) * 0.75);
    let mut points = vec![rect.left_top(), rect.right_top(), rect.center_bottom()];
    use std::f32::consts::TAU;
    let openness = if *open { 1.0 } else { 0.0 };
    let rotation =
        egui::emath::Rot2::from_angle(egui::remap(openness, 0.0..=1.0, -TAU / 4.0..=0.0));
    for p in &mut points {
        *p = rect.center() + rotation * (*p - rect.center());
    }
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        visuals.fg_stroke.color,
        egui::Stroke::NONE,
    ));
    if resp.clicked() {
        *open = !*open;
    }
}

/// Write the accordion state back and mark dirty only on change.
fn sync_open(persist: &mut Persist, mut key: impl FnMut(&mut crate::state::Persisted) -> &mut bool, open: bool) {
    if *key(&mut persist.data) != open {
        *key(&mut persist.data) = open;
        persist.mark_dirty();
    }
}

fn projects_ui(
    ui: &mut egui::Ui,
    app: &mut App,
    edit_mode: bool,
    api: &Api,
    loads: &mut MessageWriter<LoadModel>,
) {
    // Clone the tree out of app so rows can act on app (request / load).
    match app.projects.clone() {
        None => {
            ui.label(egui::RichText::new("(no projects yet)").color(MUTED));
        }
        Some(root) => project_tree(ui, app, edit_mode, api, loads, &root),
    }
}

fn project_tree(
    ui: &mut egui::Ui,
    app: &mut App,
    edit_mode: bool,
    api: &Api,
    loads: &mut MessageWriter<LoadModel>,
    node: &ProjectNode,
) {
    if node.name.is_empty() && node.url.is_none() {
        // root container
        for child in &node.children {
            project_tree(ui, app, edit_mode, api, loads, child);
        }
        return;
    }
    match &node.url {
        Some(url) => {
            let disabled = node.disabled.unwrap_or(false);
            if disabled && !edit_mode {
                return; // hidden when edit mode is off
            }
            ui.horizontal_wrapped(|ui| {
                let label = if disabled {
                    egui::RichText::new(format!("† {}", node.name))
                        .strikethrough()
                        .color(MUTED)
                } else {
                    egui::RichText::new(&node.name).color(TEXT)
                };
                let resp = ui.add(egui::Label::new(label).sense(if disabled {
                    egui::Sense::hover()
                } else {
                    egui::Sense::click()
                }));
                if !disabled && resp.clicked() {
                    // Project scenes load through the server worker.
                    let _ = api.tx.send(ApiRequest::FetchModel { url: url.clone() });
                    app.status = format!("loading {}…", node.name);
                }
                if !disabled && edit_mode && ui.small_button("✖").clicked() {
                    let _ = api.tx.send(ApiRequest::Tombstone { url: url.clone() });
                    app.toasts.push((format!("tombstoned {}", node.name), 2.6));
                }
            });
            let _ = loads; // local loads go through top bar / drop, not the tree
        }
        None => {
            ui.strong(&node.name);
            for child in &node.children {
                project_tree(ui, app, edit_mode, api, loads, child);
            }
        }
    }
}

fn scan_ui(ui: &mut egui::Ui, app: &mut App, api: &Api) {
    let f = &mut app.scan_form;
    // Prefill the model path from the current model (web behaviour),
    // only while the field is empty.
    if f.model.is_empty() {
        if let Some(url) = app.model_url.clone() {
            if url.ends_with(".glb") && !url.ends_with("/api/scene.glb") {
                f.model = url;
            }
        }
    }
    egui::ComboBox::from_label("mode")
        .selected_text(&*f.mode)
        .show_ui(ui, |ui| {
            for m in ["voxels", "walls", "layout"] {
                ui.selectable_value(&mut f.mode, m.to_string(), m);
            }
        });
    ui.add(egui::TextEdit::singleline(&mut f.model).hint_text("path on server"));
    ui.add(
        egui::TextEdit::singleline(&mut f.footprint).hint_text("footprint WxD (e.g. 10x12)"),
    );
    match f.mode.as_str() {
        "voxels" => {
            ui.add(egui::Slider::new(&mut f.voxel, 0.05..=5.0).text("voxel size m"));
            ui.checkbox(&mut f.animate, "animate reveal");
        }
        "walls" => {
            ui.add(egui::Slider::new(&mut f.pause_ms, 0..=2000).text("pause ms"));
        }
        _ => {
            ui.add(egui::TextEdit::singleline(&mut f.algo));
            ui.add(egui::Slider::new(&mut f.roof_h, 0.5..=10.0).text("roof height m"));
            ui.add(egui::Slider::new(&mut f.min_len, 0.1..=10.0).text("min wall length m"));
            ui.label(
                egui::RichText::new("no cached voxels yet — Run scans them first").color(MUTED),
            );
        }
    }
    ui.horizontal(|ui| {
        if ui.button("▶ Run").clicked() {
            if f.model.trim().is_empty() {
                app.status = "no model path".into();
            } else {
                let footprint = f.footprint.trim();
                let mut body = serde_json::json!({
                    "path": f.model.trim(),
                    "mode": f.mode,
                    "footprint": if footprint.is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::json!(footprint)
                    },
                });
                match f.mode.as_str() {
                    "voxels" => {
                        body["voxel"] = serde_json::json!(f.voxel);
                        if f.animate {
                            body["animate"] = serde_json::json!(true);
                        }
                    }
                    "layout" => {
                        body["algo"] = serde_json::json!(f.algo);
                        body["roof_h"] = serde_json::json!(f.roof_h);
                        body["min_len"] = serde_json::json!(f.min_len);
                    }
                    _ => {
                        body["pause_ms"] = serde_json::json!(f.pause_ms);
                    }
                }
                let _ = api.tx.send(ApiRequest::ScanRun(body));
                app.status = "scan starting…".into();
            }
        }
        if ui.button("■ Stop").clicked() {
            let _ = api.tx.send(ApiRequest::ScanStop);
            app.status = "stop requested…".into();
        }
        if ui.button("Clear boxes").clicked() {
            let _ = api.tx.send(ApiRequest::ClearAnnotations);
        }
    });
    let s = &app.scan;
    let (text, color) = if s.running {
        (format!("running: {} — {}", s.mode, s.progress), ACCENT)
    } else if s.progress.is_empty() {
        ("idle".into(), MUTED)
    } else {
        (s.progress.clone(), MUTED)
    };
    ui.label(egui::RichText::new(text).color(color));
}

fn outliner_ui(ui: &mut egui::Ui, app: &mut App) {
    if app.outliner.is_empty() {
        ui.label(egui::RichText::new("(no model loaded)").color(MUTED));
        return;
    }
    // Selection is collected into a local so nodes can be borrowed
    // immutably while it changes.
    let mut sel = app.selected;
    for node in &app.outliner {
        outliner_node(ui, node, &mut sel);
    }
    if app.selected != sel {
        app.selected = sel;
    }
}

fn outliner_node(
    ui: &mut egui::Ui,
    node: &OutlinerNode,
    selected: &mut Option<Entity>,
) {
    let is_sel = *selected == Some(node.entity);
    let open_id = egui::Id::new(("outliner-open", node.entity));
    let mut open = ui
        .ctx()
        .data_mut(|d| *d.get_temp_mut_or_insert_with(open_id, || false));
    ui.horizontal(|ui| {
        if !node.children.is_empty() {
            let label = if open { "▾" } else { "▸" };
            if ui.small_button(label).clicked() {
                open = !open;
                ui.ctx().data_mut(|d| d.insert_temp(open_id, open));
            }
        }
        if ui
            .add(egui::Button::selectable(is_sel, &node.name))
            .clicked()
        {
            *selected = Some(node.entity);
        }
    });
    if open && !node.children.is_empty() {
        ui.indent(egui::Id::new(("outliner-indent", node.entity)), |ui| {
            for child in &node.children {
                outliner_node(ui, child, selected);
            }
        });
    }
}

fn photos_ui(ui: &mut egui::Ui, app: &App, api: &Api, debug: bool) {
    let rows: Vec<&crate::api::PhotoMeta> = app
        .photos
        .iter()
        .filter(|p| p.name.starts_with("debug-") == debug)
        .collect();
    if rows.is_empty() {
        let what = if debug { "(none)" } else { "(no photos)" };
        ui.label(egui::RichText::new(what).color(MUTED));
        return;
    }
    for p in rows {
        ui.horizontal_wrapped(|ui| {
            let mut text = p.name.clone();
            if p.camera.is_some() {
                text.push_str(" 📷");
            }
            ui.label(egui::RichText::new(text).color(TEXT));
            if ui.small_button("✖").clicked() {
                let _ = api.tx.send(ApiRequest::DeletePhoto(p.id));
            }
        });
    }
}

fn videos_ui(ui: &mut egui::Ui, app: &App, api: &Api) {
    if app.videos.is_empty() {
        ui.label(egui::RichText::new("(no videos)").color(MUTED));
        return;
    }
    for v in &app.videos {
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(&v.name).color(TEXT));
            if ui.small_button("✖").clicked() {
                let _ = api.tx.send(ApiRequest::DeleteVideo(v.id));
            }
        });
    }
}

// --- overlays --------------------------------------------------------------

/// Top-center status line (connection state, load progress, errors).
pub fn status_line(mut contexts: EguiContexts, app: Res<App>) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::Window::new("status")
        .anchor(egui::Align2::CENTER_TOP, [0.0, 8.0])
        .title_bar(false)
        .resizable(false)
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            let dot = match app.server_up {
                Some(true) => egui::RichText::new("■").color(OK),
                Some(false) => egui::RichText::new("■").color(DANGER),
                None => egui::RichText::new("■").color(MUTED),
            };
            ui.horizontal(|ui| {
                ui.label(dot);
                ui.label(egui::RichText::new(&app.status).color(MUTED));
            });
        });
}

/// Bottom-center transient messages (~2.6s).
pub fn toasts_ui(mut contexts: EguiContexts, app: Res<App>) {
    if app.toasts.is_empty() {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::Window::new("toasts")
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -12.0])
        .title_bar(false)
        .resizable(false)
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            for (text, _) in &app.toasts {
                ui.label(egui::RichText::new(text).color(ACCENT));
            }
        });
}

/// Info card for the selected outliner node (extras from the GLB),
/// plus the transform editor: translation (m), Euler XYZ rotation
/// (degrees) and scale. Edits apply to the entity immediately and are
/// queued for write-back to the project GLB (debounced POST
/// /api/transform) when the model came from a server url.
pub fn info_card(
    mut contexts: EguiContexts,
    mut app: ResMut<App>,
    node_ids: Query<(Entity, &SceneNodeId)>,
    mut trs: Query<&mut Transform>,
    parents: Query<&ChildOf>,
    time: Res<Time>,
) {
    let Some(sel) = app.selected else { app.xf_edit = None; return };
    let Some(node) = find_outliner(&app.outliner, sel) else {
        app.selected = None; // node vanished with the last model swap
        return;
    };
    // Copy the extras out so the borrow of app.outliner ends before the
    // egui window runs.
    let card = InfoCard {
        name: node.name.clone(),
        scene_id: node.extra_str("scene_id"),
        part: node.extra_str("part"),
        label: node.extra_str("label"),
        notes: node.extra_str("notes"),
        features: node
            .extras
            .as_ref()
            .and_then(|e| e.get("features"))
            .map(|f| match f {
                serde_json::Value::Array(a) => a
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
                serde_json::Value::String(s) => vec![s.clone()],
                _ => Vec::new(),
            })
            .unwrap_or_default(),
    };
    // Addressable node for edits: the picked entity may be a mesh child
    // of the node that carries scene_id + Transform.
    let target = resolve_node_target(sel, &node_ids, &parents);
    let scene_id = target
        .and_then(|t| node_ids.get(t).ok())
        .map(|(_, s)| s.0.clone());
    let writable = scene_id.as_deref().is_some_and(|s| s.parse::<u32>().is_ok())
        && app
            .model_url
            .as_deref()
            .is_some_and(|u| u.starts_with("/work/") || u.starts_with("/fixtures/"));

    // Rebuild the edit buffer when the selection (or its entity) changed.
    if app.xf_edit.as_ref().map(|e| e.entity) != Some(sel) {
        app.xf_edit = match (target, scene_id.clone()) {
            (Some(target), Some(scene_id)) => trs.get(target).ok().map(|tr| {
                let (x, y, z) = tr.rotation.to_euler(EulerRot::XYZ);
                XfEdit {
                    entity: sel,
                    target,
                    translation: tr.translation.to_array(),
                    euler_deg: [x.to_degrees(), y.to_degrees(), z.to_degrees()],
                    scale: tr.scale.to_array(),
                    scene_id: Some(scene_id),
                    writable,
                }
            }),
            _ => None,
        };
    }

    let Ok(ctx) = contexts.ctx_mut() else { return };
    egui::Window::new("info")
        .anchor(egui::Align2::RIGHT_TOP, [-8.0, 28.0])
        .resizable(false)
        .show(ctx, |ui| {
            ui.strong(&card.name);
            for (key, val) in [
                ("scene_id", &card.scene_id),
                ("part", &card.part),
                ("label", &card.label),
            ] {
                if let Some(v) = val {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{key}:")).color(MUTED));
                        ui.label(v);
                    });
                }
            }
            if let Some(notes) = &card.notes {
                ui.separator();
                ui.label(notes);
            }
            if !card.features.is_empty() {
                ui.separator();
                ui.checkbox(&mut app.show_features, "features");
                if app.show_features {
                    for f in &card.features {
                        ui.label(format!("· {f}"));
                    }
                }
            }
            transform_editor(ui, app, &mut trs, time.elapsed_secs());
        });
}

/// Drag fields for T/R/S. Rotation shows Euler XYZ degrees (Blender's
/// XYZ rotation mode); edits rewrite the entity's `Transform` at once
/// and queue the server write-back.
fn transform_editor(
    ui: &mut egui::Ui,
    mut app: ResMut<App>,
    trs: &mut Query<&mut Transform>,
    now: f32,
) {
    let Some(mut xf) = app.xf_edit.take() else { return };
    ui.separator();
    ui.label(egui::RichText::new("transform").color(MUTED));
    if !xf.writable {
        ui.label(
            egui::RichText::new(
                "read-only — open the model from projects to edit",
            )
            .color(MUTED)
            .small(),
        );
    }
    let mut trans = xf.translation;
    let mut euler = xf.euler_deg;
    let mut scale = xf.scale;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("P").color(MUTED));
        for v in &mut trans {
            changed |= ui
                .add_enabled(xf.writable, egui::DragValue::new(v).speed(0.02).max_decimals(3))
                .changed();
        }
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("R").color(MUTED));
        for v in &mut euler {
            changed |= ui
                .add_enabled(xf.writable, egui::DragValue::new(v).speed(1.0).max_decimals(2).suffix("°"))
                .changed();
        }
    });
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("S").color(MUTED));
        for v in &mut scale {
            changed |= ui
                .add_enabled(xf.writable, egui::DragValue::new(v).speed(0.01).max_decimals(3))
                .changed();
        }
    });
    if changed {
        let mut rot = [0.0f32; 4];
        if let Ok(mut tr) = trs.get_mut(xf.target) {
            tr.translation = Vec3::from(trans);
            tr.rotation = Quat::from_euler(
                EulerRot::XYZ,
                euler[0].to_radians(),
                euler[1].to_radians(),
                euler[2].to_radians(),
            );
            tr.scale = Vec3::from(scale);
            rot = tr.rotation.to_array();
        }
        if xf.writable {
            let url = app.model_url.clone();
            if let (Some(url), Some(sid)) = (
                url,
                xf.scene_id.as_deref().and_then(|s| s.parse::<u32>().ok()),
            ) {
                app.pending_write = Some(PendingWrite {
                    body: serde_json::json!({
                        "url": url,
                        "scene_id": sid,
                        "transform": {
                            "translation": trans,
                            "rotation": rot,
                            "scale": scale,
                        }
                    }),
                    due: now + 0.35,
                });
            }
        }
    }
    xf.translation = trans;
    xf.euler_deg = euler;
    xf.scale = scale;
    // Put the buffer back (take() cleared it; a selection change would
    // rebuild it anyway).
    if app.xf_edit.is_none() && app.selected == Some(xf.entity) {
        app.xf_edit = Some(xf);
    }
}

struct InfoCard {
    name: String,
    scene_id: Option<String>,
    part: Option<String>,
    label: Option<String>,
    notes: Option<String>,
    features: Vec<String>,
}

// --- style ------------------------------------------------------------------

/// Panel/window background, matching the 3D viewport. Must be set both
/// via `apply_style` (global egui theme) and explicitly on panel frames:
/// egui 0.34's `Frame::default()` is transparent, so panels given a
/// custom frame never paint `panel_fill`.
/// Web `.panel { background: #181b20 }`.
pub const PANEL_FILL: egui::Color32 = egui::Color32::from_rgb(0x18, 0x1b, 0x20);
/// Web `header/.panel details { background: #1f2328 }`.
pub const HEADER_FILL: egui::Color32 = egui::Color32::from_rgb(0x1f, 0x23, 0x28);
/// Web borders: `#333` (header bottom, panel edge, card border).
pub const STROKE: egui::Color32 = egui::Color32::from_rgb(0x33, 0x33, 0x33);
/// Web `button { background: #2a3a4a; border-color: #4a6a8a; color: #e0f0ff }`.
const BTN_BG: egui::Color32 = egui::Color32::from_rgb(0x2a, 0x3a, 0x4a);
const BTN_BORDER: egui::Color32 = egui::Color32::from_rgb(0x4a, 0x6a, 0x8a);
const BTN_TEXT: egui::Color32 = egui::Color32::from_rgb(0xe0, 0xf0, 0xff);
/// Hover: one step lighter than the web base button.
const BTN_HOVER_BG: egui::Color32 = egui::Color32::from_rgb(0x35, 0x49, 0x5e);
const BTN_HOVER_BORDER: egui::Color32 = egui::Color32::from_rgb(0x6a, 0x8a, 0xaa);
/// Pressed: one step darker.
const BTN_ACTIVE_BG: egui::Color32 = egui::Color32::from_rgb(0x1f, 0x2d, 0x3a);
/// Web `input[type=text] { background: #111 }` (PWA bg #111316).
const INPUT_BG: egui::Color32 = egui::Color32::from_rgb(0x11, 0x13, 0x16);

/// Force the dark theme and apply the web viewer's visual language:
/// panel/card surfaces, 1px #333 strokes, blue-gray buttons with 4px
/// corners, amber selection. egui otherwise runs its light theme here,
/// which read as washed-out gray with low-contrast text. Runs once,
/// first frame the context exists.
pub fn apply_style(mut contexts: EguiContexts, mut done: Local<bool>) {
    if *done {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else { return };
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|style| {
        let v = &mut style.visuals;
        // Surfaces.
        v.panel_fill = PANEL_FILL;
        v.window_fill = HEADER_FILL;
        v.extreme_bg_color = INPUT_BG; // text inputs, sliders
        v.faint_bg_color = HEADER_FILL;
        v.window_stroke = egui::Stroke::new(1.0, STROKE);
        v.override_text_color = Some(TEXT);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = HEADER_FILL;
        w.noninteractive.bg_stroke = egui::Stroke::new(1.0, STROKE);
        w.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = egui::CornerRadius::same(4);
        // Buttons: web `button` blue-gray.
        w.inactive.bg_fill = BTN_BG;
        w.inactive.weak_bg_fill = BTN_BG;
        w.inactive.bg_stroke = egui::Stroke::new(1.0, BTN_BORDER);
        w.inactive.fg_stroke = egui::Stroke::new(1.0, BTN_TEXT);
        w.inactive.corner_radius = egui::CornerRadius::same(4);
        w.hovered.bg_fill = BTN_HOVER_BG;
        w.hovered.weak_bg_fill = BTN_HOVER_BG;
        w.hovered.bg_stroke = egui::Stroke::new(1.0, BTN_HOVER_BORDER);
        w.hovered.fg_stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
        w.hovered.corner_radius = egui::CornerRadius::same(4);
        w.active.bg_fill = BTN_ACTIVE_BG;
        w.active.weak_bg_fill = BTN_ACTIVE_BG;
        w.active.bg_stroke = egui::Stroke::new(1.0, BTN_BORDER);
        w.active.fg_stroke = egui::Stroke::new(1.0, BTN_TEXT);
        w.active.corner_radius = egui::CornerRadius::same(4);
        // Expanded/collapsible headers sit on card fill like the web
        // `.panel details`.
        w.open.bg_fill = HEADER_FILL;
        w.open.weak_bg_fill = HEADER_FILL;
        w.open.bg_stroke = egui::Stroke::new(1.0, STROKE);
        w.open.fg_stroke = egui::Stroke::new(1.0, TEXT);
        w.open.corner_radius = egui::CornerRadius::same(4);
        // Selection highlight = the web viewer's amber accents.
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = egui::Stroke::new(1.0, egui::Color32::BLACK);
    });
    *done = true;
}

/// Section summary style, matching the web viewer's `.panel summary`
/// (12px uppercase #aaa).
fn section_label(text: &str) -> egui::RichText {
    egui::RichText::new(text.to_uppercase()).small().color(LABEL)
}

// --- viewport --------------------------------------------------------------

/// Drag & drop: .glb loads as a model; images/videos upload as media.
pub fn handle_dropped_files(
    mut contexts: EguiContexts,
    mut app: ResMut<App>,
    api: Res<Api>,
    mut loads: MessageWriter<LoadModel>,
) {
    let Ok(ctx) = contexts.ctx_mut() else { return };
    let files = ctx.input(|i| i.raw.dropped_files.clone());
    if files.is_empty() {
        return;
    }
    let mut photos = Vec::new();
    let mut videos = Vec::new();
    for file in &files {
        let name = file.name.clone();
        let ext = name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        // Native drops carry a real path; browser drops carry the bytes
        // directly in `file.bytes` (egui fills it on wasm).
        let bytes = if let Some(b) = &file.bytes {
            Some(b.to_vec())
        } else if let Some(path) = &file.path {
            match std::fs::read(path) {
                Ok(b) => Some(b),
                Err(e) => {
                    app.toasts.push((format!("read failed: {name}: {e}"), 4.0));
                    None
                }
            }
        } else {
            None
        };
        let Some(bytes) = bytes else { continue };
        if ext == "glb" {
            load_local_bytes(&name, bytes, &mut app, &mut loads);
        } else {
            match ext.as_str() {
                "jpg" | "jpeg" | "png" | "webp" => photos.push((name, bytes)),
                "mp4" | "mov" | "webm" | "avi" => videos.push((name, bytes)),
                other => app
                    .toasts
                    .push((format!("skipped .{other}: not media"), 3.0)),
            }
        }
    }
    if !photos.is_empty() {
        let n = photos.len();
        let _ = api.tx.send(ApiRequest::UploadPhotos { files: photos });
        app.toasts.push((format!("{n} photo(s) uploading…"), 2.6));
    }
    if !videos.is_empty() {
        let n = videos.len();
        let _ = api.tx.send(ApiRequest::UploadVideos { files: videos });
        app.toasts.push((format!("{n} video(s) uploading…"), 2.6));
    }
}

// --- settings applier ------------------------------------------------------

/// Push the persisted light settings into the world. Runs on change
/// only; the first run captures the directional light's illuminance as
/// the "on" baseline (the checkbox toggles to zero and back).
pub fn apply_light_settings(
    persist: Res<Persist>,
    // bevy 0.19 moved ambient light to the GlobalAmbientLight resource.
    mut ambient: ResMut<bevy::light::GlobalAmbientLight>,
    lights: Query<&mut DirectionalLight>,
    mut last: Local<Option<(f32, bool)>>,
    mut base: Local<Option<f32>>,
) {
    let target = (persist.data.ambient, persist.data.directional);
    if *last == Some(target) {
        return;
    }
    ambient.brightness = persist.data.ambient;
    for mut light in lights {
        let base = *base.get_or_insert(light.illuminance);
        light.illuminance = if persist.data.directional { base } else { 0.0 };
    }
    *last = Some(target);
}
