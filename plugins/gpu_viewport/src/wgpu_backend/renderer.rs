use std::collections::HashMap;

use glam::{Mat4, Vec3};
use gpui_renderer_wgpu::{WgpuTextureHost, wgpu};

use super::FrameKey;
use crate::{
    DeviceSize, Frame, MeshData, MeshHandle, Scene, Shading, camera::Frustum,
    feature_edges::FeatureEdges,
};

pub(super) const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const ACCUMULATION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const REVEALAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// Every format the viewport renders into, all multisampled or none.
const TARGET_FORMATS: [wgpu::TextureFormat; 4] = [
    COLOR_FORMAT,
    DEPTH_FORMAT,
    ACCUMULATION_FORMAT,
    REVEALAGE_FORMAT,
];
const MULTISAMPLED: u32 = 4;
/// How opaque surfaces are in [`Shading::XRay`].
const XRAY_OPACITY: f32 = 0.3;
/// Feature edges and wireframe lines, in logical pixels.
const LINE_WIDTH: f32 = 1.25;
/// Studio lights, as unnormalized directions in view space (x right, y up,
/// z towards the viewer): a key light from the upper left, a fill from the
/// right. They move with the camera, so that the model is always well lit.
const KEY_LIGHT: Vec3 = Vec3::new(-0.45, 0.55, 0.7);
const FILL_LIGHT: Vec3 = Vec3::new(0.65, -0.1, 0.75);

const FRAME_UNIFORMS_SIZE: u64 = 192;
const INSTANCE_UNIFORMS_SIZE: u64 = 160;
/// The mesh's positions, indices and colours, read by wireframes and edges.
const PULLED_BUFFERS: u32 = 3;

pub(super) struct Renderer {
    pub(super) device: wgpu::Device,
    queue: wgpu::Queue,
    pub(super) device_generation: u64,
    sample_count: u32,
    pipelines: Pipelines,
    layouts: Layouts,
    frame_uniforms: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    /// Bound in place of the colours of meshes that have none.
    no_colors: wgpu::Buffer,
    pub(super) meshes: HashMap<MeshHandle, GpuMesh>,
    /// Changes whenever a mesh's geometry changes on the GPU.
    pub(super) geometry_revision: u64,
    pub(super) targets: Option<Targets>,
    pub(super) last_frame: Option<FrameKey>,
}

struct Layouts {
    instance: wgpu::BindGroupLayout,
    pulled: wgpu::BindGroupLayout,
    composite: wgpu::BindGroupLayout,
}

struct Pipelines {
    /// Indexed by [`GpuGeometry::vertex_layout`].
    solid: [wgpu::RenderPipeline; 4],
    transparent: [wgpu::RenderPipeline; 4],
    /// `None` where vertex shaders can't read storage buffers.
    wire: Option<wgpu::RenderPipeline>,
    edges: Option<wgpu::RenderPipeline>,
    composite: wgpu::RenderPipeline,
}

pub(super) struct Targets {
    pub(super) size: DeviceSize,
    /// The registered texture: single-sampled, resolved into.
    pub(super) color: wgpu::Texture,
    color_view: wgpu::TextureView,
    multisampled_color: Option<wgpu::TextureView>,
    depth: wgpu::TextureView,
    /// Made the first time a frame has see-through surfaces.
    transparency: Option<TransparencyTargets>,
}

struct TransparencyTargets {
    accumulation: wgpu::TextureView,
    revealage: wgpu::TextureView,
    /// What the multisampled targets resolve into, for the composite to read.
    resolved: Option<[wgpu::TextureView; 2]>,
    composite_bind_group: wgpu::BindGroup,
}

pub(super) struct GpuMesh {
    pub(super) geometry: GpuGeometry,
    instance_uniforms: wgpu::Buffer,
    instance_bind_group: wgpu::BindGroup,
    /// `None` when the mesh is too large to read as storage buffers, or the
    /// device can't; wireframe and edges then fall back to solid shading.
    pulled: Option<wgpu::BindGroup>,
}

pub(super) struct GpuGeometry {
    pub(super) revision: u64,
    positions: wgpu::Buffer,
    normals: Option<wgpu::Buffer>,
    colors: Option<wgpu::Buffer>,
    indices: wgpu::Buffer,
    index_count: u32,
    /// Some vertex colour is see-through.
    translucent: bool,
    edges: wgpu::Buffer,
    feature_edges: FeatureEdges,
}

impl GpuGeometry {
    /// Copies `data` into new buffers, with its feature edges. Safe to call
    /// on any thread.
    pub(super) fn upload(
        device: &wgpu::Device,
        data: &MeshData,
        revision: u64,
    ) -> Result<Self, wgpu::MapRangeError> {
        use wgpu::BufferUsages as Usage;
        let feature_edges = match &data.feature_edges {
            Some(edges) => FeatureEdges::given(edges),
            None => FeatureEdges::of_mesh(&data.positions, &data.indices),
        };
        let optional = |label, contents: Option<&[u8]>, usage| {
            contents
                .map(|contents| buffer(device, label, contents, usage))
                .transpose()
        };
        Ok(Self {
            revision,
            positions: buffer(
                device,
                "viewport_positions",
                bytemuck::cast_slice(&data.positions),
                Usage::VERTEX | Usage::STORAGE,
            )?,
            normals: optional(
                "viewport_normals",
                data.normals.as_deref().map(bytemuck::cast_slice),
                Usage::VERTEX,
            )?,
            colors: optional(
                "viewport_colors",
                data.colors.as_deref().map(bytemuck::cast_slice),
                Usage::VERTEX | Usage::STORAGE,
            )?,
            indices: buffer(
                device,
                "viewport_indices",
                bytemuck::cast_slice(&data.indices),
                Usage::INDEX | Usage::STORAGE,
            )?,
            index_count: data.indices.len() as u32,
            translucent: data.colors.iter().flatten().any(|[.., alpha]| *alpha < 1.),
            edges: buffer(
                device,
                "viewport_edges",
                bytemuck::cast_slice(&feature_edges.edges),
                Usage::VERTEX,
            )?,
            feature_edges,
        })
    }

