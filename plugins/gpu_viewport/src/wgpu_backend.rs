use std::{collections::HashMap, sync::Arc};

use gpui::{Context, ExternalTextureId, Task, Window};
use gpui_renderer_wgpu::{ExternalTextureRegistration, WgpuTextureHost, wgpu};
use util::ResultExt as _;

use crate::{DeviceSize, Frame, MeshData, MeshHandle, Scene, Viewport};

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Meshes whose GPU copy is larger than this are uploaded on a background
/// thread, so that the frame that adds them doesn't stall.
const BACKGROUND_UPLOAD_BYTES: u64 = 16 * 1024 * 1024;

/// Renders a viewport on the window's wgpu device.
#[derive(Default)]
pub(crate) struct Backend {
    /// Resources on the current device; `None` before the first paint.
    gpu: Option<Gpu>,
    submissions: u64,
}

/// Everything that lives on one GPU device, so that dropping it after the
/// device is lost releases all of it.
struct Gpu {
    renderer: Renderer,
    registration: Option<ExternalTextureRegistration>,
    uploads: HashMap<MeshHandle, PendingUpload>,
}

struct PendingUpload {
    revision: u64,
    _task: Task<()>,
}

impl Backend {
    pub(crate) fn supports(window: &Window) -> bool {
        with_host(window, |_| ()).is_some()
    }

    pub(crate) fn submissions(&self) -> u64 {
        self.submissions
    }

    pub(crate) fn paint(
        viewport: &mut Viewport,
        frame: Frame,
        window: &mut Window,
        cx: &mut Context<Viewport>,
    ) -> Option<ExternalTextureId> {
        with_host(window, |host| {
            let backend = &mut viewport.backend;
            if backend
                .gpu
                .as_ref()
                .is_none_or(|gpu| gpu.renderer.device_generation != host.device_generation())
            {
                backend.gpu = Some(Gpu {
                    renderer: Renderer::new(host),
                    registration: None,
                    uploads: HashMap::new(),
                });
            }
            let gpu = backend.gpu.as_mut()?;
            gpu.sync(&mut viewport.scene, cx);
            let texture = gpu.present(host, frame, &viewport.scene, &mut backend.submissions);
            texture.log_err()
        })
        .flatten()
    }

    fn finish_upload(&mut self, scene: &mut Scene, handle: MeshHandle, geometry: GpuGeometry) {
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        if gpu
            .uploads
            .get(&handle)
            .is_none_or(|upload| upload.revision != geometry.revision)
        {
            return;
        }
        gpu.uploads.remove(&handle);
        scene.uploaded(handle, geometry.revision);
        gpu.renderer.insert_geometry(handle, geometry);
    }
}

fn with_host<R>(window: &Window, use_host: impl FnOnce(&WgpuTextureHost) -> R) -> Option<R> {
    let host = window.external_texture_host()?;
    let host = host.as_any().downcast_ref::<WgpuTextureHost>()?;
    host.supported_formats()
        .contains(&COLOR_FORMAT)
        .then(|| use_host(host))
}

impl Gpu {
    /// Brings the GPU's meshes in line with `scene`: drops removed meshes,
    /// uploads small changed ones now and starts background uploads of large
    /// ones, which keep the previous geometry on screen until they land.
    fn sync(&mut self, scene: &mut Scene, cx: &mut Context<Viewport>) {
        self.uploads.retain(|handle, upload| {
            scene
                .mesh(*handle)
                .is_some_and(|mesh| mesh.geometry.revision == upload.revision)
        });
        self.renderer
            .meshes
            .retain(|handle, _| scene.contains(*handle));

        let mut uploaded = Vec::new();
        for (handle, mesh) in scene.meshes() {
            let revision = mesh.geometry.revision;
            let current = self
                .renderer
                .meshes
                .get(&handle)
                .is_some_and(|gpu_mesh| gpu_mesh.geometry.revision == revision);
            let Some(data) = &mesh.geometry.data else {
                continue;
            };
            if current || self.uploads.contains_key(&handle) {
                continue;
            }
            if data.gpu_size() > BACKGROUND_UPLOAD_BYTES {
                let task = upload_in_background(
                    self.renderer.device.clone(),
                    handle,
                    revision,
                    data.clone(),
                    cx,
                );
                self.uploads.insert(
                    handle,
                    PendingUpload {
                        revision,
                        _task: task,
                    },
                );
            } else if let Some(geometry) =
                GpuGeometry::upload(&self.renderer.device, data, revision).log_err()
            {
                self.renderer.insert_geometry(handle, geometry);
                uploaded.push((handle, revision));
            }
        }
        for (handle, revision) in uploaded {
            scene.uploaded(handle, revision);
        }
    }

