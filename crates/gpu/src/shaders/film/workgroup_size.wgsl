// From spektrafilm-rs, license GPL-3.0-only. See the module `film`.

// The film pipeline lowers this value when the device allows fewer invocations.
override WORKGROUP_SIZE: u32 = 1024u;

// The item of this invocation in the full image.
fn item_index(gid: vec3<u32>) -> u32 {
    return gid.x + first_workgroup.x * WORKGROUP_SIZE;
}
