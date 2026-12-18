//! A GPUI element that shows a 3D [`Scene`], rendered with wgpu on the device
//! and queue GPUI itself renders with, and composited without a copy.
//!
//! The embedding view owns an [`Entity<Viewport>`] and adds it as a child,
//! sized by its parent. The viewport is a view of its own, so its changes
//! repaint it even inside cached views such as Zed's panes. It renders only
//! when something that shows has
//! changed (the scene, the camera, the theme or its size), so an idle
//! viewport costs no GPU work.
//!
//! Only Linux and FreeBSD render. Elsewhere the element shows a message,
//! because GPUI's other renderers can't composite external textures yet.

mod appearance;
mod camera;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod feature_edges;
mod navigation;
mod scene;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod wgpu_backend;

use std::any::TypeId;

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Element, ElementId, Entity, ExternalTextureId,
    ExternalTextureOptions, FocusHandle, Focusable, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, IntoElement, KeyContext, LayoutId, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Refineable, ScrollEvent, Size, Style, StyleRefinement, Styled, Window,
    actions,
};
use ui::prelude::*;

use appearance::Palette;
use navigation::{Drag, DragMode};

pub use appearance::{Appearance, EdgeAngle, Shading};
pub use camera::Camera;
pub use glam;
pub use scene::{Aabb, Instance, InvalidMesh, MeshData, MeshHandle, Scene, SceneError};

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
use unsupported_backend::Backend;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use wgpu_backend::Backend;

actions!(
    viewport,
    [
        /// Switches the focused viewport to its next shading mode.
        CycleShading,
        /// Shows or hides the back faces of surfaces in their own colour.
        ToggleBackFaces,
    ]
);

/// The key context of a focused viewport, for key bindings.
pub const KEY_CONTEXT: &str = "Viewport";

const UNSUPPORTED_MESSAGE: &str = "3D viewport isn't supported on this platform yet";

/// The state of one 3D viewport: its scene, its camera and its GPU resources.
/// Owned by the embedding view; drawn with [`viewport`].
pub struct Viewport {
    scene: Scene,
    camera: Camera,
    appearance: Appearance,
    focus_handle: FocusHandle,
    /// The pointer drag moving the camera, from button press to release.
    drag: Option<Drag>,
    backend: Backend,
}

impl Viewport {
    pub fn new(scene: Scene, camera: Camera, cx: &mut Context<Self>) -> Self {
        Self {
            scene,
            camera,
            appearance: Appearance::default(),
            focus_handle: cx.focus_handle(),
            drag: None,
            backend: Backend::default(),
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Changes the scene and redraws the viewport.
    pub fn update_scene<R>(
        &mut self,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut Scene) -> R,
    ) -> R {
        let result = update(&mut self.scene);
        cx.notify();
        result
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn set_camera(&mut self, camera: Camera, cx: &mut Context<Self>) {
        replace_and_notify(&mut self.camera, camera, cx);
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    pub fn set_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        replace_and_notify(&mut self.appearance, appearance, cx);
    }

    pub fn cycle_shading(&mut self, cx: &mut Context<Self>) {
        let shading = self.appearance.shading.next();
        self.set_appearance(
            Appearance {
                shading,
                ..self.appearance
            },
            cx,
        );
    }

    pub fn toggle_back_faces(&mut self, cx: &mut Context<Self>) {
        let show_back_faces = !self.appearance.show_back_faces;
        self.set_appearance(
            Appearance {
                show_back_faces,
                ..self.appearance
            },
            cx,
        );
    }

    /// How many times this viewport has submitted GPU work. An idle viewport
    /// keeps it unchanged however often the window redraws.
    pub fn gpu_submissions(&self) -> u64 {
        self.backend.submissions()
    }

    /// Follows the pointer during a drag. A move with no button held means
    /// the release happened where the viewport couldn't see it, so the drag
    /// ends.
    fn drag_to(&mut self, event: &MouseMoveEvent, view_height: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button.is_none() {
            self.drag = None;
            return;
        }
        let camera = drag.camera_after_move(self.camera, event.position, view_height);
        self.drag = Some(Drag {
            position: event.position,
            ..drag
        });
        self.set_camera(camera, cx);
    }

    fn paint(
        &mut self,
        size: DeviceSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ExternalTextureId> {
        let frame = Frame {
            size,
            scale_factor: window.scale_factor(),
            palette: Palette::from_theme(cx.theme().colors()),
            appearance: self.appearance,
            camera: self.camera,
        };
        Backend::paint(self, frame, window, cx)
    }
}

/// Redraws only for a real change, so that setting the same value again
/// costs no GPU work.
fn replace_and_notify<T: PartialEq>(slot: &mut T, value: T, cx: &mut Context<Viewport>) {
    if *slot != value {
        *slot = value;
        cx.notify();
    }
}

/// Fills its parent.
impl Render for Viewport {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        viewport(cx.entity()).size_full()
    }
}

impl Focusable for Viewport {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// What a rendered frame depends on, apart from the scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub(crate) size: DeviceSize,
    /// Device pixels per logical pixel.
    pub(crate) scale_factor: f32,
    pub(crate) palette: Palette,
    pub(crate) appearance: Appearance,
    pub(crate) camera: Camera,
}

/// A size in physical pixels, never zero in either direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeviceSize {
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl DeviceSize {
    /// The pixels `size` covers at `scale_factor`, or `None` when that rounds
    /// to nothing.
    pub(crate) fn of(size: Size<Pixels>, scale_factor: f32) -> Option<Self> {
        let to_device = |length: Pixels| (f32::from(length) * scale_factor).round();
        let (width, height) = (to_device(size.width), to_device(size.height));
        (width >= 1. && height >= 1.).then(|| Self {
            width: width as u32,
            height: height as u32,
        })
    }

    #[cfg_attr(
        not(any(target_os = "linux", target_os = "freebsd")),
        expect(dead_code, reason = "only the wgpu backend reads it")
    )]
    pub(crate) fn aspect(&self) -> f32 {
        self.width as f32 / self.height as f32
    }
}