    /// Which vertex buffers the mesh has: bit 0 colours, bit 1 normals.
    fn vertex_layout(&self) -> usize {
        usize::from(self.colors.is_some()) | usize::from(self.normals.is_some()) << 1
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

/// Which pass draws a mesh, and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Solid,
    SolidWithEdges,
    Wire,
    Transparent,
}

impl Route {
    /// `pulled`: the mesh's buffers can be read as storage buffers, which
    /// wireframes and edges need.
    fn of(shading: Shading, translucent: bool, pulled: bool) -> Self {
        match shading {
            Shading::XRay => Self::Transparent,
            Shading::Wireframe if pulled => Self::Wire,
            _ if translucent => Self::Transparent,
            Shading::SolidWithEdges if pulled => Self::SolidWithEdges,
            _ => Self::Solid,
        }
    }
}

/// The colour a mesh's vertex colours are multiplied with.
fn base_color(
    instance_color: Option<[f32; 4]>,
    has_vertex_colors: bool,
    model_color: [f32; 4],
) -> [f32; 4] {
    match instance_color {
        Some(color) => color,
        None if has_vertex_colors => [1.; 4],
        None => model_color,
    }
}

/// The 4-byte words of a uniform block, in WGSL's layout.
#[derive(Default)]
struct Uniforms(Vec<u32>);

impl Uniforms {
    fn floats(mut self, values: impl IntoIterator<Item = f32>) -> Self {
        self.0.extend(values.into_iter().map(f32::to_bits));
        self
    }

    fn integers(mut self, values: impl IntoIterator<Item = u32>) -> Self {
        self.0.extend(values);
        self
    }

    fn bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.0)
    }
}

fn frame_uniforms(frame: &Frame, sample_count: u32) -> Uniforms {
    let camera = frame.camera;
    let eye = camera.eye();
    let world_from_view = Mat4::look_at_rh(eye, camera.target, Vec3::Z).inverse();
    let towards_eye = (eye - camera.target).normalize_or(Vec3::Z);
    let light = |view_direction: Vec3| {
        let world = world_from_view
            .transform_vector3(view_direction)
            .normalize_or_zero();
        // Looking straight along Z leaves the view without a sideways axis.
        let world = if world == Vec3::ZERO {
            towards_eye
        } else {
            world
        };
        world.extend(0.).to_array()
    };
    let palette = frame.palette;
    let shading = frame.appearance.shading;
    let pixel_size = 2. * (camera.vertical_fov / 2.).tan() / frame.size.height as f32;
    Uniforms::default()
        .floats(camera.clip_from_world(frame.size.aspect()).to_cols_array())
        .floats(eye.extend(1. / camera.distance).to_array())
        .floats(light(KEY_LIGHT))
        .floats(light(FILL_LIGHT))
        .floats(palette.back_face)
        .floats(palette.edge)
        .floats([
            frame.size.width as f32,
            frame.size.height as f32,
            LINE_WIDTH * frame.scale_factor / 2.,
            pixel_size,
        ])
        .floats([
            if shading == Shading::XRay {
                XRAY_OPACITY
            } else {
                1.
            },
            0.,
            0.,
            0.,
        ])
        .integers([
            u32::from(frame.appearance.show_back_faces && shading != Shading::XRay),
            sample_count,
            0,
            0,
        ])
}

fn instance_uniforms(world_from_model: Mat4, color: [f32; 4], has_colors: bool) -> Uniforms {
    let normal_from_model = world_from_model.inverse().transpose();
    let normal_from_model = if normal_from_model.is_finite() {
        normal_from_model
    } else {
        world_from_model
    };
    Uniforms::default()
        .floats(world_from_model.to_cols_array())
        .floats(normal_from_model.to_cols_array())
        .floats(color)
        .integers([u32::from(has_colors), 0, 0, 0])
}

/// 4× when every target format allows it on every device, 1× otherwise.
fn sample_count(features: wgpu::Features) -> u32 {
    let multisampled = TARGET_FORMATS.iter().all(|format| {
        format
            .guaranteed_format_features(features)
            .flags
            .sample_count_supported(MULTISAMPLED)
    });
    if multisampled { MULTISAMPLED } else { 1 }
}

impl Renderer {
    pub(super) fn new(host: &WgpuTextureHost) -> Self {
        Self::on_device(
            (**host.device()).clone(),
            (**host.queue()).clone(),
            host.device_generation(),
        )
    }

