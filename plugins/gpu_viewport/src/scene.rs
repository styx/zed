use std::{collections::BTreeMap, sync::Arc};

use glam::{Mat4, Vec3};

/// Names a mesh in one [`Scene`]. Handles are never reused, so a handle to a
/// removed mesh can't name a newer one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeshHandle(u64);

/// Triangle mesh geometry, as a caller hands it to a [`Scene`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    /// One per position.
    pub normals: Option<Vec<[f32; 3]>>,
    /// Linear RGBA, one per position.
    pub colors: Option<Vec<[f32; 4]>>,
    /// Three per triangle, each less than `positions.len()`.
    pub indices: Vec<u32>,
    pub feature_edges: Option<Vec<[u32; 2]>>,
    /// Caller-defined id per triangle, returned by picking (ZSCAD-024).
    pub triangle_ids: Option<Vec<u32>>,
}

impl MeshData {
    /// The bytes a GPU copy of this mesh takes, at most: its attributes and
    /// as many feature edges as it can have.
    pub fn gpu_size(&self) -> u64 {
        let length = |attribute: Option<usize>| attribute.unwrap_or(0);
        let edges = match &self.feature_edges {
            Some(edges) => edges.len(),
            None => self.indices.len(),
        };
        (size_of_val(self.positions.as_slice())
            + length(self.normals.as_ref().map(Vec::len)) * size_of::<[f32; 3]>()
            + length(self.colors.as_ref().map(Vec::len)) * size_of::<[f32; 4]>()
            + size_of_val(self.indices.as_slice())
            + edges * size_of::<[u32; 2]>()) as u64
    }

    fn validate(&self) -> Result<(), InvalidMesh> {
        let vertex_count = self.positions.len();
        if !self.indices.len().is_multiple_of(3) {
            return Err(InvalidMesh::PartialTriangle(self.indices.len()));
        }
        let edge_indices = self.feature_edges.iter().flatten().flatten();
        if let Some(&index) = self
            .indices
            .iter()
            .chain(edge_indices)
            .find(|index| **index as usize >= vertex_count)
        {
            return Err(InvalidMesh::IndexOutOfRange {
                index,
                vertex_count,
            });
        }
        let lengths = [
            ("normals", self.normals.as_ref().map(Vec::len), vertex_count),
            ("colors", self.colors.as_ref().map(Vec::len), vertex_count),
            (
                "triangle_ids",
                self.triangle_ids.as_ref().map(Vec::len),
                self.indices.len() / 3,
            ),
        ];
        for (attribute, actual, expected) in lengths {
            if let Some(actual) = actual
                && actual != expected
            {
                return Err(InvalidMesh::AttributeLength {
                    attribute,
                    expected,
                    actual,
                });
            }
        }
        if self
            .positions
            .iter()
            .flatten()
            .any(|value| !value.is_finite())
        {
            return Err(InvalidMesh::NonFinitePosition);
        }
        Ok(())
    }

    fn bounds(&self) -> Option<Aabb> {
        Aabb::enclosing(self.positions.iter().copied().map(Vec3::from))
    }
}

/// Why a [`Scene`] refused a [`MeshData`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidMesh {
    #[error("{0} indices don't make whole triangles")]
    PartialTriangle(usize),
    #[error("index {index} is out of range for {vertex_count} vertices")]
    IndexOutOfRange { index: u32, vertex_count: usize },
    #[error("{attribute} has {actual} entries, expected {expected}")]
    AttributeLength {
        attribute: &'static str,
        expected: usize,
        actual: usize,
    },
    #[error("a position is NaN or infinite")]
    NonFinitePosition,
}

/// Why a [`Scene`] refused a change.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SceneError {
    #[error("the scene has no mesh {0:?}")]
    UnknownMesh(MeshHandle),
    #[error(transparent)]
    InvalidMesh(#[from] InvalidMesh),
}