/// Renders `state` into the element's bounds. It paints the style's
/// background and border under the scene, and clips the scene to the style's
/// corner radii. Only the viewport's own `render` uses it: an element alone
/// isn't repainted inside a cached view when the viewport changes.
pub(crate) fn viewport(state: Entity<Viewport>) -> ViewportElement {
    ViewportElement {
        state,
        style: StyleRefinement::default(),
    }
}

pub(crate) struct ViewportElement {
    state: Entity<Viewport>,
    style: StyleRefinement,
}

pub(crate) struct ViewportLayout {
    style: Style,
    /// Shown instead of the scene where the window can't composite it.
    unsupported: Option<AnyElement>,
}

impl Styled for ViewportElement {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Element for ViewportElement {
    type RequestLayoutState = ViewportLayout;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        let mut unsupported =
            (!Backend::supports(window)).then(|| unsupported_message().into_any_element());
        let children = unsupported
            .as_mut()
            .map(|message| message.request_layout(window, cx));
        let layout_id = window.request_layout(style.clone(), children, cx);
        (layout_id, ViewportLayout { style, unsupported })
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        window.set_focus_handle(&self.state.read(cx).focus_handle, cx);
        if let Some(message) = &mut layout.unsupported {
            message.prepaint(window, cx);
        }
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_interaction(hitbox, window, cx);
        let corner_radii = layout.style.corner_radii.to_pixels(window.rem_size());
        layout.style.paint(bounds, window, cx, |window, cx| {
            if let Some(message) = &mut layout.unsupported {
                message.paint(window, cx);
                return;
            }
            let Some(size) = DeviceSize::of(bounds.size, window.scale_factor()) else {
                return;
            };
            let texture = self
                .state
                .update(cx, |viewport, cx| viewport.paint(size, window, cx));
            if let Some(texture) = texture {
                window.paint_external_texture(
                    bounds,
                    texture,
                    ExternalTextureOptions {
                        corner_radii,
                        ..ExternalTextureOptions::default()
                    },
                );
            }
        });
    }
}

impl ViewportElement {
    /// Focuses the viewport on click, moves its camera with the pointer, and
    /// runs its actions while it has focus.
    fn paint_interaction(&self, hitbox: &Hitbox, window: &mut Window, cx: &App) {
        let mut key_context = KeyContext::default();
        key_context.add(KEY_CONTEXT);
        window.set_key_context(key_context);
        self.on_press(hitbox.clone(), window, cx);
        self.on_pointer_move(hitbox.bounds.size.height, window);
        self.on_release(window);
        self.on_scroll(hitbox.clone(), window);
        self.on_action::<CycleShading>(window, Viewport::cycle_shading);
        self.on_action::<ToggleBackFaces>(window, Viewport::toggle_back_faces);
    }