    fn on_device(device: wgpu::Device, queue: wgpu::Queue, device_generation: u64) -> Self {
        let sample_count = sample_count(device.features());
        let uniforms_layout = |label, size| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(size),
                    },
                    count: None,
                }],
            })
        };
        let frame_layout = uniforms_layout("viewport_frame_layout", FRAME_UNIFORMS_SIZE);
        let layouts = Layouts {
            instance: uniforms_layout("viewport_instance_layout", INSTANCE_UNIFORMS_SIZE),
            pulled: entries_layout(
                &device,
                "viewport_pulled_layout",
                PULLED_BUFFERS,
                |binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ),
            composite: entries_layout(&device, "viewport_composite_layout", 2, |binding| {
                wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }
            }),
        };
        let frame_uniforms = uniforms_buffer(&device, "viewport_frame", FRAME_UNIFORMS_SIZE);
        let frame_bind_group =
            buffers_bind_group(&device, &frame_layout, &[&frame_uniforms], "viewport_frame");
        let pipelines = Pipelines::new(&device, &frame_layout, &layouts, sample_count);
        let no_colors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport_no_colors"),
            size: size_of::<[f32; 4]>() as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        Self {
            device,
            queue,
            device_generation,
            sample_count,
            pipelines,
            layouts,
            frame_uniforms,
            frame_bind_group,
            no_colors,
            meshes: HashMap::new(),
            geometry_revision: 0,
            targets: None,
            last_frame: None,
        }
    }

    pub(super) fn insert_geometry(&mut self, handle: MeshHandle, geometry: GpuGeometry) {
        self.geometry_revision += 1;
        let pulled = self.pulled_bind_group(&geometry);
        if let Some(mesh) = self.meshes.get_mut(&handle) {
            mesh.geometry = geometry;
            mesh.pulled = pulled;
            return;
        }
        let instance_uniforms =
            uniforms_buffer(&self.device, "viewport_instance", INSTANCE_UNIFORMS_SIZE);
        let instance_bind_group = buffers_bind_group(
            &self.device,
            &self.layouts.instance,
            &[&instance_uniforms],
            "viewport_instance",
        );
        self.meshes.insert(
            handle,
            GpuMesh {
                geometry,
                instance_uniforms,
                instance_bind_group,
                pulled,
            },
        );
    }

    fn pulled_bind_group(&self, geometry: &GpuGeometry) -> Option<wgpu::BindGroup> {
        self.pipelines.wire.as_ref()?;
        let colors = geometry.colors.as_ref().unwrap_or(&self.no_colors);
        let buffers = [&geometry.positions, &geometry.indices, colors];
        let limit = self.device.limits().max_storage_buffer_binding_size;
        if let Some(too_large) = buffers.iter().find(|buffer| buffer.size() > limit) {
            log::warn!(
                "a {} byte mesh buffer is over the GPU's {limit} byte limit for \
                 wireframe and edges; showing that mesh solid instead",
                too_large.size()
            );
            return None;
        }
        Some(buffers_bind_group(
            &self.device,
            &self.layouts.pulled,
            &buffers,
            "viewport_pulled",
        ))
    }

    /// Makes the render targets `size`, and returns the new colour texture
    /// when it had to create one.
    pub(super) fn resize(&mut self, size: DeviceSize) -> Option<&wgpu::Texture> {
        if self
            .targets
            .as_ref()
            .is_some_and(|targets| targets.size == size)
        {
            return None;
        }
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let color = target(
            &self.device,
            "viewport_color",
            size,
            COLOR_FORMAT,
            1,
            attachment | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        );
        let multisampled_color = (self.sample_count > 1).then(|| {
            view(&target(
                &self.device,
                "viewport_multisampled_color",
                size,
                COLOR_FORMAT,
                self.sample_count,
                attachment,
            ))
        });
        let depth = target(
            &self.device,
            "viewport_depth",
            size,
            DEPTH_FORMAT,
            self.sample_count,
            attachment,
        );
        let targets = self.targets.insert(Targets {
            size,
            color_view: view(&color),
            color,
            multisampled_color,
            depth: view(&depth),
            transparency: None,
        });
        Some(&targets.color)
    }

    pub(super) fn render(&mut self, frame: Frame, scene: &Scene) {
        let Self {
            device,
            queue,
            sample_count,
            pipelines,
            layouts,
            frame_uniforms: frame_uniforms_buffer,
            frame_bind_group,
            meshes,
            targets,
            ..
        } = self;
        let Some(targets) = targets.as_mut() else {
            return;
        };
        queue.write_buffer(
            frame_uniforms_buffer,
            0,
            frame_uniforms(&frame, *sample_count).bytes(),
        );
        let draws = routed_meshes(meshes, scene, &frame, queue);
        let transparent: Vec<&GpuMesh> = draws
            .iter()
            .filter(|(_, route)| *route == Route::Transparent)
            .map(|(mesh, _)| *mesh)
            .collect();

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("viewport"),
        });
        let passes = Passes {
            pipelines,
            frame_bind_group,
        };
        passes.draw_opaque(
            &mut encoder,
            targets,
            &frame,
            &draws,
            !transparent.is_empty(),
        );
        if !transparent.is_empty() {
            let transparency = targets.transparency.get_or_insert_with(|| {
                TransparencyTargets::new(device, layouts, targets.size, *sample_count)
            });
            passes.draw_transparent(
                &mut encoder,
                transparency,
                &targets.depth,
                &targets.color_view,
                &transparent,
            );
        }
        if queue.submit([encoder.finish()]).is_none() {
            log::error!("the viewport's GPU work didn't start");
        }
    }
}

