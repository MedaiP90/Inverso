//! Debug images of the detection steps, for the parameter tuning.
//!
//! Each detection run writes four PNG files with the proxy size: the
//! density, the masks, the edge points, and the lines with the final crop.

use std::path::Path;

use image::{Rgb, RgbImage};
use inverso_core::NormRect;

use crate::fit::FrameFit;
use crate::masks::FrameMasks;
use crate::params::DetectParams;
use crate::scanlines::SideEdges;
use crate::{DebugRun, FrameGeometry, Proxy};

const HOLDER_COLOR: Rgb<u8> = Rgb([230, 40, 40]);
const BACKLIGHT_COLOR: Rgb<u8> = Rgb([40, 90, 240]);
const REBATE_COLOR: Rgb<u8> = Rgb([40, 200, 60]);
const INLIER_COLOR: Rgb<u8> = Rgb([40, 220, 60]);
const OUTLIER_COLOR: Rgb<u8> = Rgb([240, 40, 40]);
const HOLDER_EDGE_COLOR: Rgb<u8> = Rgb([240, 220, 40]);
const GOOD_LINE_COLOR: Rgb<u8> = Rgb([40, 220, 60]);
const WEAK_LINE_COLOR: Rgb<u8> = Rgb([250, 150, 30]);
const CROP_COLOR: Rgb<u8> = Rgb([240, 40, 240]);
/// Weight of a mask color over the density image.
const OVERLAY_ALPHA: f32 = 0.5;
/// Half size of the square that marks an edge point, in pixels.
const POINT_RADIUS: i64 = 1;

/// Data of one detection run that the debug images show.
pub(crate) struct DebugData<'a> {
    pub proxy: &'a Proxy,
    pub masks: &'a FrameMasks,
    pub edges: &'a [SideEdges],
    pub fit: &'a FrameFit,
    pub geometry: &'a FrameGeometry,
    pub params: &'a DetectParams,
}

/// Writes the four debug images. A failure only gives a warning, because
/// the debug output must not stop the detection.
pub(crate) fn write(run: DebugRun<'_>, data: &DebugData<'_>) {
    let density = density_image(data.proxy);
    let images = [
        ("density", density.clone()),
        ("masks", masks_image(&density, data.masks)),
        ("edges", edges_image(&density, data)),
        ("crop", crop_image(&density, data)),
    ];
    for (step, image) in images {
        // The 1-based frame number, as the CLI shows it.
        let name = format!("{:02}-p{}-{step}.png", run.index + 1, run.pass);
        let path = run.dir.join(name);
        if let Err(error) = save(&image, &path) {
            tracing::warn!("cannot write the debug image {}: {error}", path.display());
        }
    }
}

fn save(image: &RgbImage, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    image.save(path)?;
    Ok(())
}

/// Blurred density as gray, stretched from the lowest (black) to the
/// highest (white) value of the proxy.
fn density_image(proxy: &Proxy) -> RgbImage {
    let density = proxy.blurred_density();
    let (low, high) = density
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), &value| {
            (low.min(value), high.max(value))
        });
    let scale = if high > low {
        255.0 / (high - low)
    } else {
        0.0
    };
    from_fn(proxy.width(), proxy.height(), |index| {
        let gray = ((density[index] - low) * scale).round() as u8;
        Rgb([gray; 3])
    })
}

/// Density with the holder (red), backlight (blue), and rebate (green)
/// masks as colored overlays.
fn masks_image(density: &RgbImage, masks: &FrameMasks) -> RgbImage {
    let layers = [
        (&masks.holder, HOLDER_COLOR),
        (&masks.backlight, BACKLIGHT_COLOR),
        (&masks.rebate, REBATE_COLOR),
    ];
    let mut image = density.clone();
    for (index, pixel) in image.pixels_mut().enumerate() {
        for (mask, color) in layers {
            if mask.contains(index) {
                *pixel = blend(*pixel, color);
            }
        }
    }
    image
}

/// Edge candidates of all sides: inliers of the final side line in green,
/// outliers in red, holder-edge candidates in yellow.
fn edges_image(density: &RgbImage, data: &DebugData<'_>) -> RgbImage {
    let mut image = density.clone();
    for side_edges in data.edges {
        let line = data
            .fit
            .sides
            .iter()
            .find(|fit| fit.side == side_edges.side)
            .and_then(|fit| fit.line);
        for candidate in &side_edges.candidates {
            let inlier = line.is_some_and(|line| {
                line.distance(candidate.point) <= data.params.ransac_inlier_distance
            });
            let color = if inlier { INLIER_COLOR } else { OUTLIER_COLOR };
            draw_point(&mut image, candidate.point, color);
        }
        for candidate in &side_edges.holder_edges {
            draw_point(&mut image, candidate.point, HOLDER_EDGE_COLOR);
        }
    }
    image
}

