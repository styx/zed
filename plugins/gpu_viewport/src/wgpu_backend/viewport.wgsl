// Meshes, their feature edges and wireframes, and the accumulation step of
// weighted blended order-independent transparency (McGuire and Bavoil 2013,
// composited by composite.wgsl). Colours are linear; inputs have straight
// alpha, outputs are premultiplied.

struct Frame {
    clip_from_world: mat4x4<f32>,
    // xyz: the eye; w: 1 / the camera's distance from its target.
    eye: vec4<f32>,
    // Unit vectors towards the lights, in world space.
    key_light: vec4<f32>,
    fill_light: vec4<f32>,
    back_face_color: vec4<f32>,
    edge_color: vec4<f32>,
    // x, y: the target's size in device pixels; z: half a line's width in
    // device pixels; w: a device pixel's world size at unit distance.
    pixel: vec4<f32>,
    // x: opacity multiplier of see-through surfaces.
    transparency: vec4<f32>,
    // x: back faces in their own colour; y: samples per pixel.
    options: vec4<u32>,
}

struct Instance {
    world_from_model: mat4x4<f32>,
    // The inverse transpose of world_from_model.
    normal_from_model: mat4x4<f32>,
    color: vec4<f32>,
    // x: the mesh has vertex colours.
    flags: vec4<u32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> instance: Instance;

// The mesh's own buffers, read by index where a draw needs more than one
// vertex at a time (wireframes and edges).
@group(2) @binding(0) var<storage, read> positions: array<f32>;
@group(2) @binding(1) var<storage, read> indices: array<u32>;
@group(2) @binding(2) var<storage, read> colors: array<vec4<f32>>;

struct SurfaceVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) color: vec4<f32>,
    // Zero when the mesh has no normals.
    @location(2) normal: vec3<f32>,
}

fn surface_vertex(position: vec3<f32>, color: vec4<f32>, normal: vec3<f32>) -> SurfaceVertex {
    let world = instance.world_from_model * vec4<f32>(position, 1.0);
    var out: SurfaceVertex;
    out.position = frame.clip_from_world * world;
    out.world = world.xyz / world.w;
    out.color = instance.color * color;
    out.normal = (instance.normal_from_model * vec4<f32>(normal, 0.0)).xyz;
    return out;
}

@vertex
fn vs_plain(@location(0) position: vec3<f32>) -> SurfaceVertex {
    return surface_vertex(position, vec4<f32>(1.0), vec3<f32>(0.0));
}

@vertex
fn vs_colored(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> SurfaceVertex {
    return surface_vertex(position, color, vec3<f32>(0.0));
}

@vertex
fn vs_normals(@location(0) position: vec3<f32>, @location(2) normal: vec3<f32>) -> SurfaceVertex {
    return surface_vertex(position, vec4<f32>(1.0), normal);
}

@vertex
fn vs_colored_normals(
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) normal: vec3<f32>,
) -> SurfaceVertex {
    return surface_vertex(position, color, normal);
}

// The normal on the side facing the eye: the mesh's own where it has
// normals, otherwise the triangle's, from screen-space derivatives.
fn facing_normal(in: SurfaceVertex, front_facing: bool) -> vec3<f32> {
    let to_eye = frame.eye.xyz - in.world;
    var flat_normal = normalize(cross(dpdx(in.world), dpdy(in.world)));
    if dot(flat_normal, to_eye) < 0.0 {
        flat_normal = -flat_normal;
    }
    if dot(in.normal, in.normal) == 0.0 {
        return flat_normal;
    }
    let normal = normalize(in.normal);
    return select(-normal, normal, front_facing);
}

// A two-light studio setup over hemispheric ambient light (sky above, ground
// below), with a gentle highlight from the key light.
fn lit(base: vec3<f32>, normal: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let to_eye = normalize(frame.eye.xyz - world);
    let key = max(dot(normal, frame.key_light.xyz), 0.0);
    let fill = max(dot(normal, frame.fill_light.xyz), 0.0);
    let ambient = mix(0.10, 0.28, 0.5 + 0.5 * normal.z);
    let halfway = normalize(frame.key_light.xyz + to_eye);
    let highlight = select(0.0, 0.10 * pow(max(dot(normal, halfway), 0.0), 48.0), key > 0.0);
    return base * (ambient + 0.62 * key + 0.22 * fill) + vec3<f32>(highlight);
}

@fragment
fn fs_solid(in: SurfaceVertex, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let normal = facing_normal(in, front_facing);
    var base = in.color.rgb;
    if !front_facing && frame.options.x != 0u {
        base = frame.back_face_color.rgb;
    }
    return vec4<f32>(lit(base, normal, in.world), 1.0);
}

struct Transparent {
    @location(0) accumulation: vec4<f32>,
    @location(1) revealage: f32,
}