/// The meshes the frame shows, each with how to draw it, their instance
/// uniforms written. Hidden, empty and out-of-view meshes are left out.
fn routed_meshes<'a>(
    meshes: &'a HashMap<MeshHandle, GpuMesh>,
    scene: &Scene,
    frame: &Frame,
    queue: &wgpu::Queue,
) -> Vec<(&'a GpuMesh, Route)> {
    let frustum = Frustum::of(frame.camera.clip_from_world(frame.size.aspect()));
    scene
        .meshes()
        .filter(|(_, mesh)| mesh.instance.visible)
        .filter_map(|(handle, mesh)| Some((meshes.get(&handle)?, mesh)))
        .filter(|(gpu_mesh, mesh)| {
            gpu_mesh.geometry.index_count > 0
                && mesh
                    .world_bounds()
                    .is_none_or(|bounds| frustum.intersects(bounds))
        })
        .map(|(gpu_mesh, mesh)| {
            let has_colors = gpu_mesh.geometry.colors.is_some();
            let color = base_color(mesh.instance.color, has_colors, frame.palette.model);
            queue.write_buffer(
                &gpu_mesh.instance_uniforms,
                0,
                instance_uniforms(mesh.instance.transform, color, has_colors).bytes(),
            );
            let translucent = color[3] < 1. || gpu_mesh.geometry.translucent;
            let route = Route::of(
                frame.appearance.shading,
                translucent,
                gpu_mesh.pulled.is_some(),
            );
            (gpu_mesh, route)
        })
        .collect()
}

/// What every pass binds.
struct Passes<'a> {
    pipelines: &'a Pipelines,
    frame_bind_group: &'a wgpu::BindGroup,
}