/// Fitted side lines (good in green, weak in orange) and the final crop
/// (magenta).
fn crop_image(density: &RgbImage, data: &DebugData<'_>) -> RgbImage {
    let mut image = density.clone();
    let size = [image.width() as f32, image.height() as f32];
    for side_fit in &data.fit.sides {
        let Some(line) = side_fit.line else { continue };
        let color = if side_fit.weak {
            WEAK_LINE_COLOR
        } else {
            GOOD_LINE_COLOR
        };
        if let Some([a, b]) = line_ends(line.normal, line.offset, size) {
            draw_segment(&mut image, a, b, color);
        }
    }
    let corners = crop_corners(data.geometry.crop, data.geometry.angle_deg, size);
    for (index, &corner) in corners.iter().enumerate() {
        draw_segment(&mut image, corner, corners[(index + 1) % 4], CROP_COLOR);
    }
    image
}

/// Corners of the rotated crop in proxy pixels, as `crop_rotate` cuts it.
fn crop_corners(crop: NormRect, angle_deg: f32, size: [f32; 2]) -> [[f32; 2]; 4] {
    let center = [
        (crop.x + crop.width / 2.0) * size[0],
        (crop.y + crop.height / 2.0) * size[1],
    ];
    let (half_x, half_y) = (crop.width * size[0] / 2.0, crop.height * size[1] / 2.0);
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(sx, sy)| {
        let (x, y) = (sx * half_x, sy * half_y);
        [center[0] + x * cos - y * sin, center[1] + x * sin + y * cos]
    })
}

/// Ends of the line `normal · p = offset` at the image borders along its
/// main direction. `None` for a degenerate normal.
fn line_ends(normal: [f32; 2], offset: f32, size: [f32; 2]) -> Option<[[f32; 2]; 2]> {
    let [nx, ny] = normal;
    if ny.abs() >= nx.abs() {
        // Mostly horizontal: solve y at the left and right border.
        (ny != 0.0).then(|| [0.0, size[0]].map(|x| [x, (offset - nx * x) / ny]))
    } else {
        (nx != 0.0).then(|| [0.0, size[1]].map(|y| [(offset - ny * y) / nx, y]))
    }
}

fn draw_segment(image: &mut RgbImage, a: [f32; 2], b: [f32; 2], color: Rgb<u8>) {
    let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil().max(1.0) as usize;
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let point = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        put(
            image,
            point[0].floor() as i64,
            point[1].floor() as i64,
            color,
        );
    }
}

fn draw_point(image: &mut RgbImage, point: [f32; 2], color: Rgb<u8>) {
    let (x, y) = (point[0].floor() as i64, point[1].floor() as i64);
    for dy in -POINT_RADIUS..=POINT_RADIUS {
        for dx in -POINT_RADIUS..=POINT_RADIUS {
            put(image, x + dx, y + dy, color);
        }
    }
}

/// Sets one pixel. Pixels outside the image are ignored.
fn put(image: &mut RgbImage, x: i64, y: i64, color: Rgb<u8>) {
    if let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y))
        && x < image.width()
        && y < image.height()
    {
        image.put_pixel(x, y, color);
    }
}

fn blend(base: Rgb<u8>, color: Rgb<u8>) -> Rgb<u8> {
    Rgb(std::array::from_fn(|channel| {
        let mixed = f32::from(base[channel]) * (1.0 - OVERLAY_ALPHA)
            + f32::from(color[channel]) * OVERLAY_ALPHA;
        mixed.round() as u8
    }))
}

/// Image of `width × height` from a row-major pixel function.
fn from_fn(width: usize, height: usize, pixel: impl Fn(usize) -> Rgb<u8>) -> RgbImage {
    // The proxy long side is a few thousand pixels at most, far below u32::MAX.
    let (width32, height32) = (width as u32, height as u32);
    RgbImage::from_fn(width32, height32, |x, y| {
        pixel(y as usize * width + x as usize)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_scene::SceneBuilder;
    use crate::{FrameFormat, Polarity, detect_roll};

    #[test]
    fn debug_mode_writes_the_four_images() {
        let image = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.0)
            .build()
            .image;
        let dir = std::env::temp_dir().join(format!("inverso-debug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        detect_roll(
            1,
            |_| Some(image.clone()),
            Polarity::Negative,
            FrameFormat::Mm35,
            &DetectParams::default(),
            Some(&dir),
            |_, _| {},
        );

        for step in ["density", "masks", "edges", "crop"] {
            let path = dir.join(format!("01-p1-{step}.png"));
            let written = image::open(&path).unwrap();
            assert!(written.width() > 0, "{}", path.display());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn crop_corners_follow_the_rotation() {
        let crop = NormRect {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
        };
        let corners = crop_corners(crop, 90.0, [100.0, 100.0]);
        // A 90° clockwise turn moves the top-left corner to the top-right.
        assert!((corners[0][0] - 75.0).abs() < 1e-3 && (corners[0][1] - 25.0).abs() < 1e-3);
    }
}
