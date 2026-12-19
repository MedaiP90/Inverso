// The max of a plane within `reach` pixels across the film axis (at least 0).

struct Params {
    width: u32,
    height: u32,
    reach: u32,
    horizontal: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    var best = 0.0;
    if (params.horizontal == 1u) {
        let first = select(0u, id.y - params.reach, id.y >= params.reach);
        let end = min(id.y + params.reach + 1u, params.height);
        for (var y = first; y < end; y++) {
            best = max(best, source[y * params.width + id.x]);
        }
    } else {
        let first = select(0u, id.x - params.reach, id.x >= params.reach);
        let end = min(id.x + params.reach + 1u, params.width);
        for (var x = first; x < end; x++) {
            best = max(best, source[id.y * params.width + x]);
        }
    }
    result[id.y * params.width + id.x] = best;
}
