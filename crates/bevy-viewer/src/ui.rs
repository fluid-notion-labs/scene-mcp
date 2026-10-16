//! The egui UI: top bar, Overview side panel (Projects, Settings, Scan,
//! Scene, Photos, Videos, Debug), status line, toasts, info card, and
//! the settings applier. Port of ../scene-mcp/docs/viewer-ui-spec.md.

use bevy::prelude::*;
use bevy_egui::egui;
use bevy_egui::EguiContexts;

use crate::api::{Api, ApiRequest, ProjectNode};
use crate::scene::LoadModel;
use crate::state::{find_outliner, App, OutlinerNode, Persist};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0xff, 0xd9, 0x4f); // amber
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x88, 0x88, 0x88);
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xcc, 0xcc, 0xcc);
const OK: egui::Color32 = egui::Color32::from_rgb(0x46, 0xd1, 0x7a);
const DANGER: egui::Color32 = egui::Color32::from_rgb(0xff, 0x6b, 0x6b);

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
    let mut root = root_ui(ctx, "root-top");
    egui::Panel::top("top_bar").show_inside(&mut root, |ui| {
        ui.horizontal(|ui| {
            if ui.button("☰").clicked() {
                persist.data.overview_open = !persist.data.overview_open;
                persist.mark_dirty();
            }
            if ui.button("open model").clicked() {
                let picked = rfd::FileDialog::new()
                    .add_filter("glTF binary", &["glb"])
                    .pick_file();
                if let Some(path) = picked {
                    load_local_path(&path, &mut app, &mut loads);
                }
            }
            if ui.button("sfm").clicked() {
                pick_and_upload(&mut app, &api);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new("drag & drop a .glb anywhere").color(MUTED));
            });
        });
    });
}

/// Local GLB file → LoadModel (not persisted; the web viewer only
/// remembers same-origin models).
fn load_local_path(path: &std::path::Path, app: &mut App, loads: &mut MessageWriter<LoadModel>) {
    match std::fs::read(path) {
        Ok(bytes) => {
            let label = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("model")
                .to_string();
            app.model_label = label.clone();
            app.model_url = None; // local file: nothing to refetch on change
            app.status = format!("loaded {label}");
            loads.write(LoadModel { url: label, bytes });
        }
        Err(e) => app.toasts.push((format!("read failed: {e}"), 4.0)),
    }
}

/// File picker → split into images/videos → upload as reference media.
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
        .frame(egui::Frame::default().inner_margin(6.0))
        .show_inside(&mut root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // --- Projects (header carries the ✎ edit-mode toggle)
                let mut open = persist.data.projects_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    let edit = persist.data.edit_mode;
                    if ui
                        .add(egui::Button::selectable(edit, "✎"))
                        .clicked()
                    {
                        persist.data.edit_mode = !edit;
                        persist.mark_dirty();
                    }
                    ui.label("Projects");
                });
                sync_open(&mut persist, |d| &mut d.projects_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-projects"), |ui| {
                        projects_ui(ui, &mut app, persist.data.edit_mode, &api, &mut loads);
                    });
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // --- Settings
                let mut open = persist.data.settings_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label("Settings");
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
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // --- Scan
                let mut open = persist.data.scan_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label("Scan");
                });
                sync_open(&mut persist, |d| &mut d.scan_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-scan"), |ui| {
                        scan_ui(ui, &mut app, &api);
                    });
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // --- Scene (outliner)
                let mut open = persist.data.tree_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label("Scene");
                });
                sync_open(&mut persist, |d| &mut d.tree_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-scene"), |ui| {
                        outliner_ui(ui, &mut app);
                    });
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // --- Photos (debug-* excluded)
                let n = app
                    .photos
                    .iter()
                    .filter(|p| !p.name.starts_with("debug-"))
                    .count();
                let mut open = persist.data.photos_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(format!("Photos ({n})"));
                });
                sync_open(&mut persist, |d| &mut d.photos_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-photos"), |ui| {
                        photos_ui(ui, &app, &api, false);
                    });
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

                // --- Videos
                let n = app.videos.len();
                let mut open = persist.data.videos_open;
                ui.horizontal(|ui| {
                    arrow(ui, &mut open);
                    ui.label(format!("Videos ({n})"));
                });
                sync_open(&mut persist, |d| &mut d.videos_open, open);
                if open {
                    ui.indent(egui::Id::new("acc-videos"), |ui| {
                        videos_ui(ui, &app, &api);
                    });
                }
                ui.add_space(2.0);
                ui.separator();
                ui.add_space(2.0);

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
fn arrow(ui: &mut egui::Ui, open: &mut bool) {
    let label = if *open { "▾" } else { "▸" };
    if ui.small_button(label).clicked() {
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
        Some(root) => project_tree(ui, app, edit_mode, api, loads, &root, 0),
    }
}

