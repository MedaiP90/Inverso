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
    include_str!("shaders/conversion.wgsl"),
    include_str!("shaders/convert.wgsl")
);

/// The same conversion as [`CONVERT`], from a scan texture to a display
/// texture, for the frame view.
pub(crate) const CONVERT_VIEW: &str = concat!(
    include_str!("shaders/conversion.wgsl"),
    include_str!("shaders/convert_view.wgsl")
);

/// The preview of a digital print, with the same bindings as
/// [`CONVERT_VIEW`].
pub(crate) const PRINT_VIEW: &str = include_str!("shaders/print_view.wgsl");

pub(crate) const DOWNSAMPLE: &str = include_str!("shaders/downsample.wgsl");

/// Shaders of the defect detection filters, on single-channel planes.
pub(crate) mod defects {
    pub(crate) const DOWNSCALE: &str = include_str!("shaders/defects/downscale.wgsl");
    pub(crate) const MEDIAN: &str = include_str!("shaders/defects/median.wgsl");
    pub(crate) const WINDOW: &str = include_str!("shaders/defects/window.wgsl");
    pub(crate) const OCTAGON_LINE: &str = include_str!("shaders/defects/octagon_line.wgsl");
    pub(crate) const UPSAMPLE: &str = concat!(
        include_str!("shaders/image.wgsl"),
        include_str!("shaders/defects/upsample.wgsl")
    );
    pub(crate) const Z_MAP: &str = concat!(
        include_str!("shaders/image.wgsl"),
        include_str!("shaders/defects/z_map.wgsl")
    );
    pub(crate) const SPOT_MARKER: &str = include_str!("shaders/defects/spot_marker.wgsl");
    pub(crate) const RECONSTRUCT: &str = include_str!("shaders/defects/reconstruct.wgsl");
    pub(crate) const SPOT_Z: &str = include_str!("shaders/defects/spot_z.wgsl");
    pub(crate) const BLUR: &str = include_str!("shaders/defects/blur.wgsl");
    pub(crate) const RIDGE_STRENGTH: &str = concat!(
        include_str!("shaders/defects/eigen.wgsl"),
        include_str!("shaders/defects/ridge_strength.wgsl")
    );
    pub(crate) const RIDGE_UPDATE: &str = concat!(
        include_str!("shaders/defects/eigen.wgsl"),
        include_str!("shaders/defects/ridge_update.wgsl")
    );
    pub(crate) const GATHER: &str = include_str!("shaders/defects/gather.wgsl");
    pub(crate) const ORIENTED_PREPARE: &str = include_str!("shaders/defects/oriented_prepare.wgsl");
    pub(crate) const ORIENTED_HALVES: &str = concat!(
        include_str!("shaders/defects/oriented.wgsl"),
        include_str!("shaders/defects/oriented_halves.wgsl")
    );
    pub(crate) const ORIENTED_RESPONSES: &str = concat!(
        include_str!("shaders/defects/oriented.wgsl"),
        include_str!("shaders/defects/oriented_responses.wgsl")
    );
    pub(crate) const ORIENTED_EXPAND: &str = include_str!("shaders/defects/oriented_expand.wgsl");
    pub(crate) const MAX_ACROSS: &str = include_str!("shaders/defects/max_across.wgsl");
    pub(crate) const LINE_FINAL: &str = include_str!("shaders/defects/line_final.wgsl");

    /// Every shader with its name, for the validation test.
    #[cfg(test)]
    pub(crate) const ALL: [(&str, &str); 19] = [
        ("downscale", DOWNSCALE),
        ("median", MEDIAN),
        ("window", WINDOW),
        ("octagon_line", OCTAGON_LINE),
        ("upsample", UPSAMPLE),
        ("z_map", Z_MAP),
        ("spot_marker", SPOT_MARKER),
        ("reconstruct", RECONSTRUCT),
        ("spot_z", SPOT_Z),
        ("blur", BLUR),
        ("ridge_strength", RIDGE_STRENGTH),
        ("ridge_update", RIDGE_UPDATE),
        ("gather", GATHER),
        ("oriented_prepare", ORIENTED_PREPARE),
        ("oriented_halves", ORIENTED_HALVES),
        ("oriented_responses", ORIENTED_RESPONSES),
        ("oriented_expand", ORIENTED_EXPAND),
        ("max_across", MAX_ACROSS),
        ("line_final", LINE_FINAL),
    ];
}

/// Shaders of the film chain. Most of them have an `override` for the workgroup
/// size.
pub(crate) mod film {
    macro_rules! wgsl {
        ($($name:literal),+) => {
            concat!($(include_str!(concat!("shaders/film/", $name, ".wgsl"))),+)
        };
    }

    pub(crate) const HANATOS: &str = wgsl!("part", "workgroup_size", "hanatos2025_rgb_to_raw");
    pub(crate) const MAX_REDUCE: &str = wgsl!("part", "max_reduce");
    pub(crate) const HIGHLIGHT_BOOST: &str = wgsl!("part", "workgroup_size", "highlight_boost");
    pub(crate) const LOG10: &str = wgsl!(
        "part",
        "workgroup_size",
        "convert_in_place",
        "log10_inplace"
    );
    pub(crate) const DENSITY_CURVES: &str = wgsl!("part", "workgroup_size", "density_curve_interp");
    pub(crate) const COUPLER_MATRIX: &str = wgsl!("part", "workgroup_size", "dir_matmul");
    pub(crate) const GRAIN: &str = wgsl!("part", "workgroup_size", "random", "grain");
    pub(crate) const PRINT: &str =
        wgsl!("part", "workgroup_size", "spectral_light", "print_spectral");
    pub(crate) const SCAN: &str =
        wgsl!("part", "workgroup_size", "spectral_light", "scan_spectral");
    pub(crate) const GLARE_NOISE: &str = wgsl!("part", "workgroup_size", "random", "glare_gen");
    pub(crate) const GAMUT: &str = wgsl!("part", "workgroup_size", "gamut_compress");
    pub(crate) const POST_SCAN: &str =
        wgsl!("part", "workgroup_size", "convert_in_place", "post_scan");
    pub(crate) const KERNEL_BLUR: &str = wgsl!("part", "gaussian_blur");
    pub(crate) const RECURSIVE_BLUR: &str = wgsl!("part", "recursive_gaussian_blur");
    pub(crate) const BLEND: &str = wgsl!("part", "workgroup_size", "blend_per_channel");

    /// Every shader with its name, for the validation test.
    #[cfg(test)]
    pub(crate) const ALL: [(&str, &str); 15] = [
        ("hanatos", HANATOS),
        ("max_reduce", MAX_REDUCE),
        ("highlight_boost", HIGHLIGHT_BOOST),
        ("log10", LOG10),
        ("density_curves", DENSITY_CURVES),
        ("coupler_matrix", COUPLER_MATRIX),
        ("grain", GRAIN),
        ("print", PRINT),
        ("scan", SCAN),
        ("glare_noise", GLARE_NOISE),
        ("gamut", GAMUT),
        ("post_scan", POST_SCAN),
        ("kernel_blur", KERNEL_BLUR),
        ("recursive_blur", RECURSIVE_BLUR),
        ("blend", BLEND),
    ];
}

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
            ("convert_view", CONVERT_VIEW),
            ("print_view", PRINT_VIEW),
            ("downsample", DOWNSAMPLE),
        ]
        .into_iter()
        .chain(defects::ALL)
        .chain(film::ALL)
        {
            validate(name, source);
        }
    }
}
