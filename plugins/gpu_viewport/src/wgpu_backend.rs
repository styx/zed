use std::{collections::HashMap, sync::Arc};

use gpui::{Context, ExternalTextureId, Task, Window};
use gpui_renderer_wgpu::{ExternalTextureRegistration, WgpuTextureHost, wgpu};
use util::ResultExt as _;

use crate::{Frame, MeshData, MeshHandle, Scene, Viewport};
use renderer::{COLOR_FORMAT, GpuGeometry, Renderer};

#[cfg(test)]
mod reference_images;
mod renderer;
#[cfg(test)]
mod test_support;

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
pub(crate) struct FrameKey {
    frame: Frame,
    scene_revision: u64,
    /// Changes when a background upload lands.
    geometry_revision: u64,
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::{Camera, DeviceSize, Instance};
    use glam::Vec3;
    use gpui::{Entity, Render, TestAppContext, VisualTestContext, Window, px, size};
    use std::sync::Arc;
    use ui::prelude::*;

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
            assert_tinted(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [true, false, false],
            );
        });
    }

    /// Zed's panes are cached views: they repaint only when a view inside
    /// them is notified.
    struct CachedPane(Entity<ViewportItem>);

    impl Render for CachedPane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                gpui::AnyView::from(self.0.clone())
                    .cached(gpui::StyleRefinement::default().size_full()),
            )
        }
    }

    struct ViewportItem(Entity<Viewport>);

    impl Render for ViewportItem {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn a_viewport_in_a_cached_view_renders_its_own_changes(cx: &mut TestAppContext) {
        let Some(host) = headless_host() else {
            return;
        };
        crate::tests::init_test(cx);
        let viewport =
            cx.new(|cx| Viewport::new(scene_with([triangle(RED)]), facing_triangle(), cx));
        let (_pane, cx) =
            cx.add_window_view(|_, cx| CachedPane(cx.new(|_| ViewportItem(viewport.clone()))));
        cx.set_external_texture_host(Some(host as Arc<dyn gpui::ExternalTextureHost>));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let submissions = |cx: &mut VisualTestContext| {
            viewport.read_with(cx, |viewport, _| viewport.gpu_submissions())
        };
        let before = submissions(cx);
        assert!(before > 0, "the first frame renders");

        let moved = facing_triangle().orbit(0.5, 0.);
        viewport.update(cx, |viewport, cx| viewport.set_camera(moved, cx));
        cx.run_until_parked();

        assert_eq!(submissions(cx), before + 1);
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
            assert_tinted(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [false, true, false],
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
            assert_tinted(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [false, false, true],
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

    #[gpui::test]
    fn appearance_changes_render_again_without_uploading_meshes_again(cx: &mut TestAppContext) {
        let Some((fixture, cx)) = Fixture::new(scene_with([triangle(RED)]), cx) else {
            return;
        };
        validated(&fixture.device(), || {
            let geometry_revision =
                fixture.with_renderer(cx, |renderer| renderer.geometry_revision);
            let appearances = [
                crate::Appearance {
                    shading: crate::Shading::SolidWithEdges,
                    ..crate::Appearance::default()
                },
                crate::Appearance {
                    shading: crate::Shading::SolidWithEdges,
                    edge_angle: crate::EdgeAngle::from_degrees(60.),
                    ..crate::Appearance::default()
                },
            ];
            for (index, appearance) in appearances.into_iter().enumerate() {
                fixture
                    .viewport
                    .update(cx, |viewport, cx| viewport.set_appearance(appearance, cx));
                cx.run_until_parked();
                assert_eq!(fixture.submissions(cx), 2 + index as u64);
            }

            assert_eq!(
                fixture.with_renderer(cx, |renderer| renderer.geometry_revision),
                geometry_revision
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
            assert_tinted(
                fixture.with_renderer(cx, Renderer::centre_pixel),
                [true, false, false],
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