/// How a mesh is placed and drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    pub transform: Mat4,
    /// Linear RGBA, multiplied with the mesh's vertex colours. `None` draws
    /// the vertex colours as they are, or the theme's model colour when the
    /// mesh has none. An alpha under 1 makes the mesh see-through.
    pub color: Option<[f32; 4]>,
    pub visible: bool,
}

impl Default for Instance {
    fn default() -> Self {
        Self {
            transform: Mat4::IDENTITY,
            color: None,
            visible: true,
        }
    }
}

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// The smallest box around `points`, or `None` when there are none.
    pub fn enclosing(points: impl IntoIterator<Item = Vec3>) -> Option<Self> {
        points.into_iter().fold(None, |bounds, point| {
            Some(match bounds {
                None => Aabb {
                    min: point,
                    max: point,
                },
                Some(bounds) => Aabb {
                    min: bounds.min.min(point),
                    max: bounds.max.max(point),
                },
            })
        })
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) / 2.
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let (min, max) = (self.min, self.max);
        [
            min,
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(min.x, max.y, max.z),
            max,
        ]
    }

    fn transformed(&self, transform: &Mat4) -> Option<Aabb> {
        Aabb::enclosing(
            self.corners()
                .into_iter()
                .map(|corner| transform.transform_point3(corner)),
        )
    }
}

/// The 3D content of a viewport: meshes and how each is placed.
///
/// Every change bumps [`Scene::revision`], which is how the viewport knows it
/// has to render again.
pub struct Scene {
    meshes: BTreeMap<MeshHandle, SceneMesh>,
    next_handle: u64,
    next_geometry_revision: u64,
    revision: u64,
    retain_mesh_data: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            meshes: BTreeMap::new(),
            next_handle: 0,
            next_geometry_revision: 0,
            revision: 0,
            retain_mesh_data: true,
        }
    }
}

pub(crate) struct SceneMesh {
    pub(crate) geometry: Geometry,
    pub(crate) instance: Instance,
}

impl SceneMesh {
    /// The box around the mesh where its instance places it, or `None` for
    /// a mesh without vertices.
    pub(crate) fn world_bounds(&self) -> Option<Aabb> {
        self.geometry.bounds?.transformed(&self.instance.transform)
    }
}

#[cfg_attr(
    not(any(target_os = "linux", target_os = "freebsd")),
    expect(dead_code, reason = "only the wgpu backend reads it")
)]
pub(crate) struct Geometry {
    /// Unique across the scene's lifetime; the GPU copy is current when its
    /// revision matches.
    pub(crate) revision: u64,
    bounds: Option<Aabb>,
    /// `None` once the GPU has a copy and the scene doesn't retain data.
    pub(crate) data: Option<Arc<MeshData>>,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_mesh(&mut self, mesh: MeshData) -> Result<MeshHandle, InvalidMesh> {
        let geometry = self.geometry(mesh)?;
        let handle = MeshHandle(self.next_handle);
        self.next_handle += 1;
        self.meshes.insert(
            handle,
            SceneMesh {
                geometry,
                instance: Instance::default(),
            },
        );
        self.revision += 1;
        Ok(handle)
    }

    pub fn update_mesh(&mut self, handle: MeshHandle, mesh: MeshData) -> Result<(), SceneError> {
        if !self.meshes.contains_key(&handle) {
            return Err(SceneError::UnknownMesh(handle));
        }
        let geometry = self.geometry(mesh)?;
        if let Some(scene_mesh) = self.meshes.get_mut(&handle) {
            scene_mesh.geometry = geometry;
        }
        self.revision += 1;
        Ok(())
    }

    /// Removes the mesh, and returns whether the scene had it.
    pub fn remove_mesh(&mut self, handle: MeshHandle) -> bool {
        let removed = self.meshes.remove(&handle).is_some();
        if removed {
            self.revision += 1;
        }
        removed
    }