    /// Renders the frame if anything in it changed, and returns the texture
    /// to paint.
    fn present(
        &mut self,
        host: &WgpuTextureHost,
        frame: Frame,
        scene: &Scene,
        submissions: &mut u64,
    ) -> anyhow::Result<ExternalTextureId> {
        if let Some(texture) = self.renderer.resize(frame.size) {
            match &self.registration {
                Some(registration) => registration.replace(texture)?,
                None => self.registration = Some(host.register(texture)?),
            }
        }
        let key = FrameKey {
            frame,
            scene_revision: scene.revision(),
            geometry_revision: self.renderer.geometry_revision,
        };
        if self.renderer.last_frame != Some(key) {
            self.renderer.render(frame, scene);
            self.renderer.last_frame = Some(key);
            *submissions += 1;
        }
        self.registration
            .as_ref()
            .map(ExternalTextureRegistration::id)
            .ok_or_else(|| anyhow::anyhow!("the viewport's texture isn't registered"))
    }
}

fn upload_in_background(
    device: wgpu::Device,
    handle: MeshHandle,
    revision: u64,
    data: Arc<MeshData>,
    cx: &mut Context<Viewport>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let geometry = cx
            .background_executor()
            .spawn(async move { GpuGeometry::upload(&device, &data, revision) })
            .await;
        let Some(geometry) = geometry.log_err() else {
            return;
        };
        this.update(cx, |viewport, cx| {
            viewport
                .backend
                .finish_upload(&mut viewport.scene, handle, geometry);
            cx.notify();
        })
        .log_err();
    })
}

/// Everything a rendered image depends on. The viewport renders only when
/// this changes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameKey {
    frame: Frame,
    scene_revision: u64,
    /// Changes when a background upload lands.
    geometry_revision: u64,
}

struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    device_generation: u64,
    plain_pipeline: wgpu::RenderPipeline,
    colored_pipeline: wgpu::RenderPipeline,
    instance_layout: wgpu::BindGroupLayout,
    camera_uniforms: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    meshes: HashMap<MeshHandle, GpuMesh>,
    geometry_revision: u64,
    targets: Option<Targets>,
    last_frame: Option<FrameKey>,
}

struct Targets {
    size: DeviceSize,
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
}

struct GpuMesh {
    geometry: GpuGeometry,
    instance_uniforms: wgpu::Buffer,
    instance_bind_group: wgpu::BindGroup,
}

struct GpuGeometry {
    revision: u64,
    positions: wgpu::Buffer,
    colors: Option<wgpu::Buffer>,
    indices: wgpu::Buffer,
    index_count: u32,
}

/// A 4x4 matrix and a vector, as both uniform blocks lay them out.
const UNIFORMS_SIZE: u64 = 20 * 4;

impl GpuGeometry {
    /// Copies `data` into new buffers. Safe to call on any thread.
    fn upload(
        device: &wgpu::Device,
        data: &MeshData,
        revision: u64,
    ) -> Result<Self, wgpu::MapRangeError> {
        let vertex = wgpu::BufferUsages::VERTEX;
        Ok(Self {
            revision,
            positions: buffer(
                device,
                "viewport_positions",
                bytemuck::cast_slice(&data.positions),
                vertex,
            )?,
            colors: data
                .colors
                .as_ref()
                .map(|colors| {
                    buffer(
                        device,
                        "viewport_colors",
                        bytemuck::cast_slice(colors),
                        vertex,
                    )
                })
                .transpose()?,
            indices: buffer(
                device,
                "viewport_indices",
                bytemuck::cast_slice(&data.indices),
                wgpu::BufferUsages::INDEX,
            )?,
            index_count: data.indices.len() as u32,
        })
    }
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    contents: &[u8],
    usage: wgpu::BufferUsages,
) -> Result<wgpu::Buffer, wgpu::MapRangeError> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (contents.len() as u64).max(wgpu::COPY_BUFFER_ALIGNMENT),
        usage,
        mapped_at_creation: true,
    });
    if !contents.is_empty() {
        buffer
            .get_mapped_range_mut(..contents.len() as u64)?
            .copy_from_slice(contents);
    }
    buffer.unmap();
    Ok(buffer)
}

