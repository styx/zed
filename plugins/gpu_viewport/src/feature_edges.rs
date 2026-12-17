use glam::Vec3;

use crate::EdgeAngle;

/// The edges a mesh folds along, sharpest first, so that the edges shown at
/// any [`EdgeAngle`] are a prefix of one list and changing the angle never
/// recomputes or re-uploads them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FeatureEdges {
    /// Vertex index pairs into the mesh's positions.
    pub(crate) edges: Vec<[u32; 2]>,
    /// `at_least[degrees]`: how many leading edges fold by at least that much.
    at_least: [u32; 181],
}

impl FeatureEdges {
    /// Edges a caller chose, shown at every angle.
    pub(crate) fn given(edges: &[[u32; 2]]) -> Self {
        Self {
            edges: edges.to_vec(),
            at_least: [edges.len() as u32; 181],
        }
    }

    /// Every edge of the mesh that folds by at least [`EdgeAngle::MIN`].
    /// Open and non-manifold edges count as folding by 180°. Vertices are
    /// matched by position, so meshes that don't share vertices between
    /// triangles (STL) still find their neighbours. Triangles without area
    /// have no normal and add nothing.
    pub(crate) fn of_mesh(positions: &[[f32; 3]], indices: &[u32]) -> Self {
        let welded = weld(positions);
        let mut normals = Vec::with_capacity(indices.len() / 3);
        let mut sides = Vec::with_capacity(indices.len());
        for triangle in indices.chunks_exact(3) {
            let corners = [triangle[0], triangle[1], triangle[2]];
            let [first, second, third] = corners.map(|index| Vec3::from(positions[index as usize]));
            let Some(normal) = (second - first).cross(third - first).try_normalize() else {
                continue;
            };
            let face = normals.len();
            normals.push(normal);
            for (from, to) in [(0, 1), (1, 2), (2, 0)] {
                let ends = [corners[from], corners[to]];
                let [low, high] = {
                    let mut welded_ends = ends.map(|index| welded[index as usize]);
                    welded_ends.sort_unstable();
                    welded_ends
                };
                sides.push(Side {
                    key: (u64::from(low) << 32) | u64::from(high),
                    face,
                    ends,
                });
            }
        }
        sides.sort_unstable_by_key(|side| (side.key, side.face));

        let mut by_degrees: [Vec<[u32; 2]>; 181] = std::array::from_fn(|_| Vec::new());
        for edge in sides.chunk_by(|left, right| left.key == right.key) {
            let degrees = match edge {
                [first, second] => fold_degrees(normals[first.face], normals[second.face]),
                _ => 180,
            };
            if degrees >= EdgeAngle::MIN.degrees() {
                by_degrees[usize::from(degrees)].push(edge[0].ends);
            }
        }

        let mut edges = Vec::with_capacity(by_degrees.iter().map(Vec::len).sum());
        let mut at_least = [0; 181];
        for degrees in (0..=180).rev() {
            edges.append(&mut by_degrees[degrees]);
            at_least[degrees] = edges.len() as u32;
        }
        Self { edges, at_least }
    }

    /// How many leading edges fold by at least `angle`.
    pub(crate) fn count(&self, angle: EdgeAngle) -> u32 {
        self.at_least[usize::from(angle.degrees())]
    }

    #[cfg(test)]
    pub(crate) fn shown(&self, angle: EdgeAngle) -> &[[u32; 2]] {
        &self.edges[..self.count(angle) as usize]
    }
}

/// One side of one triangle.
struct Side {
    /// The welded ends, lower first, packed so that sorting groups a side
    /// with the other sides of the same edge.
    key: u64,
    face: usize,
    ends: [u32; 2],
}

/// For each vertex, the lowest index of a vertex at the same position.
fn weld(positions: &[[f32; 3]]) -> Vec<u32> {
    // Adding zero turns -0.0 into 0.0, so that the bits compare like the values.
    let bits = |index: u32| positions[index as usize].map(|value| (value + 0.).to_bits());
    let mut order: Vec<u32> = (0..positions.len() as u32).collect();
    order.sort_unstable_by_key(|&index| (bits(index), index));
    let mut welded = vec![0; positions.len()];
    for run in order.chunk_by(|&left, &right| bits(left) == bits(right)) {
        for &index in run {
            welded[index as usize] = run[0];
        }
    }
    welded
}

