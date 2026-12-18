//! STL files, binary and ASCII, read as a stream.

use std::io::{self, BufRead, Read};

use gpu_viewport::MeshData;

/// Why an STL file couldn't be read, worded for the person who opened it.
#[derive(Debug, thiserror::Error)]
pub enum StlError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("the file is too short to be STL ({len} bytes)")]
    TooShort { len: usize },
    #[error("the file says it holds {count} triangles but ends inside triangle {ends_inside}")]
    Truncated { count: u32, ends_inside: u64 },
    #[error("the file holds {count} triangles, more than the viewer can show ({MAX_TRIANGLES})")]
    TooManyTriangles { count: u64 },
    #[error("triangle {triangle} has a coordinate that isn't a finite number")]
    NotFinite { triangle: u64 },
    #[error("line {line}: {reason}")]
    Syntax { line: u64, reason: String },
    #[error("the file holds no triangles")]
    NoTriangles,
}

/// Indices are `u32`, three per triangle.
const MAX_TRIANGLES: u64 = u32::MAX as u64 / 3;
const HEADER_LEN: usize = 80;
const BINARY_START: usize = HEADER_LEN + 4;
const RECORD_LEN: usize = 50;
/// Binary records are read this many at a time.
const RECORDS_PER_CHUNK: usize = 4096;

/// Reads an STL file of `len` bytes into an unwelded triangle mesh: three
/// vertices per triangle, in file order. A file is binary when its size
/// matches the triangle count in its header or when it doesn't start with
/// `solid`; anything else is ASCII.
pub fn parse(mut reader: impl Read, len: u64) -> Result<MeshData, StlError> {
    let start = read_start(&mut reader)?;
    let starts_with_solid = start
        .trim_ascii_start()
        .get(..5)
        .is_some_and(|word| word.eq_ignore_ascii_case(b"solid"));
    let positions = match binary_triangle_count(&start) {
        Some(count) if binary_len(count) == len || !starts_with_solid => {
            read_binary(reader, count, len)?
        }
        _ if starts_with_solid => read_ascii(io::Cursor::new(start).chain(reader))?,
        _ => return Err(StlError::TooShort { len: start.len() }),
    };
    if positions.is_empty() {
        return Err(StlError::NoTriangles);
    }
    let vertex_count = positions.len() as u32;
    Ok(MeshData {
        positions,
        indices: (0..vertex_count).collect(),
        ..MeshData::default()
    })
}

/// The header and triangle count of a binary file, or all of a shorter one.
fn read_start(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut start = Vec::with_capacity(BINARY_START);
    reader
        .by_ref()
        .take(BINARY_START as u64)
        .read_to_end(&mut start)?;
    Ok(start)
}

fn binary_triangle_count(start: &[u8]) -> Option<u32> {
    let count = start.get(HEADER_LEN..BINARY_START)?;
    Some(u32::from_le_bytes(count.try_into().ok()?))
}

fn binary_len(count: u32) -> u64 {
    BINARY_START as u64 + RECORD_LEN as u64 * u64::from(count)
}

/// Refuses more triangles than `u32` indices can number.
fn check_count(count: u64) -> Result<(), StlError> {
    if count > MAX_TRIANGLES {
        return Err(StlError::TooManyTriangles { count });
    }
    Ok(())
}

/// Reads `count` records after the header, refusing counts the file can't
/// hold before allocating for them.
fn read_binary(mut reader: impl Read, count: u32, len: u64) -> Result<Vec<[f32; 3]>, StlError> {
    check_count(count.into())?;
    if len < binary_len(count) {
        let complete = len.saturating_sub(BINARY_START as u64) / RECORD_LEN as u64;
        return Err(StlError::Truncated {
            count,
            ends_inside: complete + 1,
        });
    }
    let vertices = count as usize * 3;
    let mut positions = Vec::with_capacity(vertices);
    let mut chunk = vec![0; RECORDS_PER_CHUNK * RECORD_LEN];
    while positions.len() < vertices {
        let records = ((vertices - positions.len()) / 3).min(RECORDS_PER_CHUNK);
        let chunk = &mut chunk[..records * RECORD_LEN];
        reader.read_exact(chunk)?;
        for record in chunk.chunks_exact(RECORD_LEN) {
            let triangle = positions.len() as u64 / 3 + 1;
            // Each record is a normal, three vertices and two attribute bytes.
            for vertex in record[12..48].chunks_exact(12) {
                positions.push(read_vertex(vertex).ok_or(StlError::NotFinite { triangle })?);
            }
        }
    }
    Ok(positions)
}

fn read_vertex(bytes: &[u8]) -> Option<[f32; 3]> {
    let mut vertex = [0.; 3];
    for (coordinate, bytes) in vertex.iter_mut().zip(bytes.chunks_exact(4)) {
        *coordinate = f32::from_le_bytes(bytes.try_into().ok()?);
    }
    vertex
        .iter()
        .all(|coordinate| coordinate.is_finite())
        .then_some(vertex)
}

