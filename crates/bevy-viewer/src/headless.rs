//! Headless rendering: no window; the scene + egui render into an
//! offscreen image target which is read back to disk as PNG. Adapted
//! from vendored bevy's `examples/app/headless_renderer.rs`.
//!
//! Input is absent in this mode — it exists so the agent can run and
//! visually verify the app without popping a window onto the desktop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bevy::app::ScheduleRunnerPlugin;
use bevy::camera::RenderTarget;
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode, PollType,
    TexelCopyBufferInfo, TexelCopyBufferLayout, TextureFormat, TextureUsages,
};
use bevy::render::renderer::{
    RenderContext, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
};
use bevy::render::{Extract, Render, RenderApp, RenderSystems};

/// Offscreen target size (16:9; the interactive window is 1920x1200).
pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;

/// Marker resource for headless mode.
#[derive(Resource)]
pub struct Headless(pub bool);

/// Main-world request for the next readback: set the path, enable the
/// copier, and the next rendered frame lands in that file.
#[derive(Resource, Default)]
pub struct ShotRequest(pub Option<String>);

/// Build the camera render target and the matching readback copier.
/// Attach the returned `RenderTarget` to the camera (with
/// `Tonemapping::Linear`, as the upstream example does).
pub fn make_render_target(
    images: &mut ResMut<Assets<Image>>,
    render_device: &RenderDevice,
) -> (RenderTarget, ImageCopier) {
    let size = Extent3d {
        width: WIDTH,
        height: HEIGHT,
        ..Default::default()
    };
    let mut target_image =
        Image::new_target_texture(WIDTH, HEIGHT, TextureFormat::Rgba8UnormSrgb, None);
    target_image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let target_handle = images.add(target_image);
    let copier = ImageCopier::new(target_handle.clone(), size, render_device);
    (RenderTarget::Image(target_handle.into()), copier)
}

/// All headless plumbing: render-world copy/readback + main-world saver.
pub struct HeadlessPlugin;

impl Plugin for HeadlessPlugin {
    fn build(&self, app: &mut App) {
        let (s, r) = crossbeam_channel::unbounded();
        app.insert_resource(MainWorldReceiver(r))
            .insert_resource(ShotRequest::default())
            .add_systems(PreUpdate, save_shots);
        app.sub_app_mut(RenderApp)
            .insert_resource(RenderWorldSender(s))
            .add_systems(ExtractSchedule, image_copy_extract)
            .add_systems(
                Render,
                receive_image_from_buffer.after(RenderSystems::Render),
            )
            .add_systems(
                RenderGraph,
                image_copy_driver.after(RenderGraphSystems::Submit),
            );
    }
}

/// Scheduler alternative to the winit runner (call from main).
pub fn runner_plugin() -> ScheduleRunnerPlugin {
    ScheduleRunnerPlugin::run_loop(std::time::Duration::from_secs_f64(1.0 / 60.0))
}

// --- main world ------------------------------------------------------------

#[derive(Resource, Deref)]
struct MainWorldReceiver(crossbeam_channel::Receiver<Vec<u8>>);

fn save_shots(
    copiers: Query<&ImageCopier>,
    receiver: Res<MainWorldReceiver>,
    mut images: ResMut<Assets<Image>>,
    mut request: ResMut<ShotRequest>,
) {
    // Only stage frames while a shot is pending; drain otherwise.
    let Some(path) = request.0.clone() else {
        while receiver.try_recv().is_ok() {}
        return;
    };
    // A request just came in (or is still waiting for its frame): make
    // sure the render world is copying and sending.
    for copier in copiers.iter() {
        if !copier.enabled.load(Ordering::Relaxed) {
            copier.enabled.store(true, Ordering::Relaxed);
        }
    }
    let mut data = Vec::new();
    while let Ok(frame) = receiver.try_recv() {
        data = frame; // keep the most recent
    }
    if data.is_empty() {
        return;
    }
    let mut cpu_image = Image::new_target_texture(WIDTH, HEIGHT, TextureFormat::Rgba8UnormSrgb, None);
    let row_bytes = WIDTH as usize * 4;
    let aligned_row_bytes = RenderDevice::align_copy_bytes_per_row(row_bytes);
    cpu_image.data = Some(
        data.chunks(aligned_row_bytes)
            .take(HEIGHT as usize)
            .flat_map(|row| &row[..row_bytes.min(row.len())])
            .cloned()
            .collect(),
    );
    let handle = images.add(cpu_image);
    let dynamic = images
        .get_mut(&handle)
        .unwrap()
        .clone()
        .try_into_dynamic()
        .expect("readback image converts to dynamic");
    if let Err(e) = dynamic.to_rgba8().save(&path) {
        eprintln!("[viewer] headless save failed ({path}): {e}");
    } else {
        eprintln!("[viewer] headless shot -> {path}");
    }
    request.0 = None;
    // One shot per request: stop copying until the next request.
    for copier in &copiers {
        copier.enabled.store(false, Ordering::Relaxed);
    }
}

