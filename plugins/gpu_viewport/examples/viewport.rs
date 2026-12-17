//! Shows a coloured torus in a viewport that fills a resizable window, beside
//! a panel that can be dragged to resize the viewport the way a split does.
//!
//! The viewport renders only when its size, the scene or the camera change;
//! the count of GPU submissions under the viewport shows it staying idle.

use std::f32::consts::TAU;

use assets::Assets;
use gpu_viewport::{Camera, MeshData, Scene, Viewport, viewport};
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
        let camera = match scene.insert_mesh(torus(3., 1.)) {
            Ok(_) => scene.bounds().map(Camera::framing).unwrap_or_default(),
            Err(error) => {
                log::error!("the example's torus is invalid: {error}");
                Camera::default()
            }
        };
        let viewport = cx.new(|_| Viewport::new(scene, camera));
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
                    .child(
                        Label::new(format!("{submissions} GPU submissions")).color(Color::Muted),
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