impl Passes<'_> {
    /// Clears to the background, draws everything but see-through surfaces,
    /// and resolves into the registered texture. `keep_depth` keeps the
    /// depth buffer for the transparent pass.
    fn draw_opaque(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets,
        frame: &Frame,
        draws: &[(&GpuMesh, Route)],
        keep_depth: bool,
    ) {
        let [red, green, blue, alpha] = frame.palette.background.map(f64::from);
        let (view, resolve_target) = match &targets.multisampled_color {
            Some(multisampled) => (multisampled, Some(&targets.color_view)),
            None => (&targets.color_view, None),
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewport_opaque"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: red,
                        g: green,
                        b: blue,
                        a: alpha,
                    }),
                    store: store_unless(resolve_target.is_some()),
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: store_unless(!keep_depth),
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, self.frame_bind_group, &[]);
        for (mesh, route) in draws {
            match route {
                Route::Solid | Route::SolidWithEdges => {
                    draw_surface(&mut pass, &self.pipelines.solid, mesh)
                }
                Route::Wire => draw_wire(&mut pass, self.pipelines, mesh),
                Route::Transparent => {}
            }
        }
        for (mesh, route) in draws {
            if *route == Route::SolidWithEdges {
                draw_edges(&mut pass, self.pipelines, mesh, frame.appearance.edge_angle);
            }
        }
    }

    /// Accumulates the see-through surfaces, tested against the opaque depth,
    /// and blends their average over the opaque image.
    fn draw_transparent(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        transparency: &TransparencyTargets,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        meshes: &[&GpuMesh],
    ) {
        let resolved = transparency.resolved.as_ref();
        let attachment = |view, resolve_target, clear: f64| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: clear,
                        g: clear,
                        b: clear,
                        a: clear,
                    }),
                    store: store_unless(resolve_target.is_some()),
                },
                depth_slice: None,
            })
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport_transparent"),
                color_attachments: &[
                    attachment(
                        &transparency.accumulation,
                        resolved.map(|[accumulation, _]| accumulation),
                        0.,
                    ),
                    attachment(
                        &transparency.revealage,
                        resolved.map(|[_, revealage]| revealage),
                        1.,
                    ),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_bind_group(0, self.frame_bind_group, &[]);
            for mesh in meshes {
                draw_surface(&mut pass, &self.pipelines.transparent, mesh);
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("viewport_composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines.composite);
        pass.set_bind_group(0, &transparency.composite_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn store_unless(discard: bool) -> wgpu::StoreOp {
    if discard {
        wgpu::StoreOp::Discard
    } else {
        wgpu::StoreOp::Store
    }
}

fn draw_surface(
    pass: &mut wgpu::RenderPass,
    pipelines: &[wgpu::RenderPipeline; 4],
    mesh: &GpuMesh,
) {
    let geometry = &mesh.geometry;
    pass.set_pipeline(&pipelines[geometry.vertex_layout()]);
    pass.set_bind_group(1, &mesh.instance_bind_group, &[]);
    pass.set_vertex_buffer(0, geometry.positions.slice(..));
    if let Some(colors) = &geometry.colors {
        pass.set_vertex_buffer(1, colors.slice(..));
    }
    if let Some(normals) = &geometry.normals {
        pass.set_vertex_buffer(2, normals.slice(..));
    }
    pass.set_index_buffer(geometry.indices.slice(..), wgpu::IndexFormat::Uint32);
    pass.draw_indexed(0..geometry.index_count, 0, 0..1);
}

fn draw_wire(pass: &mut wgpu::RenderPass, pipelines: &Pipelines, mesh: &GpuMesh) {
    let (Some(pipeline), Some(pulled)) = (&pipelines.wire, &mesh.pulled) else {
        return;
    };
    pass.set_pipeline(pipeline);
    pass.set_bind_group(1, &mesh.instance_bind_group, &[]);
    pass.set_bind_group(2, pulled, &[]);
    pass.draw(0..mesh.geometry.index_count, 0..1);
}

fn draw_edges(
    pass: &mut wgpu::RenderPass,
    pipelines: &Pipelines,
    mesh: &GpuMesh,
    angle: crate::EdgeAngle,
) {
    let (Some(pipeline), Some(pulled)) = (&pipelines.edges, &mesh.pulled) else {
        return;
    };
    let count = mesh.geometry.feature_edges.count(angle);
    if count == 0 {
        return;
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(1, &mesh.instance_bind_group, &[]);
    pass.set_bind_group(2, pulled, &[]);
    let edge_bytes = u64::from(count) * size_of::<[u32; 2]>() as u64;
    pass.set_vertex_buffer(0, mesh.geometry.edges.slice(..edge_bytes));
    pass.draw(0..6, 0..count);
}

impl TransparencyTargets {
    fn new(device: &wgpu::Device, layouts: &Layouts, size: DeviceSize, samples: u32) -> Self {
        let usage = |samples| {
            if samples > 1 {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
            }
        };
        let make = |samples| {
            [
                ("viewport_accumulation", ACCUMULATION_FORMAT),
                ("viewport_revealage", REVEALAGE_FORMAT),
            ]
            .map(|(label, format)| {
                view(&target(
                    device,
                    label,
                    size,
                    format,
                    samples,
                    usage(samples),
                ))
            })
        };
        let [accumulation, revealage] = make(samples);
        let resolved = (samples > 1).then(|| make(1));
        let [read_accumulation, read_revealage] = resolved
            .as_ref()
            .unwrap_or(&[accumulation.clone(), revealage.clone()])
            .clone();
        let composite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport_composite"),
            layout: &layouts.composite,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&read_accumulation),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&read_revealage),
                },
            ],
        });
        Self {
            accumulation,
            revealage,
            resolved,
            composite_bind_group,
        }
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        layouts: &Layouts,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport"),
            source: wgpu::ShaderSource::Wgsl(include_str!("viewport.wgsl").into()),
        });
        let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport_composite"),
            source: wgpu::ShaderSource::Wgsl(include_str!("composite.wgsl").into()),
        });
        let pipeline_layout = |label, groups: &[&wgpu::BindGroupLayout]| {
            let groups: Vec<_> = groups.iter().copied().map(Some).collect();
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
        };
        let surface_layout =
            pipeline_layout("viewport_surface", &[frame_layout, &layouts.instance]);
        let pulled_layout = pipeline_layout(
            "viewport_pulled",
            &[frame_layout, &layouts.instance, &layouts.pulled],
        );
        let composite_layout = pipeline_layout("viewport_composite", &[&layouts.composite]);
        let multisample = wgpu::MultisampleState {
            count: sample_count,
            ..wgpu::MultisampleState::default()
        };
        let depth = |write, compare| {
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            })
        };
        let opaque_target = [Some(wgpu::ColorTargetState::from(COLOR_FORMAT))];
        let transparent_targets = [
            Some(wgpu::ColorTargetState {
                format: ACCUMULATION_FORMAT,
                blend: Some(wgpu::BlendState {
                    color: additive(wgpu::BlendFactor::One, wgpu::BlendFactor::One),
                    alpha: additive(wgpu::BlendFactor::One, wgpu::BlendFactor::One),
                }),
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: REVEALAGE_FORMAT,
                blend: Some(wgpu::BlendState {
                    color: additive(wgpu::BlendFactor::Zero, wgpu::BlendFactor::OneMinusSrc),
                    alpha: additive(wgpu::BlendFactor::Zero, wgpu::BlendFactor::OneMinusSrc),
                }),
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ];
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
        let normals = wgpu::VertexBufferLayout {
            array_stride: size_of::<[f32; 3]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![2 => Float32x3],
        };
        let edges = wgpu::VertexBufferLayout {
            array_stride: size_of::<[u32; 2]>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Uint32x2],
        };
        let pipeline = |stages: Stages| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(stages.vertex),
                layout: Some(stages.layout),
                vertex: wgpu::VertexState {
                    module: stages.module,
                    entry_point: Some(stages.vertex),
                    buffers: stages.buffers,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: stages.module,
                    entry_point: Some(stages.fragment),
                    targets: stages.targets,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: stages.depth,
                multisample: stages.multisample,
                multiview_mask: None,
                cache: None,
            })
        };
        let surfaces = |fragment, targets: &[Option<wgpu::ColorTargetState>], write| {
            let layouts: [(&str, [Option<wgpu::VertexBufferLayout>; 3]); 4] = [
                ("vs_plain", [Some(positions.clone()), None, None]),
                (
                    "vs_colored",
                    [Some(positions.clone()), Some(colors.clone()), None],
                ),
                (
                    "vs_normals",
                    [Some(positions.clone()), None, Some(normals.clone())],
                ),
                (
                    "vs_colored_normals",
                    [
                        Some(positions.clone()),
                        Some(colors.clone()),
                        Some(normals.clone()),
                    ],
                ),
            ];
            layouts.map(|(vertex, buffers)| {
                pipeline(Stages {
                    module: &shader,
                    layout: &surface_layout,
                    vertex,
                    fragment,
                    buffers: &buffers,
                    targets,
                    depth: depth(write, wgpu::CompareFunction::Less),
                    multisample,
                })
            })
        };
        let pulled = device.limits().max_storage_buffers_per_shader_stage >= PULLED_BUFFERS;
        Self {
            solid: surfaces("fs_solid", &opaque_target, true),
            transparent: surfaces("fs_transparent", &transparent_targets, false),
            wire: pulled.then(|| {
                pipeline(Stages {
                    module: &shader,
                    layout: &pulled_layout,
                    vertex: "vs_wire",
                    fragment: "fs_wire",
                    buffers: &[],
                    targets: &opaque_target,
                    depth: depth(true, wgpu::CompareFunction::Less),
                    multisample,
                })
            }),
            edges: pulled.then(|| {
                pipeline(Stages {
                    module: &shader,
                    layout: &pulled_layout,
                    vertex: "vs_edge",
                    fragment: "fs_edge",
                    buffers: &[Some(edges)],
                    targets: &opaque_target,
                    depth: depth(false, wgpu::CompareFunction::LessEqual),
                    multisample,
                })
            }),
            composite: pipeline(Stages {
                module: &composite_shader,
                layout: &composite_layout,
                vertex: "vs_fullscreen",
                fragment: "fs_composite",
                buffers: &[],
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: additive(
                            wgpu::BlendFactor::SrcAlpha,
                            wgpu::BlendFactor::OneMinusSrcAlpha,
                        ),
                        alpha: additive(
                            wgpu::BlendFactor::One,
                            wgpu::BlendFactor::OneMinusSrcAlpha,
                        ),
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                depth: None,
                multisample: wgpu::MultisampleState::default(),
            }),
        }
    }
}