    /// A press on the viewport focuses it and starts a drag.
    fn on_press(&self, hitbox: Hitbox, window: &mut Window, cx: &App) {
        let focus_handle = self.state.read(cx).focus_handle.clone();
        let state = self.state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                focus_handle.focus(window, cx);
                let drag = DragMode::for_press(event.button, event.modifiers).map(|mode| Drag {
                    mode,
                    position: event.position,
                });
                state.update(cx, |viewport, _| viewport.drag = drag);
            }
        });
    }

    /// Moves the camera while a drag is in progress, wherever the pointer is.
    fn on_pointer_move(&self, view_height: Pixels, window: &mut Window) {
        let state = self.state.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                state.update(cx, |viewport, cx| viewport.drag_to(event, view_height, cx));
            }
        });
    }

    fn on_release(&self, window: &mut Window) {
        let state = self.state.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                state.update(cx, |viewport, _| viewport.drag = None);
            }
        });
    }

    fn on_scroll(&self, hitbox: Hitbox, window: &mut Window) {
        let state = self.state.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                let delta = event.delta.pixel_delta(window.line_height());
                state.update(cx, |viewport, cx| {
                    let camera = navigation::camera_after_scroll(viewport.camera, delta.y);
                    viewport.set_camera(camera, cx);
                });
            }
        });
    }

    fn on_action<A: gpui::Action>(
        &self,
        window: &mut Window,
        run: fn(&mut Viewport, &mut Context<Viewport>),
    ) {
        let state = self.state.clone();
        window.on_action(TypeId::of::<A>(), move |_, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                state.update(cx, run);
            }
        });
    }
}

fn unsupported_message() -> impl IntoElement {
    div()
        .debug_selector(|| "gpu-viewport-unsupported".into())
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_4()
        .child(Label::new(UNSUPPORTED_MESSAGE).color(Color::Muted))
}

/// Where GPUI can't composite external textures, nothing renders.
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
mod unsupported_backend {
    use super::{Frame, Viewport};
    use gpui::{Context, ExternalTextureId, Window};

    #[derive(Default)]
    pub(crate) struct Backend;

    impl Backend {
        pub(crate) fn supports(_window: &Window) -> bool {
            false
        }

        pub(crate) fn submissions(&self) -> u64 {
            0
        }

        pub(crate) fn paint(
            _viewport: &mut Viewport,
            _frame: Frame,
            _window: &mut Window,
            _cx: &mut Context<Viewport>,
        ) -> Option<ExternalTextureId> {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, MouseButton, Point, TestAppContext, point, px, size};

    #[test]
    fn device_size_rounds_to_physical_pixels_and_refuses_empty_areas() {
        assert_eq!(
            DeviceSize::of(size(px(100.3), px(50.)), 2.),
            Some(DeviceSize {
                width: 201,
                height: 100
            })
        );
        assert_eq!(
            DeviceSize::of(size(px(0.4), px(0.4)), 1.5),
            Some(DeviceSize {
                width: 1,
                height: 1
            })
        );
        assert_eq!(DeviceSize::of(size(px(0.2), px(100.)), 2.), None);
        assert_eq!(DeviceSize::of(size(px(100.), px(0.)), 2.), None);
    }

    struct TestView(Entity<Viewport>);

    impl Render for TestView {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(viewport(self.0.clone()).size_full())
        }
    }