/// Reads `solid … endsolid` blocks line by line. Normals are ignored: the
/// viewport shades from the geometry.
fn read_ascii(reader: impl Read) -> Result<Vec<[f32; 3]>, StlError> {
    let mut reader = io::BufReader::new(reader);
    let mut facets = AsciiFacets::default();
    let mut line = String::new();
    let mut line_number = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        line_number += 1;
        facets.read_line(&line).map_err(|reason| StlError::Syntax {
            line: line_number,
            reason,
        })?;
    }
    facets.finish(line_number)
}

/// The vertices read so far and how many of them the open loop holds.
#[derive(Default)]
struct AsciiFacets {
    positions: Vec<[f32; 3]>,
    loop_vertices: usize,
}

impl AsciiFacets {
    fn read_line(&mut self, line: &str) -> Result<(), String> {
        let (keyword, rest) = split_keyword(line);
        match keyword.to_ascii_lowercase().as_str() {
            "" | "solid" | "endsolid" | "facet" | "endfacet" => {}
            "outer" => self.loop_vertices = 0,
            "vertex" => {
                let vertex = parse_vertex(rest).ok_or_else(|| {
                    format!("expected 3 numbers after \"{keyword}\", found \"{rest}\"")
                })?;
                self.positions.push(vertex);
                self.loop_vertices += 1;
            }
            "endloop" if self.loop_vertices != 3 => {
                return Err(format!(
                    "a facet needs 3 vertices, this one has {}",
                    self.loop_vertices
                ));
            }
            "endloop" => {}
            _ => return Err(format!("unexpected \"{keyword}\"")),
        }
        Ok(())
    }

    fn finish(self, last_line: u64) -> Result<Vec<[f32; 3]>, StlError> {
        if !self.positions.len().is_multiple_of(3) {
            return Err(StlError::Syntax {
                line: last_line,
                reason: "the file ends inside a facet".into(),
            });
        }
        check_count(self.positions.len() as u64 / 3)?;
        Ok(self.positions)
    }
}

/// The line's first word and the rest, both trimmed.
fn split_keyword(line: &str) -> (&str, &str) {
    let line = line.trim();
    match line.split_once(char::is_whitespace) {
        Some((keyword, rest)) => (keyword, rest.trim()),
        None => (line, ""),
    }
}