    pub fn set_instance(
        &mut self,
        handle: MeshHandle,
        instance: Instance,
    ) -> Result<(), SceneError> {
        let scene_mesh = self
            .meshes
            .get_mut(&handle)
            .ok_or(SceneError::UnknownMesh(handle))?;
        if scene_mesh.instance != instance {
            scene_mesh.instance = instance;
            self.revision += 1;
        }
        Ok(())
    }

    pub fn instance(&self, handle: MeshHandle) -> Option<Instance> {
        self.meshes.get(&handle).map(|mesh| mesh.instance)
    }

    pub fn contains(&self, handle: MeshHandle) -> bool {
        self.meshes.contains_key(&handle)
    }

    pub fn len(&self) -> usize {
        self.meshes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }

    /// The world-space box around every visible mesh, or `None` when nothing
    /// is visible.
    pub fn bounds(&self) -> Option<Aabb> {
        let corners = self
            .meshes
            .values()
            .filter(|mesh| mesh.instance.visible)
            .filter_map(SceneMesh::world_bounds)
            .flat_map(|bounds| [bounds.min, bounds.max]);
        Aabb::enclosing(corners)
    }

    /// Whether the scene keeps each mesh's [`MeshData`] after the GPU has a
    /// copy, so that it can upload it again after the GPU device is lost.
    /// On by default; turning it off saves memory, but a lost device then
    /// leaves the viewport empty until the meshes are updated.
    pub fn set_retain_mesh_data(&mut self, retain: bool) {
        self.retain_mesh_data = retain;
    }

    pub fn retains_mesh_data(&self) -> bool {
        self.retain_mesh_data
    }

