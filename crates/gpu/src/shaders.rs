//! WGSL sources of the compute shaders. WGSL has no includes, so each
//! image shader gets the shared helpers in front of it.

pub(crate) const SELF_TEST: &str = include_str!("shaders/self_test.wgsl");

pub(crate) const FLAT_FIELD: &str = concat!(
    include_str!("shaders/image.wgsl"),
    include_str!("shaders/flat_field.wgsl")
);

pub(crate) const CROP_ROTATE: &str = concat!(
    include_str!("shaders/image.wgsl"),
    include_str!("shaders/crop_rotate.wgsl")
);

pub(crate) const CONVERT: &str = concat!(
    include_str!("shaders/image.wgsl"),
    include_str!("shaders/convert.wgsl")
);

#[cfg(test)]
mod tests {
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    use super::*;

    fn validate(name: &str, source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|error| panic!("{name}: {}", error.emit_to_string(source)));
    }

    #[test]
    fn every_shader_is_valid_wgsl() {
        for (name, source) in [
            ("self_test", SELF_TEST),
            ("flat_field", FLAT_FIELD),
            ("crop_rotate", CROP_ROTATE),
            ("convert", CONVERT),
        ] {
            validate(name, source);
        }
    }
}
