//! What the pointer does to the camera.

use glam::Vec2;
use gpui::{Modifiers, MouseButton, Pixels, Point};

use crate::Camera;

/// Radians the camera turns per pixel of drag.
const ORBIT_PER_PIXEL: f32 = 0.5 * std::f32::consts::PI / 180.;

/// How fast the wheel zooms: one 20-pixel notch changes the distance by
/// about a fifth.
const ZOOM_PER_PIXEL: f32 = 0.01;

/// What a drag does, chosen by the button that started it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DragMode {
    Orbit,
    Pan,
}

impl DragMode {
    /// Left drag orbits; right, middle and shift + left drags pan.
    pub(crate) fn for_press(button: MouseButton, modifiers: Modifiers) -> Option<Self> {
        match button {
            MouseButton::Left if modifiers.shift => Some(Self::Pan),
            MouseButton::Left => Some(Self::Orbit),
            MouseButton::Right | MouseButton::Middle => Some(Self::Pan),
            MouseButton::Navigate(_) => None,
        }
    }
}

/// A drag in progress: its mode and where the pointer was last seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Drag {
    pub(crate) mode: DragMode,
    pub(crate) position: Point<Pixels>,
}

impl Drag {
    /// The camera after the pointer moved from the drag's last position to
    /// `position`, in a view `view_height` pixels tall.
    pub(crate) fn camera_after_move(
        &self,
        camera: Camera,
        position: Point<Pixels>,
        view_height: Pixels,
    ) -> Camera {
        let delta = position - self.position;
        let delta = Vec2::new(f32::from(delta.x), f32::from(delta.y));
        match self.mode {
            DragMode::Orbit => camera.orbit(-delta.x * ORBIT_PER_PIXEL, delta.y * ORBIT_PER_PIXEL),
            DragMode::Pan => camera.pan(delta, f32::from(view_height)),
        }
    }
}

/// The camera after scrolling `delta_y` pixels: up (positive) zooms in.
pub(crate) fn camera_after_scroll(camera: Camera, delta_y: Pixels) -> Camera {
    camera.zoom((-f32::from(delta_y) * ZOOM_PER_PIXEL).exp())
}
