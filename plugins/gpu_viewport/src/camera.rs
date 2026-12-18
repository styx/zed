use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};

use crate::Aabb;

/// An orbit camera around `target`. It turns freely, over the poles too, so
/// "up" on screen is part of its orientation rather than always world Z.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: Vec3,
    pub distance: f32,
    /// Turns the camera's own axes (x right, y up, z from the target towards
    /// the eye) into world axes.
    pub orientation: Quat,
    /// Radians.
    pub vertical_fov: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            distance: 10.,
            orientation: Self::orientation_at(-std::f32::consts::FRAC_PI_4, 35_f32.to_radians()),
            vertical_fov: 45_f32.to_radians(),
        }
    }
}

impl Camera {
    /// The orientation that looks at the target from `yaw` radians around
    /// world Z (from the X axis) and `pitch` radians above the XY plane, with
    /// world Z pointing up on screen.
    pub fn orientation_at(yaw: f32, pitch: f32) -> Quat {
        // Looking from +X towards the target: right is +Y, up is +Z.
        let from_x = Quat::from_mat3(&Mat3::from_cols(Vec3::Y, Vec3::Z, Vec3::X));
        Quat::from_rotation_z(yaw) * Quat::from_rotation_y(-pitch) * from_x
    }

    /// The default view, moved back far enough that all of `bounds` shows at
    /// any aspect ratio of at least 1.
    pub fn framing(bounds: Aabb) -> Self {
        let camera = Self::default();
        let radius = ((bounds.max - bounds.min).length() / 2.).max(f32::EPSILON);
        Self {
            target: bounds.center(),
            distance: radius / (camera.vertical_fov / 2.).sin(),
            ..camera
        }
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.orientation * Vec3::Z * self.distance
    }

    /// The world directions that point right and up on screen.
    pub fn screen_axes(&self) -> (Vec3, Vec3) {
        (self.orientation * Vec3::X, self.orientation * Vec3::Y)
    }

    /// Turns the camera around its target, about its own axes: `across`
    /// radians towards its right and `up` radians towards its top. There are
    /// no stops: carrying on upwards goes over the top and down the far side.
    pub fn orbit(self, across: f32, up: f32) -> Self {
        let turn = Quat::from_rotation_y(across) * Quat::from_rotation_x(-up);
        Self {
            orientation: (self.orientation * turn).normalize(),
            ..self
        }
    }

    /// Moves the camera and its target across the view so that the target
    /// follows a pointer drag of `drag` pixels (x right, y down) in a view
    /// `view_height` pixels tall.
    pub fn pan(self, drag: Vec2, view_height: f32) -> Self {
        let (right, up) = self.screen_axes();
        let world_per_pixel = 2. * self.distance * (self.vertical_fov / 2.).tan() / view_height;
        Self {
            target: self.target + (up * drag.y - right * drag.x) * world_per_pixel,
            ..self
        }
    }

    /// Moves the camera towards its target (`factor` under 1) or away from
    /// it (over 1).
    pub fn zoom(self, factor: f32) -> Self {
        Self {
            distance: self.distance * factor,
            ..self
        }
    }

    /// Maps world space to wgpu clip space (depth 0 to 1) for a viewport of
    /// `aspect` (width over height).
    pub fn clip_from_world(&self, aspect: f32) -> Mat4 {
        let near = self.distance / 100.;
        let far = self.distance * 100.;
        Mat4::perspective_rh(self.vertical_fov, aspect, near, far)
            * Mat4::look_at_rh(self.eye(), self.target, self.screen_axes().1)
    }
}

/// The space a camera sees, as six planes whose positive sides face inwards.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(any(target_os = "linux", target_os = "freebsd")),
    expect(dead_code, reason = "only the wgpu backend reads it")
)]
pub(crate) struct Frustum {
    planes: [Vec4; 6],
}

#[cfg_attr(
    not(any(target_os = "linux", target_os = "freebsd")),
    expect(dead_code, reason = "only the wgpu backend reads it")
)]
impl Frustum {
    /// The frustum of a wgpu clip transform (depth 0 to 1).
    pub(crate) fn of(clip_from_world: Mat4) -> Self {
        let [x, y, z, w] = [0, 1, 2, 3].map(|row| clip_from_world.row(row));
        Self {
            planes: [w + x, w - x, w + y, w - y, z, w - z],
        }
    }