    /// Changes whenever the scene changes in a way that can show.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "freebsd")),
        expect(dead_code, reason = "only the wgpu backend reads it")
    )]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    #[cfg_attr(
        not(any(target_os = "linux", target_os = "freebsd")),
        expect(dead_code, reason = "only the wgpu backend reads it")
    )]
    pub(crate) fn meshes(&self) -> impl Iterator<Item = (MeshHandle, &SceneMesh)> {
        self.meshes.iter().map(|(handle, mesh)| (*handle, mesh))
    }

    #[cfg_attr(
        not(any(target_os = "linux", target_os = "freebsd")),
        expect(dead_code, reason = "only the wgpu backend reads it")
    )]
    pub(crate) fn mesh(&self, handle: MeshHandle) -> Option<&SceneMesh> {
        self.meshes.get(&handle)
    }

    /// Tells the scene that the GPU holds `revision` of the mesh's geometry,
    /// so that it can drop its own copy unless it retains mesh data.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "freebsd")),
        expect(dead_code, reason = "only the wgpu backend reads it")
    )]
    pub(crate) fn uploaded(&mut self, handle: MeshHandle, revision: u64) {
        if self.retain_mesh_data {
            return;
        }
        if let Some(mesh) = self.meshes.get_mut(&handle)
            && mesh.geometry.revision == revision
        {
            mesh.geometry.data = None;
        }
    }

    fn geometry(&mut self, mesh: MeshData) -> Result<Geometry, InvalidMesh> {
        mesh.validate()?;
        let revision = self.next_geometry_revision;
        self.next_geometry_revision += 1;
        Ok(Geometry {
            revision,
            bounds: mesh.bounds(),
            data: Some(Arc::new(mesh)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn triangle() -> MeshData {
        MeshData {
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 2., 0.]],
            indices: vec![0, 1, 2],
            ..MeshData::default()
        }
    }

    #[test]
    fn inserted_meshes_get_distinct_handles_with_default_instances() {
        let mut scene = Scene::new();
        let first = scene.insert_mesh(triangle()).unwrap();
        let second = scene.insert_mesh(triangle()).unwrap();

        assert_ne!(first, second);
        assert_eq!(scene.len(), 2);
        assert_eq!(scene.instance(first), Some(Instance::default()));
    }

    #[test]
    fn a_removed_handle_is_gone_for_good() {
        let mut scene = Scene::new();
        let removed = scene.insert_mesh(triangle()).unwrap();

        assert!(scene.remove_mesh(removed));
        assert!(!scene.remove_mesh(removed));
        let newer = scene.insert_mesh(triangle()).unwrap();

        assert_ne!(newer, removed);
        assert!(!scene.contains(removed));
        assert_eq!(
            scene.update_mesh(removed, triangle()),
            Err(SceneError::UnknownMesh(removed))
        );
        assert_eq!(
            scene.set_instance(removed, Instance::default()),
            Err(SceneError::UnknownMesh(removed))
        );
        assert_eq!(scene.len(), 1);
    }

    #[test]
    fn every_visible_change_bumps_the_revision_and_nothing_else_does() {
        let mut scene = Scene::new();
        let mut revision = scene.revision();
        let mut changed = |scene: &Scene| {
            let previous = std::mem::replace(&mut revision, scene.revision());
            previous != scene.revision()
        };

        let handle = scene.insert_mesh(triangle()).unwrap();
        assert!(changed(&scene), "insert");
        scene.update_mesh(handle, triangle()).unwrap();
        assert!(changed(&scene), "update");
        let hidden = Instance {
            visible: false,
            ..Instance::default()
        };
        scene.set_instance(handle, hidden).unwrap();
        assert!(changed(&scene), "new instance");
        scene.set_instance(handle, hidden).unwrap();
        assert!(!changed(&scene), "same instance");
        scene
            .insert_mesh(MeshData {
                indices: vec![0],
                ..triangle()
            })
            .unwrap_err();
        assert!(!changed(&scene), "refused mesh");
        scene.remove_mesh(handle);
        assert!(changed(&scene), "remove");
        scene.remove_mesh(handle);
        assert!(!changed(&scene), "remove again");
    }

    #[test]
    fn updating_a_mesh_gives_its_geometry_a_new_revision() {
        let mut scene = Scene::new();
        let handle = scene.insert_mesh(triangle()).unwrap();
        let before = scene.mesh(handle).unwrap().geometry.revision;

        scene.update_mesh(handle, triangle()).unwrap();

        assert_ne!(scene.mesh(handle).unwrap().geometry.revision, before);
    }

    #[test]
    fn meshes_are_checked_where_they_come_in() {
        let cases = [
            (
                MeshData {
                    indices: vec![0, 1],
                    ..triangle()
                },
                InvalidMesh::PartialTriangle(2),
            ),
            (
                MeshData {
                    indices: vec![0, 1, 3],
                    ..triangle()
                },
                InvalidMesh::IndexOutOfRange {
                    index: 3,
                    vertex_count: 3,
                },
            ),
            (
                MeshData {
                    feature_edges: Some(vec![[0, 7]]),
                    ..triangle()
                },
                InvalidMesh::IndexOutOfRange {
                    index: 7,
                    vertex_count: 3,
                },
            ),
            (
                MeshData {
                    normals: Some(vec![[0., 0., 1.]]),
                    ..triangle()
                },
                InvalidMesh::AttributeLength {
                    attribute: "normals",
                    expected: 3,
                    actual: 1,
                },
            ),
            (
                MeshData {
                    colors: Some(vec![[1.; 4]; 4]),
                    ..triangle()
                },
                InvalidMesh::AttributeLength {
                    attribute: "colors",
                    expected: 3,
                    actual: 4,
                },
            ),
            (
                MeshData {
                    triangle_ids: Some(vec![]),
                    ..triangle()
                },
                InvalidMesh::AttributeLength {
                    attribute: "triangle_ids",
                    expected: 1,
                    actual: 0,
                },
            ),
            (
                MeshData {
                    positions: vec![[0., 0., 0.], [f32::NAN, 0., 0.], [0., 1., 0.]],
                    ..triangle()
                },
                InvalidMesh::NonFinitePosition,
            ),
        ];
        for (mesh, expected) in cases {
            let mut scene = Scene::new();
            assert_eq!(scene.insert_mesh(mesh.clone()), Err(expected.clone()));
            let handle = scene.insert_mesh(triangle()).unwrap();
            assert_eq!(
                scene.update_mesh(handle, mesh),
                Err(SceneError::InvalidMesh(expected))
            );
        }
    }

    #[test]
    fn complete_meshes_are_accepted() {
        let mesh = MeshData {
            normals: Some(vec![[0., 0., 1.]; 3]),
            colors: Some(vec![[1.; 4]; 3]),
            feature_edges: Some(vec![[0, 1], [1, 2]]),
            triangle_ids: Some(vec![42]),
            ..triangle()
        };

        assert!(Scene::new().insert_mesh(mesh).is_ok());
        assert!(Scene::new().insert_mesh(MeshData::default()).is_ok());
    }

    #[test]
    fn bounds_cover_visible_meshes_where_they_are_placed() {
        let mut scene = Scene::new();
        assert_eq!(scene.bounds(), None);

        let moved = scene.insert_mesh(triangle()).unwrap();
        scene
            .set_instance(
                moved,
                Instance {
                    transform: Mat4::from_translation(Vec3::new(10., 0., 0.)),
                    ..Instance::default()
                },
            )
            .unwrap();
        let hidden = scene.insert_mesh(triangle()).unwrap();
        scene
            .set_instance(
                hidden,
                Instance {
                    transform: Mat4::from_translation(Vec3::new(-50., 0., 0.)),
                    visible: false,
                    ..Instance::default()
                },
            )
            .unwrap();
        scene.insert_mesh(MeshData::default()).unwrap();

        assert_eq!(
            scene.bounds(),
            Some(Aabb {
                min: Vec3::new(10., 0., 0.),
                max: Vec3::new(11., 2., 0.),
            })
        );
    }

    #[test]
    fn mesh_data_is_dropped_after_upload_only_when_not_retained() {
        let mut scene = Scene::new();
        let kept = scene.insert_mesh(triangle()).unwrap();
        let kept_revision = scene.mesh(kept).unwrap().geometry.revision;
        scene.uploaded(kept, kept_revision);
        assert!(scene.mesh(kept).unwrap().geometry.data.is_some());

        scene.set_retain_mesh_data(false);
        let dropped = scene.insert_mesh(triangle()).unwrap();
        let stale_revision = scene.mesh(dropped).unwrap().geometry.revision;
        scene.update_mesh(dropped, triangle()).unwrap();
        scene.uploaded(dropped, stale_revision);
        assert!(
            scene.mesh(dropped).unwrap().geometry.data.is_some(),
            "a stale upload must not drop newer data"
        );

        let current_revision = scene.mesh(dropped).unwrap().geometry.revision;
        let revision = scene.revision();
        scene.uploaded(dropped, current_revision);
        assert!(scene.mesh(dropped).unwrap().geometry.data.is_none());
        assert_eq!(scene.revision(), revision, "dropping data shows no change");
    }

    #[test]
    fn gpu_size_counts_every_uploaded_attribute_and_the_most_edges_there_can_be() {
        let mesh = MeshData {
            colors: Some(vec![[1.; 4]; 3]),
            normals: Some(vec![[0., 0., 1.]; 3]),
            triangle_ids: Some(vec![7]),
            ..triangle()
        };
        let given_edges = MeshData {
            feature_edges: Some(vec![[0, 1]]),
            ..triangle()
        };

        let positions_and_indices = 3 * 12 + 3 * 4;
        assert_eq!(triangle().gpu_size(), positions_and_indices + 3 * 8);
        assert_eq!(
            mesh.gpu_size(),
            positions_and_indices + 3 * 16 + 3 * 12 + 3 * 8
        );
        assert_eq!(given_edges.gpu_size(), positions_and_indices + 8);
    }
}
