//! Renders a set of test models in every shading mode and compares them with
//! the images in `test_data/reference`. Run with `UPDATE_REFERENCE_IMAGES=1`
//! to write those images instead, then look at them before committing.
//!
//! GPUs may rasterize and resolve multisampled edges a little differently,
//! so the comparison allows small differences on a few pixels.

use std::{f32::consts::TAU, path::PathBuf};

use glam::Vec3;

use super::{
    renderer::{GpuGeometry, Renderer},
    test_support::*,
};
use crate::{Appearance, Camera, MeshData, Scene, Shading};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
/// A channel off by more than this makes a pixel differ.
const CHANNEL_TOLERANCE: u8 = 24;
/// The share of pixels that may differ.
const PIXEL_TOLERANCE: f64 = 0.005;

const MODES: [(&str, Shading); 4] = [
    ("solid", Shading::Solid),
    ("edges", Shading::SolidWithEdges),
    ("wireframe", Shading::Wireframe),
    ("xray", Shading::XRay),
];

fn models() -> [(&'static str, MeshData); 5] {
    [
        ("cube", cuboid(Vec3::splat(10.), 1)),
        ("sphere", sphere(48, 24, 0.)),
        ("thin_wall", cuboid(Vec3::new(20., 0.2, 10.), 1)),
        ("coplanar_faces", cuboid(Vec3::splat(10.), 4)),
        ("scan", sphere(1000, 500, 0.0005)),
    ]
}

/// A box centred on the origin, each face split into `cuts` × `cuts`
/// squares of coplanar triangles, with its own vertices per face.
fn cuboid(size: Vec3, cuts: u32) -> MeshData {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for axis in 0..3 {
        for side in [-1., 1.] {
            let normal = Vec3::AXES[axis] * side;
            let (u, v) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
            // Keep u × v pointing outwards, so the face winds counterclockwise.
            let (u, v) = if side > 0. { (u, v) } else { (v, u) };
            let start = positions.len() as u32;
            for row in 0..=cuts {
                for column in 0..=cuts {
                    let along = |step: u32| step as f32 / cuts as f32 - 0.5;
                    let point = normal * 0.5 + u * along(column) + v * along(row);
                    positions.push((point * size).to_array());
                }
            }
            let corner = |row: u32, column: u32| start + row * (cuts + 1) + column;
            for row in 0..cuts {
                for column in 0..cuts {
                    let [a, b, c, d] = [
                        corner(row, column),
                        corner(row, column + 1),
                        corner(row + 1, column + 1),
                        corner(row + 1, column),
                    ];
                    indices.extend([a, b, c, a, c, d]);
                }
            }
        }
    }
    MeshData {
        positions,
        indices,
        ..MeshData::default()
    }
}

/// A unit-radius UV sphere with normals. A `roughness` above zero moves
/// each vertex in or out by up to that much, like a scanned surface, and
/// leaves the normals to the renderer.
pub(super) fn sphere(segments: u32, rings: u32, roughness: f32) -> MeshData {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    for ring in 0..=rings {
        let polar = ring as f32 / rings as f32 * TAU / 2.;
        for segment in 0..=segments {
            // The seam's last column repeats the first, and each pole is one
            // point, exactly, so that feature edges see one closed surface.
            let column = if ring == 0 || ring == rings {
                0
            } else {
                segment % segments
            };
            let azimuth = column as f32 / segments as f32 * TAU;
            let normal = Vec3::new(
                polar.sin() * azimuth.cos(),
                polar.sin() * azimuth.sin(),
                polar.cos(),
            );
            // A deterministic hash, so that the image is the same every run.
            let noise = ((ring * 7919 + column * 104_729) % 1000) as f32 / 1000. - 0.5;
            // Triangles narrow towards the poles; so does the noise, as it
            // stays well under a triangle's size on a real scan.
            let displacement = roughness * noise * polar.sin();
            positions.push((normal * (1. + displacement)).to_array());
            normals.push(normal.to_array());
        }
    }
    let vertex = |ring: u32, segment: u32| ring * (segments + 1) + segment;
    let mut indices = Vec::new();
    for ring in 0..rings {
        for segment in 0..segments {
            let [a, b, c, d] = [
                vertex(ring, segment),
                vertex(ring + 1, segment),
                vertex(ring + 1, segment + 1),
                vertex(ring, segment + 1),
            ];
            indices.extend([a, b, c, a, c, d]);
        }
    }
    MeshData {
        positions,
        normals: (roughness == 0.).then_some(normals),
        indices,
        ..MeshData::default()
    }
}

/// Every mode of `mesh`, framed by the default camera, as RGBA rows.
fn render_modes(mesh: MeshData, scale: f32) -> Option<Vec<(&'static str, Vec<[u8; 4]>)>> {
    let mesh = MeshData {
        positions: mesh
            .positions
            .iter()
            .map(|position| position.map(|value| value * scale))
            .collect(),
        ..mesh
    };
    let host = headless_host()?;
    let device = (**host.device()).clone();
    let mut scene = Scene::new();
    let handle = scene.insert_mesh(mesh).expect("a valid test model");
    let camera = Camera::framing(scene.bounds().expect("the model has vertices"));
    Some(validated(&device, || {
        let mut renderer = Renderer::new(&host);
        let geometry = scene
            .mesh(handle)
            .map(|mesh| &mesh.geometry)
            .expect("inserted");
        let data = geometry.data.as_ref().expect("retained");
        renderer.insert_geometry(
            handle,
            GpuGeometry::upload(&device, data, geometry.revision).expect("uploaded"),
        );
        renderer.resize(test_frame(WIDTH, HEIGHT, Appearance::default(), camera).size);
        MODES
            .iter()
            .map(|(mode, shading)| {
                let appearance = Appearance {
                    shading: *shading,
                    ..Appearance::default()
                };
                renderer.render(test_frame(WIDTH, HEIGHT, appearance, camera), &scene);
                (*mode, renderer.read_pixels(0, 0, WIDTH, HEIGHT))
            })
            .collect()
    }))
}

/// How many pixels differ by more than the channel tolerance.
/// Whether `differing` pixels out of `total` is few enough for two images
/// to count as the same.
fn within_tolerance(differing: usize, total: usize) -> bool {
    differing as f64 <= PIXEL_TOLERANCE * total as f64
}

#[test]
fn half_a_percent_of_pixels_may_differ() {
    let total = (WIDTH * HEIGHT) as usize;
    assert!(within_tolerance(0, total));
    assert!(within_tolerance(96, total));
    assert!(!within_tolerance(97, total));
}

fn differing_pixels(actual: &[[u8; 4]], expected: &[[u8; 4]]) -> usize {
    actual
        .iter()
        .zip(expected)
        .filter(|(actual, expected)| {
            actual
                .iter()
                .zip(expected.iter())
                .any(|(actual, expected)| actual.abs_diff(*expected) > CHANNEL_TOLERANCE)
        })
        .count()
}

fn reference_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("test_data/reference")
}

