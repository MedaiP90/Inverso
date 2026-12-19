// Values of a plane at a list of indices, for the statistics on the CPU.

struct Params {
    count: u32,
    // Invocations per row of the dispatch grid.
    row_length: u32,
    padding_0: u32,
    padding_1: u32,
}

@group(0) @binding(0) var<storage, read> source: array<f32>;
@group(0) @binding(1) var<storage, read> indices: array<u32>;
@group(0) @binding(2) var<storage, read_write> result: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(256)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.y * params.row_length + id.x;
    if (i >= params.count) {
        return;
    }
    result[i] = source[indices[i]];
}