// --- render world ----------------------------------------------------------

/// Copies the render target into a staging buffer each frame.
#[derive(Clone, Component)]
pub struct ImageCopier {
    buffer: Buffer,
    pub enabled: Arc<AtomicBool>,
    src_image: Handle<Image>,
}

impl ImageCopier {
    pub fn new(src_image: Handle<Image>, size: Extent3d, render_device: &RenderDevice) -> Self {
        let padded_bytes_per_row =
            RenderDevice::align_copy_bytes_per_row(size.width as usize * 4);
        let buffer = render_device.create_buffer(&BufferDescriptor {
            label: Some("headless readback buffer"),
            size: padded_bytes_per_row as u64 * size.height as u64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            enabled: Arc::new(AtomicBool::new(false)),
            src_image,
        }
    }
}

#[derive(Clone, Default, Resource, Deref, DerefMut)]
struct ImageCopiers(Vec<ImageCopier>);

fn image_copy_extract(mut commands: Commands, copiers: Extract<Query<&ImageCopier>>) {
    commands.insert_resource(ImageCopiers(copiers.iter().cloned().collect()));
}

fn image_copy_driver(
    render_context: RenderContext,
    copiers: Res<ImageCopiers>,
    render_queue: Res<RenderQueue>,
    gpu_images: Res<RenderAssets<bevy::render::texture::GpuImage>>,
) {
    for copier in copiers.iter() {
        if !copier.enabled.load(Ordering::Relaxed) {
            continue;
        }
        let src_image = gpu_images.get(&copier.src_image).unwrap();

        let mut encoder = render_context
            .render_device()
            .create_command_encoder(&CommandEncoderDescriptor::default());

        let format = src_image.texture_descriptor.format;
        let block_dimensions = format.block_dimensions();
        let block_size = format.block_copy_size(None).unwrap();

        // copy_texture_to_buffer works row-aligned to
        // COPY_BYTES_PER_ROW_ALIGNMENT; pad and unpad at map time.
        let padded_bytes_per_row = RenderDevice::align_copy_bytes_per_row(
            (src_image.texture_descriptor.size.width as usize / block_dimensions.0 as usize)
                * block_size as usize,
        );

        encoder.copy_texture_to_buffer(
            src_image.texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &copier.buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(
                        std::num::NonZero::<u32>::new(padded_bytes_per_row as u32)
                            .unwrap()
                            .into(),
                    ),
                    rows_per_image: None,
                },
            },
            src_image.texture_descriptor.size,
        );

        render_queue.submit(std::iter::once(encoder.finish()));
    }
}

fn receive_image_from_buffer(
    copiers: Res<ImageCopiers>,
    render_device: Res<RenderDevice>,
    sender: Res<RenderWorldSender>,
) {
    for copier in copiers.iter() {
        if !copier.enabled.load(Ordering::Relaxed) {
            continue;
        }
        let buffer_slice = copier.buffer.slice(..);
        let (s, r) = crossbeam_channel::bounded(1);
        buffer_slice.map_async(MapMode::Read, move |result| match result {
            Ok(()) => s.send(()).expect("failed to send map update"),
            Err(err) => panic!("failed to map readback buffer: {err}"),
        });
        render_device
            .poll(PollType::wait_indefinitely())
            .expect("failed to poll device for map async");
        r.recv().expect("failed to receive the map_async message");
        let _ = sender.send(buffer_slice.get_mapped_range().to_vec());
        // Unmap so the next frame can copy into the staging buffer.
        copier.buffer.unmap();
    }
}

#[derive(Resource, Deref)]
struct RenderWorldSender(crossbeam_channel::Sender<Vec<u8>>);