    /// Whether any of `bounds` may be in view. Conservative: a box near a
    /// frustum corner can pass without being visible.
    pub(crate) fn intersects(&self, bounds: Aabb) -> bool {
        self.planes.iter().all(|plane| {
            let normal = plane.truncate();
            let farthest_inwards = Vec3::select(normal.cmpge(Vec3::ZERO), bounds.max, bounds.min);
            normal.dot(farthest_inwards) + plane.w >= 0.
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frustum_keeps_what_the_camera_sees_and_culls_the_rest() {
        let camera = Camera::default();
        let frustum = Frustum::of(camera.clip_from_world(1.5));
        let cube_at = |center: Vec3| Aabb {
            min: center - Vec3::splat(0.5),
            max: center + Vec3::splat(0.5),
        };
        let towards_eye = (camera.eye() - camera.target).normalize();

        assert!(frustum.intersects(cube_at(camera.target)));
        assert!(
            frustum.intersects(Aabb {
                min: Vec3::splat(-1000.),
                max: Vec3::splat(1000.),
            }),
            "a box around the eye"
        );
        assert!(
            !frustum.intersects(cube_at(camera.eye() + towards_eye * 5.)),
            "behind the eye"
        );
        assert!(
            !frustum.intersects(cube_at(camera.target - towards_eye * 5000.)),
            "past the far plane"
        );
        let (right, up) = camera.screen_axes();
        assert!(
            !frustum.intersects(cube_at(camera.target + right * 100.)),
            "far to the right"
        );
        assert!(
            !frustum.intersects(cube_at(camera.target - right * 100.)),
            "far to the left"
        );
        assert!(
            !frustum.intersects(cube_at(camera.target + up * 100.)),
            "far above"
        );
        assert!(
            !frustum.intersects(cube_at(camera.target - up * 100.)),
            "far below"
        );
    }

    #[test]
    fn a_box_touching_the_frustum_counts_as_in_view() {
        let frustum = Frustum::of(Mat4::IDENTITY);
        let point = |x, y, z| Aabb {
            min: Vec3::new(x, y, z),
            max: Vec3::new(x, y, z),
        };

        assert!(frustum.intersects(point(-1., 0., 0.5)));
        assert!(frustum.intersects(point(0., 1., 0.)));
        assert!(!frustum.intersects(point(0., 1.5, 0.5)));
    }

    fn in_clip_space(clip_from_world: Mat4, point: Vec3) -> bool {
        let clip = clip_from_world.project_point3(point);
        (-1. ..=1.).contains(&clip.x)
            && (-1. ..=1.).contains(&clip.y)
            && (0. ..=1.).contains(&clip.z)
    }

    #[test]
    fn framing_shows_the_whole_box_at_square_and_wide_aspects() {
        let bounds = Aabb {
            min: Vec3::new(-3., 10., 0.),
            max: Vec3::new(5., 12., 40.),
        };
        let camera = Camera::framing(bounds);

        for aspect in [1., 16. / 9., 4.] {
            let clip_from_world = camera.clip_from_world(aspect);
            for corner in bounds.corners() {
                assert!(
                    in_clip_space(clip_from_world, corner),
                    "{corner} is outside the view at aspect {aspect}"
                );
            }
        }
    }

    #[test]
    fn the_target_projects_to_the_centre() {
        let camera = Camera {
            target: Vec3::new(1., 2., 3.),
            ..Camera::default()
        };

        let clip = camera.clip_from_world(1.5).project_point3(camera.target);

        assert!(clip.x.abs() < 1e-5 && clip.y.abs() < 1e-5, "{clip}");
        assert!((0. ..1.).contains(&clip.z));
    }

    #[test]
    fn the_eye_is_distance_away_from_the_target_and_above_it_for_positive_pitch() {
        let camera = Camera::default();
        let eye = camera.eye();

        assert!((eye.distance(camera.target) - camera.distance).abs() < 1e-4);
        assert!(eye.z > camera.target.z);
    }

    #[test]
    fn framing_a_point_still_gives_a_usable_camera() {
        let camera = Camera::framing(Aabb {
            min: Vec3::ONE,
            max: Vec3::ONE,
        });

        assert!(camera.distance > 0.);
        assert!(camera.clip_from_world(1.).is_finite());
    }

    #[test]
    fn orbiting_there_and_back_returns_to_the_same_view() {
        let start = Camera::default();
        let mut camera = start;
        for _ in 0..1000 {
            camera = camera.orbit(0.3, -0.2).orbit(0., 0.2).orbit(-0.3, 0.);
        }

        assert_near(camera.eye(), start.eye());
        assert_near(camera.screen_axes().1, start.screen_axes().1);
        assert!((camera.orientation.length() - 1.).abs() < 1e-5);
        assert_eq!(camera.target, start.target);
        assert_eq!(camera.distance, start.distance);
    }

    #[test]
    fn orbiting_across_turns_around_the_screen_up_axis() {
        let start = Camera::default();
        let camera = start.orbit(std::f32::consts::FRAC_PI_2, 0.);

        let (right, up) = start.screen_axes();
        assert_near(camera.eye(), start.target + right * start.distance);
        assert_near(camera.screen_axes().1, up);
    }

    #[test]
    fn orbiting_up_raises_the_eye() {
        let start = Camera::default();

        assert!(start.orbit(0., 0.1).eye().z > start.eye().z);
        assert!(start.orbit(0., -0.1).eye().z < start.eye().z);
    }

    #[test]
    fn angles_place_the_eye_on_a_sphere_with_z_up_on_screen() {
        for (yaw, pitch) in [
            (0., 0.),
            (1., 0.5),
            (-2., -1.2),
            (0.3, std::f32::consts::FRAC_PI_2),
        ] {
            let camera = Camera {
                orientation: Camera::orientation_at(yaw, pitch),
                ..Camera::default()
            };
            let expected = Vec3::new(
                pitch.cos() * yaw.cos(),
                pitch.cos() * yaw.sin(),
                pitch.sin(),
            ) * camera.distance;

            assert_near(camera.eye(), expected);
            assert!(
                camera.screen_axes().1.z >= 0. && camera.screen_axes().0.z.abs() < 1e-5,
                "{yaw} {pitch}"
            );
            assert!(camera.clip_from_world(1.).is_finite());
        }
    }

    fn assert_near(actual: Vec3, expected: Vec3) {
        assert!(actual.distance(expected) < 1e-3, "{actual} != {expected}");
    }

    #[test]
    fn orbiting_up_carries_on_over_the_top() {
        let start = Camera::default();
        let mut camera = start;
        for _ in 0..18 {
            camera = camera.orbit(0., 10_f32.to_radians());
        }

        assert_near(camera.eye(), 2. * start.target - start.eye());
    }

    #[test]
    fn a_full_turn_up_or_across_returns_to_the_start() {
        let start = Camera::default();
        let (mut up, mut across) = (start, start);
        for _ in 0..36 {
            up = up.orbit(0., 10_f32.to_radians());
            across = across.orbit(10_f32.to_radians(), 0.);
        }

        assert_near(up.eye(), start.eye());
        assert_near(across.eye(), start.eye());
        assert_near(
            up.clip_from_world(1.).project_point3(Vec3::Z),
            start.clip_from_world(1.).project_point3(Vec3::Z),
        );
    }

    #[test]
    fn panning_moves_the_target_with_the_pointer() {
        let camera = Camera::default();
        let (width, height) = (300., 200.);
        let drag = glam::Vec2::new(30., -20.);

        let panned = camera.pan(drag, height);
        let clip = panned
            .clip_from_world(width / height)
            .project_point3(camera.target);
        let on_screen = glam::Vec2::new((clip.x + 1.) / 2. * width, (1. - clip.y) / 2. * height);

        let expected = glam::Vec2::new(width / 2., height / 2.) + drag;
        assert!(
            on_screen.distance(expected) < 0.01,
            "{on_screen} != {expected}"
        );
        assert_eq!(panned.distance, camera.distance);
        assert_eq!(panned.orientation, camera.orientation);
    }

    #[test]
    fn zooming_scales_the_distance_and_keeps_the_target() {
        let camera = Camera::default();

        assert_eq!(camera.zoom(0.5).distance, camera.distance * 0.5);
        assert_eq!(camera.zoom(2.).distance, camera.distance * 2.);
        assert_eq!(camera.zoom(0.5).target, camera.target);
    }
}