    pub(crate) fn init_test(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let store = settings::SettingsStore::test(cx);
            cx.set_global(store);
            theme_settings::init(theme::LoadThemes::JustBase, cx);
        });
    }

    #[gpui::test]
    fn windows_without_an_external_texture_host_show_a_message(cx: &mut TestAppContext) {
        init_test(cx);
        let state = cx.new(|cx| Viewport::new(Scene::new(), Camera::default(), cx));
        let (_view, cx) = cx.add_window_view(|_, _| TestView(state.clone()));
        cx.run_until_parked();

        assert!(cx.debug_bounds("gpu-viewport-unsupported").is_some());
        assert_eq!(state.read_with(cx, |state, _| state.gpu_submissions()), 0);
    }

    #[gpui::test]
    fn actions_reach_the_viewport_once_a_click_focuses_it(cx: &mut TestAppContext) {
        init_test(cx);
        let state = cx.new(|cx| Viewport::new(Scene::new(), Camera::default(), cx));
        let (_view, cx) = cx.add_window_view(|_, _| TestView(state.clone()));
        cx.run_until_parked();

        cx.dispatch_action(CycleShading);
        assert_eq!(
            state.read_with(cx, |state, _| state.appearance()),
            Appearance::default()
        );

        let bounds = cx
            .debug_bounds("gpu-viewport-unsupported")
            .expect("the viewport is laid out");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.dispatch_action(CycleShading);
        cx.dispatch_action(ToggleBackFaces);

        assert_eq!(
            state.read_with(cx, |state, _| state.appearance()),
            Appearance {
                shading: Shading::SolidWithEdges,
                show_back_faces: false,
                ..Appearance::default()
            }
        );
    }

    fn open_test_viewport(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Viewport>,
        Point<Pixels>,
        &mut gpui::VisualTestContext,
    ) {
        init_test(cx);
        let state = cx.new(|cx| Viewport::new(Scene::new(), Camera::default(), cx));
        let (_view, cx) = cx.add_window_view(|_, _| TestView(state.clone()));
        cx.run_until_parked();
        let centre = cx
            .debug_bounds("gpu-viewport-unsupported")
            .expect("the viewport is laid out")
            .center();
        (state, centre, cx)
    }

    fn drag(
        cx: &mut gpui::VisualTestContext,
        from: Point<Pixels>,
        by: Point<Pixels>,
        button: MouseButton,
        modifiers: Modifiers,
    ) {
        cx.simulate_mouse_down(from, button, modifiers);
        cx.simulate_mouse_move(from + by, button, modifiers);
        cx.simulate_mouse_up(from + by, button, modifiers);
    }

    #[gpui::test]
    fn a_left_drag_orbits_around_the_target(cx: &mut TestAppContext) {
        let (state, centre, cx) = open_test_viewport(cx);

        drag(
            cx,
            centre,
            point(px(40.), px(0.)),
            MouseButton::Left,
            Modifiers::none(),
        );

        let camera = state.read_with(cx, |state, _| state.camera());
        assert_ne!(camera.eye(), Camera::default().eye());
        assert!((camera.screen_axes().1 - Camera::default().screen_axes().1).length() < 1e-5);
        assert_eq!(camera.target, Camera::default().target);
    }

    #[gpui::test]
    fn right_middle_and_shift_left_drags_pan(cx: &mut TestAppContext) {
        let (state, centre, cx) = open_test_viewport(cx);

        for (button, modifiers) in [
            (MouseButton::Right, Modifiers::none()),
            (MouseButton::Middle, Modifiers::none()),
            (MouseButton::Left, Modifiers::shift()),
        ] {
            state.update(cx, |state, cx| state.set_camera(Camera::default(), cx));
            drag(cx, centre, point(px(10.), px(20.)), button, modifiers);

            let camera = state.read_with(cx, |state, _| state.camera());
            assert_ne!(camera.target, Camera::default().target, "{button:?}");
            assert_eq!(
                camera.orientation,
                Camera::default().orientation,
                "{button:?}"
            );
        }
    }

    #[gpui::test]
    fn moving_after_the_button_is_released_changes_nothing(cx: &mut TestAppContext) {
        let (state, centre, cx) = open_test_viewport(cx);
        drag(
            cx,
            centre,
            point(px(40.), px(0.)),
            MouseButton::Left,
            Modifiers::none(),
        );
        let after_drag = state.read_with(cx, |state, _| state.camera());

        cx.simulate_mouse_move(centre, None, Modifiers::none());

        assert_eq!(state.read_with(cx, |state, _| state.camera()), after_drag);
    }

    #[gpui::test]
    fn a_release_outside_the_window_ends_the_drag(cx: &mut TestAppContext) {
        let (state, centre, cx) = open_test_viewport(cx);
        cx.simulate_mouse_down(centre, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(centre, None, Modifiers::none());

        cx.simulate_mouse_move(
            centre + point(px(40.), px(0.)),
            MouseButton::Left,
            Modifiers::none(),
        );

        assert_eq!(
            state.read_with(cx, |state, _| state.camera()),
            Camera::default()
        );
    }

    #[gpui::test]
    fn back_and_forward_buttons_do_not_drag(cx: &mut TestAppContext) {
        let (state, centre, cx) = open_test_viewport(cx);
        let back = MouseButton::Navigate(gpui::NavigationDirection::Back);

        drag(cx, centre, point(px(40.), px(10.)), back, Modifiers::none());

        assert_eq!(
            state.read_with(cx, |state, _| state.camera()),
            Camera::default()
        );
    }

    #[gpui::test]
    fn scrolling_up_zooms_in_and_down_zooms_out(cx: &mut TestAppContext) {
        let (state, centre, cx) = open_test_viewport(cx);
        let scroll = |cx: &mut gpui::VisualTestContext, lines: f32| {
            cx.simulate_event(gpui::ScrollEvent {
                position: centre,
                delta: gpui::ScrollDelta::Lines(point(0., lines)),
                ..Default::default()
            })
        };

        scroll(cx, 1.);
        let zoomed_in = state.read_with(cx, |state, _| state.camera());
        scroll(cx, -1.);
        let back = state.read_with(cx, |state, _| state.camera());

        assert!(zoomed_in.distance < Camera::default().distance);
        assert!((back.distance - Camera::default().distance).abs() < 1e-4);
    }
}