fn to_image(pixels: &[[u8; 4]]) -> image::RgbaImage {
    image::RgbaImage::from_raw(WIDTH, HEIGHT, pixels.concat()).expect("the size matches")
}

#[test]
fn every_model_matches_its_reference_image_in_every_mode() {
    let update = std::env::var_os("UPDATE_REFERENCE_IMAGES").is_some();
    let mut failures = Vec::new();
    for (model, mesh) in models() {
        let Some(images) = render_modes(mesh, 1.) else {
            return;
        };
        for (mode, pixels) in images {
            let name = format!("{model}_{mode}.png");
            let path = reference_directory().join(&name);
            if update {
                to_image(&pixels)
                    .save(&path)
                    .expect("wrote the reference image");
            } else if let Err(failure) = compare_with_reference(&name, &pixels) {
                failures.push(failure);
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Checks `pixels` against the reference image `name`; on a mismatch, saves
/// them next to the system's temporary files and says where.
fn compare_with_reference(name: &str, pixels: &[[u8; 4]]) -> Result<(), String> {
    let expected: Vec<[u8; 4]> = image::open(reference_directory().join(name))
        .map_err(|error| format!("{name}: {error}"))?
        .to_rgba8()
        .pixels()
        .map(|pixel| pixel.0)
        .collect();
    let differing = differing_pixels(pixels, &expected);
    if expected.len() == pixels.len() && within_tolerance(differing, pixels.len()) {
        return Ok(());
    }
    let actual = std::env::temp_dir().join(format!("gpu_viewport_{name}"));
    to_image(pixels)
        .save(&actual)
        .expect("wrote the actual image");
    Err(format!(
        "{name}: {differing} pixels differ; see {}",
        actual.display()
    ))
}

#[test]
fn edges_look_the_same_on_models_from_a_tenth_of_a_millimetre_to_a_metre() {
    let (Some(tiny), Some(large)) = (
        render_modes(cuboid(Vec3::splat(1.), 1), 0.1),
        render_modes(cuboid(Vec3::splat(1.), 1), 1000.),
    ) else {
        return;
    };

    for ((mode, tiny), (_, large)) in tiny.iter().zip(&large) {
        let differing = differing_pixels(tiny, large);
        assert!(
            within_tolerance(differing, tiny.len()),
            "{mode}: {differing} pixels differ between 0.1 mm and 1 m"
        );
    }
}