@fragment
fn fs_transparent(in: SurfaceVertex, @builtin(front_facing) front_facing: bool) -> Transparent {
    let normal = facing_normal(in, front_facing);
    let alpha = in.color.a * frame.transparency.x;
    // Nearer surfaces weigh more, relative to the camera's distance so that
    // the weights don't depend on the model's size.
    let depth = distance(frame.eye.xyz, in.world) * frame.eye.w;
    let weight = clamp(1.0 / (1e-3 + pow(depth, 4.0)), 1e-2, 3e3);
    var out: Transparent;
    out.accumulation = vec4<f32>(lit(in.color.rgb, normal, in.world) * alpha, alpha) * weight;
    out.revealage = alpha;
    return out;
}

fn world_position(vertex: u32) -> vec3<f32> {
    let model = vec3<f32>(positions[vertex * 3u], positions[vertex * 3u + 1u], positions[vertex * 3u + 2u]);
    let world = instance.world_from_model * vec4<f32>(model, 1.0);
    return world.xyz / world.w;
}

struct WireVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) barycentric: vec3<f32>,
}

// Drawn without an index buffer: the vertex's place in the index buffer
// tells which triangle corner it is.
@vertex
fn vs_wire(@builtin(vertex_index) corner: u32) -> WireVertex {
    let vertex = indices[corner];
    var color = instance.color;
    if instance.flags.x != 0u {
        color *= colors[vertex];
    }
    var out: WireVertex;
    out.position = frame.clip_from_world * vec4<f32>(world_position(vertex), 1.0);
    out.color = color;
    out.barycentric = vec3<f32>(f32(corner % 3u == 0u), f32(corner % 3u == 1u), f32(corner % 3u == 2u));
    return out;
}

struct WireFragment {
    @location(0) color: vec4<f32>,
    @builtin(sample_mask) coverage: u32,
}

// Keeps only the pixels near a triangle edge, and covers as many of their
// samples as the line covers of the pixel, so lines are antialiased without
// blending or sorting.
@fragment
fn fs_wire(in: WireVertex) -> WireFragment {
    let pixels_from_edges = in.barycentric / fwidth(in.barycentric);
    let nearest = min(min(pixels_from_edges.x, pixels_from_edges.y), pixels_from_edges.z);
    let coverage = clamp(frame.pixel.z + 0.5 - nearest, 0.0, 1.0);
    let samples = u32(round(coverage * f32(frame.options.y)));
    if samples == 0u {
        discard;
    }
    var out: WireFragment;
    out.color = vec4<f32>(in.color.rgb, 1.0);
    out.coverage = (1u << samples) - 1u;
    return out;
}

// Moves a point towards the eye by a few pixels' worth of distance, so that
// edges win the depth test against their own faces at any model size.
fn towards_eye(world: vec3<f32>) -> vec3<f32> {
    let to_eye = frame.eye.xyz - world;
    let distance_to_eye = length(to_eye);
    let offset = min(2.0 * frame.pixel.w * distance_to_eye, 0.5 * distance_to_eye);
    return world + to_eye / max(distance_to_eye, 1e-30) * offset;
}

// Clips the segment's first end to the near plane (z = 0 in clip space).
fn clipped_to_near(end: vec4<f32>, other: vec4<f32>) -> vec4<f32> {
    if end.z >= 0.0 {
        return end;
    }
    return mix(end, other, end.z / (end.z - other.z));
}

// A screen-space quad around the edge between two vertices, one instance
// per edge, six vertices per quad.
@vertex
fn vs_edge(@builtin(vertex_index) corner: u32, @location(0) ends: vec2<u32>) -> @builtin(position) vec4<f32> {
    let start = frame.clip_from_world * vec4<f32>(towards_eye(world_position(ends.x)), 1.0);
    let end = frame.clip_from_world * vec4<f32>(towards_eye(world_position(ends.y)), 1.0);
    if start.z < 0.0 && end.z < 0.0 {
        // Behind the eye: a point, which draws nothing.
        return vec4<f32>(0.0, 0.0, -1.0, 1.0);
    }
    let first = clipped_to_near(start, end);
    let second = clipped_to_near(end, start);
    let half_size = frame.pixel.xy * 0.5;
    let along = second.xy / second.w * half_size - first.xy / first.w * half_size;
    var direction = vec2<f32>(1.0, 0.0);
    if dot(along, along) > 1e-8 {
        direction = normalize(along);
    }
    let across = vec2<f32>(-direction.y, direction.x);
    // Two triangles: (start, -), (end, -), (end, +) and (start, -), (end, +), (start, +).
    var at_ends = array<f32, 6>(0.0, 1.0, 1.0, 0.0, 1.0, 0.0);
    var sides = array<f32, 6>(-1.0, -1.0, 1.0, -1.0, 1.0, 1.0);
    let at_end = at_ends[corner];
    let side = sides[corner];
    let base = mix(first, second, at_end);
    // Lines reach half their width past their ends, so that corners close.
    let offset = (across * side + direction * (at_end * 2.0 - 1.0)) * frame.pixel.z;
    return vec4<f32>(base.xy + offset / half_size * base.w, base.zw);
}

@fragment
fn fs_edge() -> @location(0) vec4<f32> {
    return vec4<f32>(frame.edge_color.rgb, 1.0);
}
