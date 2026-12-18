use std::sync::Arc;

use glam::Vec3;
use gpui::{Entity, ExternalTextureHost, Render, TestAppContext, VisualTestContext, Window};
use gpui_renderer_wgpu::{WgpuHeadlessRenderer, WgpuTextureHost, wgpu};
use ui::prelude::*;

use super::renderer::{GpuGeometry, Renderer};
use crate::{
    Appearance, Camera, DeviceSize, Frame, Instance, MeshData, Scene, Viewport,
    appearance::Palette, tests::init_test, viewport,
};

pub(super) const RED: [f32; 4] = [1., 0., 0., 1.];

/// The shared headless device's host, or `None` (and a note) on machines
/// without a GPU, where the GPU tests skip.
pub(super) fn headless_host() -> Option<Arc<WgpuTextureHost>> {
    match WgpuHeadlessRenderer::new() {
        Ok(renderer) => Some(renderer.external_texture_host().clone()),
        Err(error) => {
            eprintln!("skipping a GPU test, no GPU: {error:#}");
            None
        }
    }
}

/// Fails the test if `run` raises a wgpu validation error.
pub(super) fn validated<R>(device: &wgpu::Device, run: impl FnOnce() -> R) -> R {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = run();
    if let Some(error) = gpui::block_on(scope.pop()) {
        panic!("wgpu validation error: {error}");
    }
    result
}

/// A triangle in the XZ plane that covers the centre of the view of
/// [`facing_triangle`], but not its corners.
pub(super) fn triangle(color: [f32; 4]) -> (MeshData, Instance) {
    let mesh = MeshData {
        positions: vec![[-1., 0., -1.], [1., 0., -1.], [0., 0., 1.]],
        indices: vec![0, 1, 2],
        ..MeshData::default()
    };
    let instance = Instance {
        color: Some(color),
        ..Instance::default()
    };
    (mesh, instance)
}

/// Looks along +Y at the origin, so the eye faces [`triangle`] head on.
pub(super) fn facing_triangle() -> Camera {
    Camera {
        target: Vec3::ZERO,
        distance: 5.,
        orientation: Camera::orientation_at(-std::f32::consts::FRAC_PI_2, 0.),
        ..Camera::default()
    }
}

pub(super) fn scene_with(meshes: impl IntoIterator<Item = (MeshData, Instance)>) -> Scene {
    let mut scene = Scene::new();
    for (mesh, instance) in meshes {
        let handle = scene.insert_mesh(mesh).unwrap();
        scene.set_instance(handle, instance).unwrap();
    }
    scene
}

pub(super) fn assert_close(actual: [u8; 4], expected: [u8; 4]) {
    let close = actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= 2);
    assert!(close, "pixel {actual:?}, expected {expected:?}");
}

pub(super) struct TestView {
    pub(super) viewport: Entity<Viewport>,
    pub(super) renders: usize,
}

impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        div()
            .size_full()
            .child(viewport(self.viewport.clone()).size_full())
    }
}

pub(super) struct Fixture {
    pub(super) host: Arc<WgpuTextureHost>,
    pub(super) viewport: Entity<Viewport>,
    pub(super) view: Entity<TestView>,
}

impl Fixture {
    /// A window with the headless GPU's host, showing `scene` from
    /// [`facing_triangle`], or `None` without a GPU.
    pub(super) fn new(
        scene: Scene,
        cx: &mut TestAppContext,
    ) -> Option<(Self, &mut VisualTestContext)> {
        let host = headless_host()?;
        init_test(cx);
        let viewport = cx.new(|cx| Viewport::new(scene, facing_triangle(), cx));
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

    pub(super) fn device(&self) -> wgpu::Device {
        (**self.host.device()).clone()
    }

    pub(super) fn submissions(&self, cx: &mut VisualTestContext) -> u64 {
        self.viewport
            .read_with(cx, |viewport, _| viewport.gpu_submissions())
    }

    pub(super) fn renders(&self, cx: &mut VisualTestContext) -> usize {
        self.view.read_with(cx, |view, _| view.renders)
    }

    pub(super) fn with_renderer<R>(
        &self,
        cx: &mut VisualTestContext,
        read: impl FnOnce(&Renderer) -> R,
    ) -> R {
        self.viewport.read_with(cx, |viewport, _| {
            read(&viewport.backend.gpu.as_ref().expect("painted").renderer)
        })
    }

    pub(super) fn redraw(&self, cx: &mut VisualTestContext) {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// Fixed colours, so that renders don't depend on the theme.
pub(super) const PALETTE: Palette = Palette {
    background: [0.2, 0.4, 0.6, 1.],
    model: [0.8, 0.8, 0.8, 1.],
    back_face: [0.5, 0., 0.5, 1.],
    edge: [0., 0., 0., 1.],
};

/// The background's linear 0.2, 0.4 and 0.6, sRGB-encoded.
pub(super) const BACKGROUND_PIXEL: [u8; 4] = [124, 170, 203, 255];

pub(super) fn test_frame(width: u32, height: u32, appearance: Appearance, camera: Camera) -> Frame {
    Frame {
        size: DeviceSize { width, height },
        scale_factor: 1.,
        palette: PALETTE,
        appearance,
        camera,
    }
}

/// A renderer on the headless device that has drawn `frame` of `scene`,
/// inside a validation scope; `None` without a GPU.
pub(super) fn rendered(scene: &Scene, frame: Frame) -> Option<Renderer> {
    let host = headless_host()?;
    let device = (**host.device()).clone();
    Some(validated(&device, || {
        let mut renderer = Renderer::new(&host);
        for (handle, mesh) in scene.meshes() {
            let data = mesh.geometry.data.as_ref().expect("retained");
            let geometry =
                GpuGeometry::upload(&device, data, mesh.geometry.revision).expect("uploaded");
            renderer.insert_geometry(handle, geometry);
        }
        renderer.resize(frame.size);
        renderer.render(frame, scene);
        renderer
    }))
}

/// Asserts that the pixel's colour leans to the channels `tint` has: each of
/// them clearly above every channel it hasn't. Lighting changes brightness,
/// not which channels a colour is made of.
pub(super) fn assert_tinted(pixel: [u8; 4], tint: [bool; 3]) {
    let (on, off): (Vec<_>, Vec<_>) = (0..3).partition(|&channel| tint[channel]);
    let lowest_on = on
        .iter()
        .map(|&channel| pixel[channel])
        .min()
        .unwrap_or(255);
    let highest_off = off.iter().map(|&channel| pixel[channel]).max().unwrap_or(0);
    assert!(
        lowest_on > 80 && u16::from(lowest_on) > 2 * u16::from(highest_off),
        "pixel {pixel:?} isn't tinted {tint:?}"
    );
}
