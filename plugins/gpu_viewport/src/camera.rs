use glam::{Mat4, Vec3, Vec4};

use crate::Aabb;

/// An orbit camera around `target`, with Z up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: Vec3,
    pub distance: f32,
    /// Radians around Z, from the X axis.
    pub yaw: f32,
    /// Radians above the XY plane.
    pub pitch: f32,
    /// Radians.
    pub vertical_fov: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            distance: 10.,
            yaw: -std::f32::consts::FRAC_PI_4,
            pitch: 35_f32.to_radians(),
            vertical_fov: 45_f32.to_radians(),
        }
    }
}

impl Camera {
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
        let direction = Vec3::new(
            self.pitch.cos() * self.yaw.cos(),
            self.pitch.cos() * self.yaw.sin(),
            self.pitch.sin(),
        );
        self.target + direction * self.distance
    }

    /// Maps world space to wgpu clip space (depth 0 to 1) for a viewport of
    /// `aspect` (width over height).
    pub fn clip_from_world(&self, aspect: f32) -> Mat4 {
        let near = self.distance / 100.;
        let far = self.distance * 100.;
        Mat4::perspective_rh(self.vertical_fov, aspect, near, far)
            * Mat4::look_at_rh(self.eye(), self.target, Vec3::Z)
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
        let sideways = towards_eye.cross(Vec3::Z).normalize();
        assert!(
            !frustum.intersects(cube_at(camera.target + sideways * 100.)),
            "far to the side"
        );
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
}