impl Renderer {
    fn new(host: &WgpuTextureHost) -> Self {
        Self::on_device(
            (**host.device()).clone(),
            (**host.queue()).clone(),
            host.device_generation(),
        )
    }

    fn on_device(device: wgpu::Device, queue: wgpu::Queue, device_generation: u64) -> Self {
        let uniforms_layout = |label| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(UNIFORMS_SIZE),
                    },
                    count: None,
                }],
            })
        };
        let camera_layout = uniforms_layout("viewport_camera_layout");
        let instance_layout = uniforms_layout("viewport_instance_layout");
        let camera_uniforms = uniforms_buffer(&device, "viewport_camera");
        let camera_bind_group =
            uniforms_bind_group(&device, &camera_layout, &camera_uniforms, "viewport_camera");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport"),
            bind_group_layouts: &[Some(&camera_layout), Some(&instance_layout)],
            immediate_size: 0,
        });
        let positions = wgpu::VertexBufferLayout {
            array_stride: size_of::<[f32; 3]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3],
        };
        let colors = wgpu::VertexBufferLayout {
            array_stride: size_of::<[f32; 4]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![1 => Float32x4],
        };
        let pipeline = |entry_point, buffers: &[Option<wgpu::VertexBufferLayout>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry_point),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    buffers,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let plain_pipeline = pipeline("vs_plain", &[Some(positions.clone())]);
        let colored_pipeline = pipeline("vs_colored", &[Some(positions), Some(colors)]);
        Self {
            device,
            queue,
            device_generation,
            plain_pipeline,
            colored_pipeline,
            instance_layout,
            camera_uniforms,
            camera_bind_group,
            meshes: HashMap::new(),
            geometry_revision: 0,
            targets: None,
            last_frame: None,
        }
    }

    fn insert_geometry(&mut self, handle: MeshHandle, geometry: GpuGeometry) {
        self.geometry_revision += 1;
        if let Some(mesh) = self.meshes.get_mut(&handle) {
            mesh.geometry = geometry;
            return;
        }
        let instance_uniforms = uniforms_buffer(&self.device, "viewport_instance");
        let instance_bind_group = uniforms_bind_group(
            &self.device,
            &self.instance_layout,
            &instance_uniforms,
            "viewport_instance",
        );
        self.meshes.insert(
            handle,
            GpuMesh {
                geometry,
                instance_uniforms,
                instance_bind_group,
            },
        );
    }

    /// Makes the render targets `size`, and returns the new colour texture
    /// when it had to create one.
    fn resize(&mut self, size: DeviceSize) -> Option<&wgpu::Texture> {
        if self
            .targets
            .as_ref()
            .is_some_and(|targets| targets.size == size)
        {
            return None;
        }
        let texture = |label, format, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.width,
                    height: size.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let color = texture(
            "viewport_color",
            COLOR_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = texture(
            "viewport_depth",
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let targets = self.targets.insert(Targets {
            size,
            color_view: color.create_view(&wgpu::TextureViewDescriptor::default()),
            color,
            depth_view: depth.create_view(&wgpu::TextureViewDescriptor::default()),
        });
        Some(&targets.color)
    }

    fn render(&mut self, frame: Frame, scene: &Scene) {
        let Some(targets) = &self.targets else {
            return;
        };
        let camera = frame.camera;
        let eye = camera.eye();
        let mut camera_uniforms = camera
            .clip_from_world(frame.size.aspect())
            .to_cols_array()
            .to_vec();
        camera_uniforms.extend([eye.x, eye.y, eye.z, 1.]);
        self.queue.write_buffer(
            &self.camera_uniforms,
            0,
            bytemuck::cast_slice(&camera_uniforms),
        );

        let visible: Vec<&GpuMesh> = scene
            .meshes()
            .filter(|(_, mesh)| mesh.instance.visible)
            .filter_map(|(handle, mesh)| {
                let gpu_mesh = self.meshes.get(&handle)?;
                let mut uniforms = mesh.instance.transform.to_cols_array().to_vec();
                uniforms.extend(mesh.instance.color);
                self.queue.write_buffer(
                    &gpu_mesh.instance_uniforms,
                    0,
                    bytemuck::cast_slice(&uniforms),
                );
                Some(gpu_mesh)
            })
            .collect();

        let [red, green, blue, alpha] = frame.background.map(f64::from);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("viewport"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: red,
                            g: green,
                            b: blue,
                            a: alpha,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, &self.camera_bind_group, &[]);
            for mesh in visible {
                let geometry = &mesh.geometry;
                if geometry.index_count == 0 {
                    continue;
                }
                match &geometry.colors {
                    Some(colors) => {
                        pass.set_pipeline(&self.colored_pipeline);
                        pass.set_vertex_buffer(1, colors.slice(..));
                    }
                    None => pass.set_pipeline(&self.plain_pipeline),
                }
                pass.set_bind_group(1, &mesh.instance_bind_group, &[]);
                pass.set_vertex_buffer(0, geometry.positions.slice(..));
                pass.set_index_buffer(geometry.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..geometry.index_count, 0, 0..1);
            }
        }
        if self.queue.submit([encoder.finish()]).is_none() {
            log::error!("the viewport's GPU work didn't start");
        }
    }
}