fn project_tree(
    ui: &mut egui::Ui,
    app: &mut App,
    edit_mode: bool,
    api: &Api,
    loads: &mut MessageWriter<LoadModel>,
    node: &ProjectNode,
    depth: usize,
) {
    if node.name.is_empty() && node.url.is_none() {
        // root container
        for child in &node.children {
            project_tree(ui, app, edit_mode, api, loads, child, depth);
        }
        return;
    }
    match &node.url {
        Some(url) => project_leaf(ui, app, edit_mode, api, node, url, depth),
        None => project_folder(ui, app, edit_mode, api, loads, node, depth),
    }
}

fn project_leaf(
    ui: &mut egui::Ui,
    app: &mut App,
    edit_mode: bool,
    api: &Api,
    node: &ProjectNode,
    url: &str,
    depth: usize,
) {
    let disabled = node.disabled.unwrap_or(false);
    if disabled && !edit_mode {
        return;
    }
    // Strip .glb suffix for a cleaner display name.
    let display = if node.name.to_ascii_lowercase().ends_with(".glb") {
        &node.name[..node.name.len() - 4]
    } else {
        &node.name
    };
    ui.horizontal(|ui| {
        // Indent only when nested inside a folder.
        if depth > 0 {
            ui.add_space(18.0);
        }
        let label = if disabled {
            egui::RichText::new(format!("† {}", display))
                .strikethrough()
                .color(MUTED)
        } else {
            egui::RichText::new(display).color(TEXT)
        };
        let resp = ui.add(egui::Label::new(label).sense(if disabled {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        }));
        if !disabled && resp.clicked() {
            let _ = api.tx.send(ApiRequest::FetchModel { url: url.to_string() });
            app.status = format!("loading {}…", display);
        }
        if !disabled && edit_mode && ui.small_button("✕").clicked() {
            let _ = api.tx.send(ApiRequest::Tombstone { url: url.to_string() });
            app.toasts.push((format!("tombstoned {}", display), 2.6));
        }
    });
}

fn project_folder(
    ui: &mut egui::Ui,
    app: &mut App,
    edit_mode: bool,
    api: &Api,
    loads: &mut MessageWriter<LoadModel>,
    node: &ProjectNode,
    depth: usize,
) {
    let open_id = egui::Id::new(("proj-open", &node.name));
    let mut open = ui
        .ctx()
        .data_mut(|d| *d.get_temp_mut_or_insert_with(open_id, || true));
    ui.horizontal(|ui| {
        if depth > 0 {
            ui.add_space(18.0);
        }
        let arrow = if open { "▾" } else { "▸" };
        if ui
            .add(egui::Label::new(arrow).sense(egui::Sense::click()))
            .clicked()
        {
            open = !open;
            ui.ctx().data_mut(|d| d.insert_temp(open_id, open));
        }
        ui.strong(&node.name);
    });
    if open {
        ui.indent(egui::Id::new(("proj-indent", &node.name)), |ui| {
            for child in &node.children {
                project_tree(ui, app, edit_mode, api, loads, child, depth + 1);
            }
        });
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
            if ui.small_button("✕").clicked() {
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
            if ui.small_button("✕").clicked() {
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
                Some(true) => egui::RichText::new("●").color(OK),
                Some(false) => egui::RichText::new("●").color(DANGER),
                None => egui::RichText::new("●").color(MUTED),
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

/// Info card for the selected outliner node (extras from the GLB).
pub fn info_card(mut contexts: EguiContexts, mut app: ResMut<App>) {
    let Some(sel) = app.selected else { return };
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
        });
}

struct InfoCard {
    name: String,
    scene_id: Option<String>,
    part: Option<String>,
    label: Option<String>,
    notes: Option<String>,
    features: Vec<String>,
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
        let Some(path) = &file.path else { continue };
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "glb" {
            load_local_path(path, &mut app, &mut loads);
        } else {
            let name = file.name.clone();
            let Ok(bytes) = std::fs::read(path) else {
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
