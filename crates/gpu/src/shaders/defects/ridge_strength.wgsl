// Scale-normalized ridge strength `σ² λ2` of one Hessian scale.

struct Params {
    width: u32,
    height: u32,
    scale_squared: f32,
    padding: f32,
}

@group(0) @binding(0) var<storage, read> smoothed: array<f32>;
@group(0) @binding(1) var<storage, read_write> result: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.width || id.y >= params.height) {
        return;
    }
    result[id.y * params.width + id.x] = params.scale_squared * eigenvalues(id.x, id.y).y;
}
