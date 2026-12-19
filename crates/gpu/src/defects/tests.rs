use super::*;

#[test]
fn shear_has_the_rows_of_its_steepest_column() {
    let size = Size {
        width: 5,
        height: 10,
    };
    let rising = Shear::new(size, 0.5);
    assert_eq!(rising.shifts, [0, 1, 1, 2, 2], "rounds half away from zero");
    assert_eq!((rising.margin, rising.rows), (2, 12));
    let falling = Shear::new(size, -0.5);
    assert_eq!((falling.margin, falling.rows), (0, 12));
}

#[test]
fn vertical_axis_samples_are_transposed_and_squeezed() {
    let filter = OrientedFilter {
        horizontal_axis: false,
        axis_step: 2,
        half_length: 1,
        slopes: vec![0.0],
        band_half_widths: [0, 2],
        side_gap: 1,
        min_inside: 0.5,
        clip_z: 4.0,
        edge_rows: 8,
        opposite_reach: 8,
    };
    let work = Size {
        width: 6,
        height: 9,
    };
    let axis = AxisPlane::new(work, &filter).unwrap();
    assert_eq!(
        axis.squeezed,
        Size {
            width: 5,
            height: 6
        }
    );
    assert_eq!(axis.samples(&[(1, 8), (5, 3)]), [(4, 1), (1, 5)]);
}