fn uniforms_buffer(device: &wgpu::Device, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: UNIFORMS_SIZE,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn uniforms_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}

/// Flat shading from screen-space derivatives, lit from the eye, so that
/// meshes need no normals. ZSCAD-022 replaces it with the real shading modes.
const SHADER: &str = r#"
struct Camera {
    clip_from_world: mat4x4<f32>,
    eye: vec4<f32>,
}

struct Instance {
    world_from_model: mat4x4<f32>,
    color: vec4<f32>,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var<uniform> instance: Instance;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) color: vec4<f32>,
}

fn transform(position: vec3<f32>, color: vec4<f32>) -> VertexOutput {
    let world = instance.world_from_model * vec4<f32>(position, 1.0);
    var out: VertexOutput;
    out.position = camera.clip_from_world * world;
    out.world = world.xyz / world.w;
    out.color = color;
    return out;
}

@vertex
fn vs_plain(@location(0) position: vec3<f32>) -> VertexOutput {
    return transform(position, instance.color);
}

@vertex
fn vs_colored(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> VertexOutput {
    return transform(position, instance.color * color);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let normal = normalize(cross(dpdx(in.world), dpdy(in.world)));
    let to_eye = normalize(camera.eye.xyz - in.world);
    let light = 0.35 + 0.65 * abs(dot(normal, to_eye));
    return vec4<f32>(in.color.rgb * light * in.color.a, in.color.a);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Instance, tests::init_test, viewport};
    use glam::Vec3;
    use gpui::{Entity, ExternalTextureHost, Render, TestAppContext, VisualTestContext, px, size};
    use gpui_renderer_wgpu::WgpuHeadlessRenderer;
    use ui::prelude::*;

    const RED: [f32; 4] = [1., 0., 0., 1.];

    /// The shared headless device's host, or `None` (and a note) on machines
    /// without a GPU, where the GPU tests skip.
    fn headless_host() -> Option<Arc<WgpuTextureHost>> {
        match WgpuHeadlessRenderer::new() {
            Ok(renderer) => Some(renderer.external_texture_host().clone()),
            Err(error) => {
                eprintln!("skipping a GPU test, no GPU: {error:#}");
                None
            }
        }
    }

    /// Fails the test if `run` raises a wgpu validation error.
    fn validated<R>(device: &wgpu::Device, run: impl FnOnce() -> R) -> R {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = run();
        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("wgpu validation error: {error}");
        }
        result
    }

    /// A triangle in the XZ plane that covers the centre of the view of
    /// [`facing_triangle`], but not its corners.
    fn triangle(color: [f32; 4]) -> (MeshData, Instance) {
        let mesh = MeshData {
            positions: vec![[-1., 0., -1.], [1., 0., -1.], [0., 0., 1.]],
            indices: vec![0, 1, 2],
            ..MeshData::default()
        };
        let instance = Instance {
            color,
            ..Instance::default()
        };
        (mesh, instance)
    }

    /// Looks along +Y at the origin, so the eye faces [`triangle`] head on.
    fn facing_triangle() -> Camera {
        Camera {
            target: Vec3::ZERO,
            distance: 5.,
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: 0.,
            ..Camera::default()
        }
    }

    fn scene_with(meshes: impl IntoIterator<Item = (MeshData, Instance)>) -> Scene {
        let mut scene = Scene::new();
        for (mesh, instance) in meshes {
            let handle = scene.insert_mesh(mesh).unwrap();
            scene.set_instance(handle, instance).unwrap();
        }
        scene
    }

    fn assert_close(actual: [u8; 4], expected: [u8; 4]) {
        let close = actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| actual.abs_diff(expected) <= 2);
        assert!(close, "pixel {actual:?}, expected {expected:?}");
    }

    impl Renderer {
        fn read_pixel(&self, x: u32, y: u32) -> [u8; 4] {
            let targets = self.targets.as_ref().expect("the renderer has targets");
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("viewport_test_readback"),
                size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &targets.color,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                        rows_per_image: Some(1),
                    },
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            let submission = self.queue.submit([encoder.finish()]);
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, |result| result.unwrap());
            self.device
                .poll(wgpu::PollType::Wait {
                    submission_index: submission,
                    timeout: Some(std::time::Duration::from_secs(30)),
                })
                .unwrap();
            let pixel = buffer.get_mapped_range(..4).unwrap();
            [pixel[0], pixel[1], pixel[2], pixel[3]]
        }

        fn centre_pixel(&self) -> [u8; 4] {
            let size = self.targets.as_ref().expect("rendered").size;
            self.read_pixel(size.width / 2, size.height / 2)
        }
    }

    #[test]
    fn renders_a_known_triangle_over_the_background() {
        let Some(host) = headless_host() else {
            return;
        };
        let device = (**host.device()).clone();
        let scene = scene_with([triangle(RED)]);
        let frame = Frame {
            size: DeviceSize {
                width: 64,
                height: 48,
            },
            background: [0.2, 0.4, 0.6, 1.],
            camera: facing_triangle(),
        };

        let (centre, corner) = validated(&device, || {
            let mut renderer = Renderer::new(&host);
            for (handle, mesh) in scene.meshes() {
                let data = mesh.geometry.data.as_ref().unwrap();
                let geometry = GpuGeometry::upload(&device, data, mesh.geometry.revision).unwrap();
                renderer.insert_geometry(handle, geometry);
            }
            renderer.resize(frame.size);
            renderer.render(frame, &scene);
            (renderer.centre_pixel(), renderer.read_pixel(0, 0))
        });

        assert_close(centre, [255, 0, 0, 255]);
        // The background's linear 0.2, 0.4 and 0.6, sRGB-encoded.
        assert_close(corner, [124, 170, 203, 255]);
    }

    struct TestView {
        viewport: Entity<Viewport>,
        renders: usize,
    }

    impl Render for TestView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders += 1;
            div()
                .size_full()
                .child(viewport(self.viewport.clone()).size_full())
        }
    }

    struct Fixture {
        host: Arc<WgpuTextureHost>,
        viewport: Entity<Viewport>,
        view: Entity<TestView>,
    }

    impl Fixture {
        /// A window with the headless GPU's host, showing `scene` from
        /// [`facing_triangle`], or `None` without a GPU.
        fn new(scene: Scene, cx: &mut TestAppContext) -> Option<(Self, &mut VisualTestContext)> {
            let host = headless_host()?;
            init_test(cx);
            let viewport = cx.new(|_| Viewport::new(scene, facing_triangle()));
            let (view, cx) = cx.add_window_view(|_, _| TestView {
                viewport: viewport.clone(),
                renders: 0,
            });
            cx.set_external_texture_host(Some(host.clone() as Arc<dyn ExternalTextureHost>));
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            Some((
                Self {
                    host,
                    viewport,
                    view,
                },
                cx,
            ))
        }

        fn device(&self) -> wgpu::Device {
            (**self.host.device()).clone()
        }

        fn submissions(&self, cx: &mut VisualTestContext) -> u64 {
            self.viewport
                .read_with(cx, |viewport, _| viewport.gpu_submissions())
        }

        fn renders(&self, cx: &mut VisualTestContext) -> usize {
            self.view.read_with(cx, |view, _| view.renders)
        }

        fn with_renderer<R>(
            &self,
            cx: &mut VisualTestContext,
            read: impl FnOnce(&Renderer) -> R,
        ) -> R {
            self.viewport.read_with(cx, |viewport, _| {
                read(&viewport.backend.gpu.as_ref().expect("painted").renderer)
            })
        }

        fn redraw(&self, cx: &mut VisualTestContext) {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn an_idle_viewport_submits_nothing_however_often_the_window_redraws(cx: &mut TestAppContext) {
        let Some((fixture, cx)) = Fixture::new(scene_with([triangle(RED)]), cx) else {
            return;
        };
        validated(&fixture.device(), || {
            assert_eq!(fixture.submissions(cx), 1);
            let renders = fixture.renders(cx);

            for _ in 0..3 {
                fixture.redraw(cx);
            }

            assert!(fixture.renders(cx) > renders, "the window redrew");
            assert_eq!(fixture.submissions(cx), 1);
            assert_close(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [255, 0, 0, 255],
            );
        });
    }

    #[gpui::test]
    fn changes_that_show_render_again_and_others_do_not(cx: &mut TestAppContext) {
        let Some((fixture, cx)) = Fixture::new(scene_with([triangle(RED)]), cx) else {
            return;
        };
        validated(&fixture.device(), || {
            let viewport = fixture.viewport.clone();
            let mut expected = 1;
            let mut check = |cx: &mut VisualTestContext, change: &str, renders_again: bool| {
                cx.run_until_parked();
                expected += u64::from(renders_again);
                assert_eq!(fixture.submissions(cx), expected, "{change}");
            };

            viewport.update(cx, |viewport, cx| {
                viewport.set_camera(facing_triangle(), cx)
            });
            check(cx, "same camera", false);

            let moved = Camera {
                distance: 6.,
                ..facing_triangle()
            };
            viewport.update(cx, |viewport, cx| viewport.set_camera(moved, cx));
            check(cx, "camera moved", true);

            viewport.update(cx, |viewport, cx| {
                viewport.update_scene(cx, |scene| {
                    let (mesh, instance) = triangle([0., 1., 0., 1.]);
                    let handle = scene.insert_mesh(mesh).unwrap();
                    scene
                        .set_instance(
                            handle,
                            Instance {
                                transform: glam::Mat4::from_translation(Vec3::new(0., -1., 0.)),
                                ..instance
                            },
                        )
                        .unwrap();
                })
            });
            check(cx, "mesh added", true);
            assert_close(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [0, 255, 0, 255],
            );

            viewport.update(cx, |viewport, cx| viewport.update_scene(cx, |_| ()));
            check(cx, "scene untouched", false);

            cx.simulate_resize(size(px(300.), px(200.)));
            check(cx, "resized", true);
            let target_size = fixture.with_renderer(cx, |renderer| {
                renderer.targets.as_ref().map(|targets| targets.size)
            });
            let scale_factor = cx.update(|window, _| window.scale_factor());
            assert_eq!(
                target_size,
                DeviceSize::of(size(px(300.), px(200.)), scale_factor),
                "the texture matches the new size in the frame that resized"
            );
        });
    }

    #[gpui::test]
    fn large_meshes_upload_in_the_background_while_the_old_geometry_shows(cx: &mut TestAppContext) {
        let Some((fixture, cx)) = Fixture::new(scene_with([triangle([1.; 4])]), cx) else {
            return;
        };
        validated(&fixture.device(), || {
            let (mut large, _) = triangle(RED);
            let vertex_count = BACKGROUND_UPLOAD_BYTES as usize / size_of::<[f32; 3]>() + 1;
            large.positions.resize(vertex_count, [0., 0., 0.]);
            large.colors = Some(vec![[0., 0., 1., 1.]; vertex_count]);
            assert!(large.gpu_size() > BACKGROUND_UPLOAD_BYTES);

            let handle = fixture.viewport.update(cx, |viewport, cx| {
                let handle = viewport.scene.meshes().next().unwrap().0;
                viewport.scene.update_mesh(handle, large).unwrap();
                let gpu = viewport.backend.gpu.as_mut().unwrap();
                gpu.sync(&mut viewport.scene, cx);
                assert!(gpu.uploads.contains_key(&handle), "the upload is pending");
                handle
            });
            fixture.redraw(cx);

            let (pending, revision) = fixture.viewport.read_with(cx, |viewport, _| {
                let gpu = viewport.backend.gpu.as_ref().unwrap();
                (
                    gpu.uploads.contains_key(&handle),
                    gpu.renderer.meshes[&handle].geometry.revision,
                )
            });
            let scene_revision = fixture.viewport.read_with(cx, |viewport, _| {
                viewport.scene.mesh(handle).unwrap().geometry.revision
            });
            assert!(!pending);
            assert_eq!(revision, scene_revision);
            assert_close(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [0, 0, 255, 255],
            );
        });
    }

    #[gpui::test]
    fn stale_background_uploads_are_dropped(cx: &mut TestAppContext) {
        let Some((fixture, cx)) = Fixture::new(scene_with([triangle(RED)]), cx) else {
            return;
        };
        validated(&fixture.device(), || {
            let (mut large, _) = triangle(RED);
            large.positions.resize(
                BACKGROUND_UPLOAD_BYTES as usize / size_of::<[f32; 3]>() + 1,
                [0., 0., 0.],
            );
            fixture.viewport.update(cx, |viewport, cx| {
                let handle = viewport.scene.meshes().next().unwrap().0;
                viewport.scene.update_mesh(handle, large).unwrap();
                viewport
                    .backend
                    .gpu
                    .as_mut()
                    .unwrap()
                    .sync(&mut viewport.scene, cx);
                viewport.update_scene(cx, |scene| scene.remove_mesh(handle));
            });
            fixture.redraw(cx);

            fixture.viewport.read_with(cx, |viewport, _| {
                let gpu = viewport.backend.gpu.as_ref().unwrap();
                assert!(gpu.uploads.is_empty());
                assert!(gpu.renderer.meshes.is_empty());
            });
            assert_close(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                fixture.with_renderer(cx, |renderer| renderer.read_pixel(0, 0)),
            );
        });
    }

    /// GPUI hands out a new host after the device is lost. The shared headless
    /// device can't be lost on demand, so the viewport is made to believe its
    /// resources are from an older device.
    fn lose_device(fixture: &Fixture, cx: &mut VisualTestContext) {
        fixture.viewport.update(cx, |viewport, _| {
            viewport
                .backend
                .gpu
                .as_mut()
                .unwrap()
                .renderer
                .device_generation = 0;
        });
        fixture.redraw(cx);
    }

    #[gpui::test]
    fn after_a_device_change_the_retained_scene_shows_again(cx: &mut TestAppContext) {
        let Some((fixture, cx)) = Fixture::new(scene_with([triangle(RED)]), cx) else {
            return;
        };
        validated(&fixture.device(), || {
            lose_device(&fixture, cx);

            assert_eq!(fixture.submissions(cx), 2);
            assert_eq!(
                fixture.with_renderer(cx, |renderer| renderer.device_generation),
                fixture.host.device_generation()
            );
            assert_close(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [255, 0, 0, 255],
            );
        });
    }

    #[gpui::test]
    fn without_retained_data_a_device_change_empties_the_viewport(cx: &mut TestAppContext) {
        let mut scene = Scene::new();
        scene.set_retain_mesh_data(false);
        let (mesh, instance) = triangle(RED);
        let handle = scene.insert_mesh(mesh).unwrap();
        scene.set_instance(handle, instance).unwrap();
        let Some((fixture, cx)) = Fixture::new(scene, cx) else {
            return;
        };
        validated(&fixture.device(), || {
            let data_dropped = fixture.viewport.read_with(cx, |viewport, _| {
                viewport.scene.mesh(handle).unwrap().geometry.data.is_none()
            });
            assert!(data_dropped, "the scene drops data the GPU has");

            lose_device(&fixture, cx);

            assert_close(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                fixture.with_renderer(cx, |renderer| renderer.read_pixel(0, 0)),
            );
        });
    }
}