/// What differs between the viewport's pipelines.
struct Stages<'a> {
    module: &'a wgpu::ShaderModule,
    layout: &'a wgpu::PipelineLayout,
    vertex: &'a str,
    fragment: &'a str,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    targets: &'a [Option<wgpu::ColorTargetState>],
    depth: Option<wgpu::DepthStencilState>,
    multisample: wgpu::MultisampleState,
}

fn additive(source: wgpu::BlendFactor, destination: wgpu::BlendFactor) -> wgpu::BlendComponent {
    wgpu::BlendComponent {
        src_factor: source,
        dst_factor: destination,
        operation: wgpu::BlendOperation::Add,
    }
}

fn entries_layout(
    device: &wgpu::Device,
    label: &str,
    count: u32,
    entry: impl Fn(u32) -> wgpu::BindGroupLayoutEntry,
) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = (0..count).map(entry).collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

fn target(
    device: &wgpu::Device,
    label: &str,
    size: DeviceSize,
    format: wgpu::TextureFormat,
    sample_count: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn uniforms_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn buffers_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffers: &[&wgpu::Buffer],
    label: &str,
) -> wgpu::BindGroup {
    let entries: Vec<_> = buffers
        .iter()
        .zip(0..)
        .map(|(buffer, binding)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

#[cfg(test)]
impl Renderer {
    /// The colour target's pixels in `region`, row by row.
    pub(super) fn read_pixels(&self, x: u32, y: u32, width: u32, height: u32) -> Vec<[u8; 4]> {
        let targets = self.targets.as_ref().expect("the renderer has targets");
        let row_bytes = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport_test_readback"),
            size: u64::from(row_bytes * height),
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
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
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
                timeout: Some(std::time::Duration::from_secs(60)),
            })
            .unwrap();
        let bytes = buffer.get_mapped_range(..).unwrap();
        bytes
            .chunks(row_bytes as usize)
            .flat_map(|row| row[..width as usize * 4].chunks_exact(4))
            .map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]])
            .collect()
    }

    pub(super) fn read_pixel(&self, x: u32, y: u32) -> [u8; 4] {
        self.read_pixels(x, y, 1, 1)[0]
    }

    pub(super) fn centre_pixel(&self) -> [u8; 4] {
        let size = self.targets.as_ref().expect("rendered").size;
        self.read_pixel(size.width / 2, size.height / 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, Camera, EdgeAngle, Instance, wgpu_backend::test_support::*};

    const RED_PIXEL: [bool; 3] = [true, false, false];
    const GREEN_PIXEL: [bool; 3] = [false, true, false];
    const MAGENTA_PIXEL: [bool; 3] = [true, false, true];

    fn shaded(shading: Shading) -> Appearance {
        Appearance {
            shading,
            ..Appearance::default()
        }
    }

    /// The camera of [`facing_triangle`], turned around to see its back.
    fn behind_triangle() -> Camera {
        Camera {
            orientation: Camera::orientation_at(std::f32::consts::FRAC_PI_2, 0.),
            ..facing_triangle()
        }
    }

    #[test]
    fn renders_a_lit_triangle_over_the_background() {
        let frame = test_frame(64, 48, Appearance::default(), facing_triangle());
        let Some(renderer) = rendered(&scene_with([triangle(RED)]), frame) else {
            return;
        };

        assert_tinted(renderer.centre_pixel(), RED_PIXEL);
        assert_close(renderer.read_pixel(0, 0), BACKGROUND_PIXEL);
    }

    #[test]
    fn edges_of_surfaces_are_antialiased() {
        let frame = test_frame(64, 48, Appearance::default(), facing_triangle());
        let Some(renderer) = rendered(&scene_with([triangle(RED)]), frame) else {
            return;
        };

        let rows = renderer.read_pixels(0, 12, 64, 24);
        let partly_covered = rows.iter().filter(|pixel| {
            pixel[0] > BACKGROUND_PIXEL[0] + 10
                && pixel[2] > 20
                && pixel[2] < BACKGROUND_PIXEL[2] - 10
        });
        assert!(
            partly_covered.count() >= 8,
            "the slanted sides blend into the background"
        );
    }

    #[test]
    fn back_faces_show_in_their_own_colour_unless_turned_off() {
        let scene = scene_with([triangle(RED)]);
        let shown = test_frame(64, 48, Appearance::default(), behind_triangle());
        let hidden = test_frame(
            64,
            48,
            Appearance {
                show_back_faces: false,
                ..Appearance::default()
            },
            behind_triangle(),
        );
        let (Some(shown), Some(hidden)) = (rendered(&scene, shown), rendered(&scene, hidden))
        else {
            return;
        };

        assert_tinted(shown.centre_pixel(), MAGENTA_PIXEL);
        assert_tinted(hidden.centre_pixel(), RED_PIXEL);
    }

    #[test]
    fn meshes_without_a_colour_take_the_palettes_and_vertex_colours_show() {
        let (plain, _) = triangle(RED);
        let colored = MeshData {
            colors: Some(vec![[0., 1., 0., 1.]; 3]),
            ..plain.clone()
        };
        let frame = test_frame(64, 48, Appearance::default(), facing_triangle());
        let (Some(plain), Some(colored)) = (
            rendered(&scene_with([(plain, Instance::default())]), frame),
            rendered(&scene_with([(colored, Instance::default())]), frame),
        ) else {
            return;
        };

        let [red, green, blue, _] = plain.centre_pixel();
        assert!(
            red > 150 && red.abs_diff(green) < 8 && red.abs_diff(blue) < 8,
            "grey model: {red} {green} {blue}"
        );
        assert_tinted(colored.centre_pixel(), GREEN_PIXEL);
    }

    #[test]
    fn wireframes_draw_triangle_edges_and_not_their_insides() {
        let frame = test_frame(64, 48, shaded(Shading::Wireframe), facing_triangle());
        let Some(renderer) = rendered(&scene_with([triangle(RED)]), frame) else {
            return;
        };

        assert_close(renderer.centre_pixel(), BACKGROUND_PIXEL);
        let row = renderer.read_pixels(0, 24, 64, 1);
        let lines = row
            .iter()
            .filter(|pixel| pixel[0] > BACKGROUND_PIXEL[0] + 40)
            .count();
        assert!(
            (2..=8).contains(&lines),
            "two slanted lines cross the row: {row:?}"
        );
    }

    /// A red triangle with a green one just behind it.
    fn two_layers(front_alpha: f32) -> Scene {
        let (mesh, _) = triangle(RED);
        let behind = Instance {
            transform: Mat4::from_translation(Vec3::new(0., 1., 0.)),
            color: Some([0., 1., 0., 1.]),
            ..Instance::default()
        };
        let front = Instance {
            color: Some([1., 0., 0., front_alpha]),
            ..Instance::default()
        };
        scene_with([(mesh.clone(), front), (mesh, behind)])
    }

    #[test]
    fn see_through_surfaces_and_xray_show_what_is_behind() {
        let solid = test_frame(64, 48, Appearance::default(), facing_triangle());
        let xray = test_frame(64, 48, shaded(Shading::XRay), facing_triangle());
        let (Some(opaque), Some(translucent), Some(xray)) = (
            rendered(&two_layers(1.), solid),
            rendered(&two_layers(0.5), solid),
            rendered(&two_layers(1.), xray),
        ) else {
            return;
        };

        assert_tinted(opaque.centre_pixel(), RED_PIXEL);
        for (name, renderer) in [("alpha 0.5", translucent), ("x-ray", xray)] {
            let [red, green, ..] = renderer.centre_pixel();
            assert!(
                red > 60 && green > 60,
                "{name} mixes both layers: {red} {green}"
            );
        }
    }

    #[test]
    fn opaque_vertex_colours_hide_what_is_behind() {
        let (plain, _) = triangle(RED);
        let colored = |color| MeshData {
            colors: Some(vec![color; 3]),
            ..plain.clone()
        };
        let behind = Instance {
            transform: Mat4::from_translation(Vec3::new(0., 1., 0.)),
            ..Instance::default()
        };
        let scene = scene_with([
            (colored([1., 0., 0., 1.]), Instance::default()),
            (colored([0., 1., 0., 1.]), behind),
        ]);
        let frame = test_frame(64, 48, Appearance::default(), facing_triangle());
        let Some(renderer) = rendered(&scene, frame) else {
            return;
        };

        assert_tinted(renderer.centre_pixel(), RED_PIXEL);
    }

    #[test]
    fn feature_edges_follow_the_angle_and_draw_over_their_faces() {
        // A pyramid seen from above: its four slanted edges fold by more than
        // 30° but less than 90°; its base is hidden.
        let mesh = MeshData {
            positions: vec![
                [-1., -1., 0.],
                [1., -1., 0.],
                [1., 1., 0.],
                [-1., 1., 0.],
                [0., 0., 0.5],
            ],
            indices: vec![0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4, 0, 2, 1, 0, 3, 2],
            ..MeshData::default()
        };
        let from_above = Camera {
            orientation: Camera::orientation_at(
                -std::f32::consts::FRAC_PI_4,
                std::f32::consts::FRAC_PI_2,
            ),
            distance: 4.,
            ..Camera::default()
        };
        let edges = |degrees| {
            test_frame(
                65,
                65,
                Appearance {
                    shading: Shading::SolidWithEdges,
                    edge_angle: EdgeAngle::from_degrees(degrees),
                    ..Appearance::default()
                },
                from_above,
            )
        };
        let scene = scene_with([(mesh, Instance::default())]);
        let (Some(at_30), Some(at_120)) =
            (rendered(&scene, edges(30.)), rendered(&scene, edges(120.)))
        else {
            return;
        };

        // The base's outline folds by 153°, the four diagonals by 37°.
        let edge_pixels = |renderer: &Renderer| {
            renderer
                .read_pixels(0, 0, 65, 65)
                .iter()
                .filter(|pixel| pixel[..3].iter().all(|channel| *channel < 60))
                .count()
        };
        let (with_diagonals, outline) = (edge_pixels(&at_30), edge_pixels(&at_120));
        assert!(outline > 40, "the outline shows at 120°: {outline} pixels");
        assert!(
            with_diagonals > outline + 40,
            "the diagonals show over their faces at 30°: {with_diagonals} pixels, {outline} without"
        );
    }

    #[test]
    fn meshes_out_of_view_are_culled_and_the_rest_drawn() {
        let (mesh, instance) = triangle(RED);
        let aside = Instance {
            transform: Mat4::from_translation(Vec3::new(1000., 0., 0.)),
            ..instance
        };
        let frame = test_frame(64, 48, Appearance::default(), facing_triangle());
        let Some(renderer) = rendered(
            &scene_with([(mesh.clone(), instance), (mesh, aside)]),
            frame,
        ) else {
            return;
        };

        assert_tinted(renderer.centre_pixel(), RED_PIXEL);
    }

    #[test]
    fn routes_follow_the_shading_and_fall_back_without_storage_buffers() {
        use Route::*;
        let cases = [
            (Shading::Solid, false, true, Solid),
            (Shading::Solid, true, true, Transparent),
            (Shading::SolidWithEdges, false, true, SolidWithEdges),
            (Shading::SolidWithEdges, false, false, Solid),
            (Shading::SolidWithEdges, true, true, Transparent),
            (Shading::Wireframe, true, true, Wire),
            (Shading::Wireframe, false, false, Solid),
            (Shading::Wireframe, true, false, Transparent),
            (Shading::XRay, false, false, Transparent),
        ];
        for (shading, translucent, pulled, expected) in cases {
            assert_eq!(
                Route::of(shading, translucent, pulled),
                expected,
                "{shading:?} {translucent} {pulled}"
            );
        }
    }

    #[test]
    fn instance_colours_win_then_vertex_colours_then_the_palette() {
        let model = [0.5, 0.5, 0.5, 1.];
        assert_eq!(
            base_color(Some([1., 0., 0., 0.5]), true, model),
            [1., 0., 0., 0.5]
        );
        assert_eq!(base_color(None, true, model), [1.; 4]);
        assert_eq!(base_color(None, false, model), model);
    }

    #[test]
    fn uniform_blocks_have_the_sizes_the_shader_declares() {
        let frame = test_frame(10, 10, Appearance::default(), Camera::default());
        assert_eq!(
            frame_uniforms(&frame, 4).bytes().len() as u64,
            FRAME_UNIFORMS_SIZE
        );
        let instance = instance_uniforms(Mat4::IDENTITY, [1.; 4], false);
        assert_eq!(instance.bytes().len() as u64, INSTANCE_UNIFORMS_SIZE);
    }

    #[test]
    fn a_singular_transform_still_gives_finite_normals() {
        let flattened = Mat4::from_scale(Vec3::new(1., 1., 0.));
        let uniforms = instance_uniforms(flattened, [1.; 4], false);
        assert!(
            uniforms
                .0
                .iter()
                .all(|word| f32::from_bits(*word).is_finite())
        );
    }

    /// The ticket's performance target: 5 M triangles at 60 fps at 1440p.
    /// Run in release: `cargo test --release -p gpu_viewport --lib --
    /// --ignored --nocapture frame_times`.
    #[test]
    #[ignore = "a measurement, not a check; run it in release builds"]
    fn frame_times_with_five_million_triangles() {
        let Some(host) = headless_host() else {
            return;
        };
        let device = (**host.device()).clone();
        let mesh = super::super::reference_images::sphere(1582, 1582, 0.0005);
        let triangles = mesh.indices.len() / 3;
        let mut scene = Scene::new();
        let handle = scene.insert_mesh(mesh).unwrap();
        let geometry = &scene.mesh(handle).unwrap().geometry;
        let started = std::time::Instant::now();
        let uploaded =
            GpuGeometry::upload(&device, geometry.data.as_ref().unwrap(), geometry.revision)
                .unwrap();
        println!(
            "{triangles} triangles: upload with feature edges {:?}",
            started.elapsed()
        );
        let mut renderer = Renderer::new(&host);
        renderer.insert_geometry(handle, uploaded);
        let camera = Camera::framing(scene.bounds().unwrap());
        renderer.resize(test_frame(2560, 1440, Appearance::default(), camera).size);
        for shading in [
            Shading::Solid,
            Shading::SolidWithEdges,
            Shading::Wireframe,
            Shading::XRay,
        ] {
            let frames = 60;
            let mut elapsed = std::time::Duration::ZERO;
            for frame_index in 0..=frames {
                let camera = camera.orbit(frame_index as f32 * 0.01, 0.);
                let frame = test_frame(2560, 1440, shaded(shading), camera);
                let started = std::time::Instant::now();
                renderer.render(frame, &scene);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                // The first frame builds pipelines and targets.
                if frame_index > 0 {
                    elapsed += started.elapsed();
                }
            }
            println!(
                "{shading:?}: {:.2} ms per frame",
                elapsed.as_secs_f64() * 1000. / frames as f64
            );
        }
    }
}
