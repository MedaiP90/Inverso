// License GPL-3.0-only. See the module `film`.

// A long pass runs in more than one submission. This is the first workgroup of the
// submission, so a shader must add it to each ID.
@group(1) @binding(0) var<uniform> first_workgroup: vec2<u32>;
