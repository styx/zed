//! Shows a coloured torus in a viewport that fills a resizable window, beside
//! a panel that can be dragged to resize the viewport the way a split does.
//!
//! The viewport renders only when its size, the scene, the camera or its
//! appearance change; the count of GPU submissions under the viewport shows
//! it staying idle. Buttons switch the shading mode and back faces; a
//! see-through box beside the torus shows transparency.

use std::f32::consts::TAU;

use assets::Assets;
use gpu_viewport::{Camera, Instance, MeshData, Scene, Viewport, glam::Mat4, viewport};
use gpui::{Bounds, DragMoveEvent, Entity, Pixels, WindowBounds, WindowOptions, px, size};
use settings::SettingsStore;
use theme::LoadThemes;
use ui::prelude::*;

const RING_SEGMENTS: usize = 96;
const TUBE_SEGMENTS: usize = 48;

fn main() {
    env_logger::init();
    gpui_platform::application().with_assets(Assets).run(|cx| {
        let settings = SettingsStore::test(cx);
        cx.set_global(settings);
        theme_settings::init(LoadThemes::JustBase, cx);
        if let Err(error) = Assets.load_fonts(cx) {
            log::error!("loading fonts: {error:#}");
            return;
        }
        let bounds = Bounds::centered(None, size(px(1000.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..WindowOptions::default()
            },
            |_, cx| cx.new(ViewportExample::new),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

struct ViewportExample {
    viewport: Entity<Viewport>,
    panel_width: Pixels,
}

/// Dragged to resize the side panel.
struct PanelDivider;

impl Render for PanelDivider {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl ViewportExample {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut scene = Scene::new();
        if let Err(error) = add_meshes(&mut scene) {
            log::error!("the example's meshes are invalid: {error}");
        }
        let camera = scene.bounds().map(Camera::framing).unwrap_or_default();
        let viewport = cx.new(|cx| Viewport::new(scene, camera, cx));
        cx.observe(&viewport, |_, _, cx| cx.notify()).detach();
        Self {
            viewport,
            panel_width: px(240.),
        }
    }
}

impl Render for ViewportExample {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let submissions = self.viewport.read(cx).gpu_submissions();
        let appearance = self.viewport.read(cx).appearance();
        h_flex()
            .size_full()
            .bg(cx.theme().colors().background)
            .text_color(cx.theme().colors().text)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<PanelDivider>, _, cx| {
                    let width = event.event.position.x - event.bounds.left();
                    this.panel_width = width.clamp(px(80.), event.bounds.size.width - px(80.));
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .w(self.panel_width)
                    .h_full()
                    .p_3()
                    .gap_2()
                    .child(Label::new("Drag the divider or the window's edges."))
                    .child(Label::new(format!("{submissions} GPU submissions")).color(Color::Muted))
                    .child(
                        Button::new("shading", format!("Shading: {:?}", appearance.shading))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.viewport.update(cx, Viewport::cycle_shading)
                            })),
                    )
                    .child(
                        Button::new(
                            "back-faces",
                            if appearance.show_back_faces {
                                "Back faces: shown"
                            } else {
                                "Back faces: hidden"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.viewport.update(cx, Viewport::toggle_back_faces)
                        })),
                    ),
            )
            .child(
                div()
                    .id("divider")
                    .w_1()
                    .h_full()
                    .cursor_col_resize()
                    .bg(cx.theme().colors().border)
                    .on_drag(PanelDivider, |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| PanelDivider)
                    }),
            )
            .child(viewport(self.viewport.clone()).flex_1().h_full())
    }
}

/// A coloured torus, and a see-through box beside it.
fn add_meshes(scene: &mut Scene) -> Result<(), gpu_viewport::SceneError> {
    scene.insert_mesh(torus(3., 1.))?;
    let cube = scene.insert_mesh(cube())?;
    scene.set_instance(
        cube,
        Instance {
            transform: Mat4::from_translation(gpu_viewport::glam::Vec3::new(5.5, 0., 0.))
                * Mat4::from_scale(gpu_viewport::glam::Vec3::splat(2.)),
            color: Some([0.3, 0.6, 1., 0.4]),
            ..Instance::default()
        },
    )
}

/// A cube from -0.5 to 0.5, outward-facing.
fn cube() -> MeshData {
    let positions = (0..8)
        .map(|corner| [0, 1, 2].map(|axis| ((corner >> axis) & 1) as f32 - 0.5))
        .collect();
    #[rustfmt::skip]
    let indices = vec![
        0, 2, 3, 0, 3, 1, 4, 5, 7, 4, 7, 6, 0, 1, 5, 0, 5, 4,
        2, 6, 7, 2, 7, 3, 0, 4, 6, 0, 6, 2, 1, 3, 7, 1, 7, 5,
    ];
    MeshData {
        positions,
        indices,
        ..MeshData::default()
    }
}

/// A torus around Z, coloured by angle around its ring.
fn torus(ring_radius: f32, tube_radius: f32) -> MeshData {
    let mut positions = Vec::with_capacity(RING_SEGMENTS * TUBE_SEGMENTS);
    let mut colors = Vec::with_capacity(positions.capacity());
    for ring in 0..RING_SEGMENTS {
        let ring_angle = ring as f32 / RING_SEGMENTS as f32 * TAU;
        for tube in 0..TUBE_SEGMENTS {
            let tube_angle = tube as f32 / TUBE_SEGMENTS as f32 * TAU;
            let distance = ring_radius + tube_radius * tube_angle.cos();
            positions.push([
                distance * ring_angle.cos(),
                distance * ring_angle.sin(),
                tube_radius * tube_angle.sin(),
            ]);
            let hue = ring_angle / TAU;
            colors.push([
                0.5 + 0.5 * (TAU * hue).cos(),
                0.5 + 0.5 * (TAU * (hue + 1. / 3.)).cos(),
                0.5 + 0.5 * (TAU * (hue + 2. / 3.)).cos(),
                1.,
            ]);
        }
    }
    let index = |ring: usize, tube: usize| {
        ((ring % RING_SEGMENTS) * TUBE_SEGMENTS + tube % TUBE_SEGMENTS) as u32
    };
    let mut indices = Vec::with_capacity(RING_SEGMENTS * TUBE_SEGMENTS * 6);
    for ring in 0..RING_SEGMENTS {
        for tube in 0..TUBE_SEGMENTS {
            let corners = [
                index(ring, tube),
                index(ring + 1, tube),
                index(ring + 1, tube + 1),
                index(ring, tube + 1),
            ];
            indices.extend([corners[0], corners[1], corners[2]]);
            indices.extend([corners[0], corners[2], corners[3]]);
        }
    }
    MeshData {
        positions,
        colors: Some(colors),
        indices,
        ..MeshData::default()
    }
}