/// The angle between two unit normals in whole degrees, rounding down but
/// forgiving the float error of exact angles such as a cube's 90°.
fn fold_degrees(first: Vec3, second: Vec3) -> u8 {
    let degrees = first.dot(second).clamp(-1., 1.).acos().to_degrees();
    (degrees + 1e-3).floor().min(180.) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A unit cube, eight shared corners, twelve outward-facing triangles.
    fn cube() -> (Vec<[f32; 3]>, Vec<u32>) {
        let positions = (0..8)
            .map(|corner| {
                [
                    (corner & 1) as f32,
                    ((corner >> 1) & 1) as f32,
                    ((corner >> 2) & 1) as f32,
                ]
            })
            .collect();
        #[rustfmt::skip]
        let indices = vec![
            0, 2, 3, 0, 3, 1, // bottom
            4, 5, 7, 4, 7, 6, // top
            0, 1, 5, 0, 5, 4, // front
            2, 6, 7, 2, 7, 3, // back
            0, 4, 6, 0, 6, 2, // left
            1, 3, 7, 1, 7, 5, // right
        ];
        (positions, indices)
    }

    /// The same triangles, each with its own three vertices, as STL stores them.
    fn unwelded((positions, indices): (Vec<[f32; 3]>, Vec<u32>)) -> (Vec<[f32; 3]>, Vec<u32>) {
        let positions: Vec<_> = indices
            .iter()
            .map(|&index| positions[index as usize])
            .collect();
        let indices = (0..positions.len() as u32).collect();
        (positions, indices)
    }

    /// The edges' end positions, independent of vertex numbering and order.
    fn segments(positions: &[[f32; 3]], edges: &[[u32; 2]]) -> BTreeSet<[[u32; 3]; 2]> {
        edges
            .iter()
            .map(|edge| {
                let mut ends = edge.map(|index| positions[index as usize].map(f32::to_bits));
                ends.sort();
                ends
            })
            .collect()
    }

    /// Two triangles sharing the edge from (0,0,0) to (0,1,0), one in the XY
    /// plane and one folded up around that edge, so that their normals are
    /// `degrees` apart.
    fn fold(degrees: f32) -> (Vec<[f32; 3]>, Vec<u32>) {
        let angle = degrees.to_radians();
        let positions = vec![
            [0., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [-angle.cos(), 0.5, angle.sin()],
        ];
        (positions, vec![0, 2, 1, 0, 1, 3])
    }

    #[test]
    fn a_cube_has_its_twelve_edges_and_not_its_face_diagonals() {
        for (positions, indices) in [cube(), unwelded(cube())] {
            let edges = FeatureEdges::of_mesh(&positions, &indices);

            let shown = edges.shown(EdgeAngle::default());
            assert_eq!(shown.len(), 12);
            for [from, to] in segments(&positions, shown) {
                let differing = (0..3).filter(|&axis| from[axis] != to[axis]).count();
                assert_eq!(differing, 1, "{from:?} to {to:?} is not a cube edge");
            }
            assert_eq!(edges.count(EdgeAngle::from_degrees(90.)), 12);
            assert_eq!(edges.count(EdgeAngle::from_degrees(91.)), 0);
        }
    }

    #[test]
    fn a_fold_shows_only_at_angles_up_to_its_own() {
        let (positions, indices) = fold(20.);
        let edges = FeatureEdges::of_mesh(&positions, &indices);
        let shared =
            BTreeSet::from([[[0f32, 0., 0.], [0., 1., 0.]].map(|end| end.map(f32::to_bits))]);

        let at_15 = segments(&positions, edges.shown(EdgeAngle::from_degrees(15.)));
        let at_30 = segments(&positions, edges.shown(EdgeAngle::from_degrees(30.)));

        assert!(at_15.is_superset(&shared), "the fold shows at 15°");
        assert!(at_30.is_disjoint(&shared), "the fold hides at 30°");
    }

    #[test]
    fn open_and_non_manifold_edges_always_show_and_flat_ones_never_do() {
        // A square of two coplanar triangles, plus a fin on its diagonal.
        let positions = vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [0.5, 0.5, 1.],
        ];
        let indices = vec![0, 1, 2, 0, 2, 3, 0, 2, 4];
        let edges = FeatureEdges::of_mesh(&positions, &indices);

        let shown = segments(&positions, edges.shown(EdgeAngle::MAX));
        let diagonal = segments(&positions, &[[0, 2]]);
        let outline = segments(&positions, &[[0, 1], [1, 2], [2, 3], [3, 0]]);
        assert!(
            shown.is_superset(&diagonal),
            "three faces meet on the diagonal"
        );
        assert!(shown.is_superset(&outline), "the square's outline is open");
        assert_eq!(shown.len(), 4 + 1 + 2, "the fin's two open edges too");

        let flat = FeatureEdges::of_mesh(&positions[..4], &indices[..6]);
        assert!(segments(&positions, flat.shown(EdgeAngle::MIN)).is_disjoint(&diagonal));
    }

    #[test]
    fn degenerate_triangles_add_no_faces() {
        let (mut positions, mut indices) = fold(170.);
        let shared_start = positions.len() as u32;
        positions.extend([[0., 0., 0.], [0., 1., 0.], [0., 0.5, 0.]]);
        indices.extend([shared_start, shared_start + 1, shared_start + 2]);

        let edges = FeatureEdges::of_mesh(&positions, &indices);

        assert_eq!(edges, FeatureEdges::of_mesh(&fold(170.).0, &fold(170.).1));
    }

    #[test]
    fn edges_are_sorted_so_every_angle_shows_a_prefix() {
        let (positions, indices) = unwelded(cube());
        let mut with_folds = positions;
        let mut all_indices = indices;
        for degrees in [80., 40., 5.] {
            let (fold_positions, fold_indices) = fold(degrees);
            let offset = with_folds.len() as u32;
            with_folds.extend(
                fold_positions
                    .iter()
                    .map(|[x, y, z]| [x + 5. * degrees, *y, *z]),
            );
            all_indices.extend(fold_indices.iter().map(|index| index + offset));
        }
        let edges = FeatureEdges::of_mesh(&with_folds, &all_indices);

        let mut previous = u32::MAX;
        for degrees in 1..=180 {
            let count = edges.count(EdgeAngle::from_degrees(degrees as f32));
            assert!(count <= previous, "counts never grow with the angle");
            previous = count;
        }
        // Three folds at 80°, 40° and 5°, each with four open edges.
        assert_eq!(edges.count(EdgeAngle::from_degrees(80.)), 12 + 1 + 3 * 4);
        assert_eq!(edges.count(EdgeAngle::from_degrees(40.)), 12 + 2 + 3 * 4);
        assert_eq!(edges.count(EdgeAngle::from_degrees(5.)), 12 + 3 + 3 * 4);
    }

    #[test]
    fn given_edges_show_at_every_angle() {
        let edges = FeatureEdges::given(&[[0, 1], [1, 2]]);

        assert_eq!(edges.shown(EdgeAngle::MIN), [[0, 1], [1, 2]]);
        assert_eq!(edges.shown(EdgeAngle::MAX), [[0, 1], [1, 2]]);
    }
}