fn parse_vertex(text: &str) -> Option<[f32; 3]> {
    let mut numbers = text.split_whitespace().map(|number| {
        number
            .parse::<f32>()
            .ok()
            .filter(|number| number.is_finite())
    });
    let vertex = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(vertex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    use gpu_viewport::Aabb;
    use gpu_viewport::glam::Vec3;

    fn fixture(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test_data")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    fn parse_bytes(bytes: &[u8]) -> Result<MeshData, StlError> {
        parse(Cursor::new(bytes), bytes.len() as u64)
    }

    fn parse_error(bytes: &[u8]) -> String {
        parse_bytes(bytes)
            .expect_err("the file is not valid STL")
            .to_string()
    }

    fn binary(header: &[u8], count: u32, triangles: &[[[f32; 3]; 3]]) -> Vec<u8> {
        let mut bytes = header.to_vec();
        bytes.resize(80, b' ');
        bytes.extend(count.to_le_bytes());
        for triangle in triangles {
            bytes.extend([0u8; 12]);
            for coordinate in triangle.as_flattened() {
                bytes.extend(coordinate.to_le_bytes());
            }
            bytes.extend([0u8; 2]);
        }
        bytes
    }

    #[test]
    fn the_limit_is_the_most_triangles_u32_indices_can_number() {
        assert!(check_count(MAX_TRIANGLES).is_ok());
        assert!(matches!(
            check_count(MAX_TRIANGLES + 1),
            Err(StlError::TooManyTriangles { count }) if count == MAX_TRIANGLES + 1
        ));
        assert!(MAX_TRIANGLES * 3 <= u64::from(u32::MAX));
        assert!((MAX_TRIANGLES + 1) * 3 > u64::from(u32::MAX));
    }

    #[test]
    fn binary_files_longer_than_one_chunk_read_completely() {
        let count = RECORDS_PER_CHUNK as u32 + 904;
        let triangles = (0..count)
            .map(|index| {
                let x = index as f32;
                [[x, 0., 0.], [x, 1., 0.], [x, 0., 1.]]
            })
            .collect::<Vec<_>>();

        let mesh = parse_bytes(&binary(b"many", count, &triangles)).expect("valid STL");

        assert_eq!(mesh.positions.len(), count as usize * 3);
        assert_eq!(
            mesh.positions.as_flattened(),
            triangles.as_flattened().as_flattened()
        );
    }

    fn assert_unit_cube(mesh: &MeshData) {
        assert_eq!(mesh.positions.len(), 36);
        assert_eq!(mesh.indices, (0..36).collect::<Vec<u32>>());
        assert_eq!(
            Aabb::enclosing(mesh.positions.iter().copied().map(Vec3::from)),
            Some(Aabb {
                min: Vec3::ZERO,
                max: Vec3::ONE
            })
        );
        assert!(mesh.normals.is_none() && mesh.colors.is_none());
    }

    #[test]
    fn binary_and_ascii_files_give_the_same_triangles() {
        let binary = parse_bytes(&fixture("cube_binary.stl")).expect("binary cube");
        let ascii = parse_bytes(&fixture("cube_ascii.stl")).expect("ASCII cube");

        assert_unit_cube(&binary);
        assert_eq!(binary.positions, ascii.positions);
        assert_eq!(
            binary.positions[..3],
            [[0., 0., 0.], [1., 1., 0.], [1., 0., 0.]]
        );
    }

    #[test]
    fn a_binary_file_whose_header_starts_with_solid_is_read_as_binary() {
        let mesh = parse_bytes(&fixture("cube_binary_solid_header.stl")).expect("binary cube");

        assert_unit_cube(&mesh);
    }

    #[test]
    fn a_truncated_binary_file_says_where_it_ends() {
        assert_eq!(
            parse_error(&fixture("truncated.stl")),
            "the file says it holds 12 triangles but ends inside triangle 5"
        );
    }

    #[test]
    fn a_malformed_ascii_vertex_names_its_line() {
        assert_eq!(
            parse_error(&fixture("bad_vertex.stl")),
            "line 13: expected 3 numbers after \"vertex\", found \"1 1\""
        );
    }

    #[test]
    fn files_without_triangles_are_errors() {
        assert_eq!(
            parse_error(b"solid empty\nendsolid empty\n"),
            "the file holds no triangles"
        );
        assert_eq!(
            parse_error(&binary(b"empty", 0, &[])),
            "the file holds no triangles"
        );
    }

    #[test]
    fn coordinates_must_be_finite_numbers() {
        let triangle = [[0., 0., 0.], [1., 0., 0.], [0., 1., f32::NAN]];
        assert_eq!(
            parse_error(&binary(b"nan", 2, &[[[0.; 3]; 3], triangle])),
            "triangle 2 has a coordinate that isn't a finite number"
        );
        assert_eq!(
            parse_error(b"solid s\nfacet normal 0 0 0\nouter loop\nvertex 0 0 inf\n"),
            "line 4: expected 3 numbers after \"vertex\", found \"0 0 inf\""
        );
    }

    #[test]
    fn ascii_facets_need_exactly_three_vertices() {
        let four_vertices = "solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\n\
             vertex 1 0 0\nvertex 1 1 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n";

        assert_eq!(
            parse_error(four_vertices.as_bytes()),
            "line 8: a facet needs 3 vertices, this one has 4"
        );
    }

    #[test]
    fn an_ascii_file_that_ends_inside_a_facet_is_an_error() {
        assert_eq!(
            parse_error(b"solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\n"),
            "line 4: the file ends inside a facet"
        );
    }

    #[test]
    fn unknown_ascii_keywords_are_errors() {
        assert_eq!(
            parse_error(b"solid s\nfacet normal 0 0 1\nouter loop\nvertx 0 0 0\n"),
            "line 4: unexpected \"vertx\""
        );
    }

    #[test]
    fn ascii_files_may_hold_several_solids_in_any_case() {
        let text = "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\n\
             vertex 0 1 0\nendloop\nendfacet\nendsolid a\n\
             SOLID B\r\n  FACET NORMAL 0 0 1\r\n OUTER LOOP\r\n VERTEX 0 0 1\r\n\
             VERTEX 1 0 1\r\nVERTEX 0 1 1\r\nENDLOOP\r\nENDFACET\r\nENDSOLID B\r\n";

        let mesh = parse_bytes(text.as_bytes()).expect("two solids");

        assert_eq!(mesh.positions.len(), 6);
        assert_eq!(mesh.positions[5], [0., 1., 1.]);
    }

    #[test]
    fn short_files_that_are_not_ascii_are_errors() {
        assert_eq!(
            parse_error(b"\x00\x01binary junk"),
            "the file is too short to be STL (13 bytes)"
        );
    }

    #[test]
    fn a_binary_count_beyond_the_index_range_is_refused_before_reading() {
        let bytes = binary(b"huge", u32::MAX, &[]);

        assert_eq!(
            parse(Cursor::new(&bytes), u64::MAX)
                .expect_err("too many")
                .to_string(),
            "the file holds 4294967295 triangles, more than the viewer can show (1431655765)"
        );
    }
}
