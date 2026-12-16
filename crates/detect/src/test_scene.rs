//! Synthetic scans for the detection tests: holder, film strip with rebate,
//! image area, and optional sprocket holes, gaps, edge print, mount, and shadows.

use inverso_core::LinearImage;
use inverso_core::image::CHANNELS;

use crate::gradient::Gradients;
use crate::mask::Mask;
use crate::masks::{RollEstimates, frame_masks};
use crate::params::DetectParams;
use crate::proxy::Proxy;
use crate::scanlines::{SideEdges, scan_side};
use crate::{Polarity, Side};

const WIDTH: usize = 600;
const HEIGHT: usize = 400;
/// Half size of the image area (ratio 1.5, as 35mm).
pub(crate) const IMAGE_HALF: (f32, f32) = (210.0, 140.0);
/// Half size of the holder opening.
const OPENING_HALF: (f32, f32) = (250.0, 180.0);
/// Half size of the mount opening: smaller than the image area.
const MOUNT_HALF: (f32, f32) = (200.0, 130.0);
/// Half size of a holder opening with a 12 px rebate ring: less than 10% of the scan.
const NARROW_OPENING_HALF: (f32, f32) = (222.0, 152.0);
/// Half size of a holder opening that covers the top and bottom of the image area.
const ON_IMAGE_OPENING_HALF: (f32, f32) = (250.0, 125.0);
/// Height of the dense sky band at the top of the image area.
const SKY_HEIGHT: f32 = 60.0;
/// Negative image density: center and amplitude of the texture.
const NEGATIVE_IMAGE_DENSITY: (f32, f32) = (0.9, 0.5);
/// Density of a thin (underexposed) negative image, near the film base.
const THIN_IMAGE_DENSITY: (f32, f32) = (0.4, 0.2);
/// Half height of the film strip. The film fills the holder opening.
const FILM_HALF_HEIGHT: f32 = 190.0;
/// Half height of the film strip with gaps to the holder.
const FILM_HALF_HEIGHT_WITH_GAPS: f32 = 172.0;
/// Distance range of the sprocket holes from the strip center line.
const SPROCKET_ROWS: (f32, f32) = (150.0, 162.0);
/// Sprocket hole width and period along the strip.
const SPROCKET_WIDTH: f32 = 10.0;
const SPROCKET_PERIOD: f32 = 30.0;
/// Edge print area below the image area: rows and columns of the marks.
const PRINT_ROWS: (f32, f32) = (144.0, 156.0);
const PRINT_COLUMNS: (f32, f32) = (-150.0, 50.0);
const PRINT_MARK_WIDTH: f32 = 8.0;
const PRINT_PERIOD: f32 = 20.0;
/// Width of the dark shadow band at the right side of the image area.
const SHADOW_WIDTH: f32 = 25.0;
/// Rows of the shadow band (from the top of the image area): about 30% of
/// the side, because a shadow with a straight border along the full side
/// looks the same as the image edge.
const SHADOW_ROWS: (f32, f32) = (-140.0, -56.0);
/// Columns and half height of a thin strip with the film base color in the
/// left part of the image area (a tree trunk), inside the left search range.
const BASE_STRIP_COLUMNS: (f32, f32) = (-150.0, -130.0);
const BASE_STRIP_HALF_HEIGHT: f32 = 100.0;
/// Width of the blur of an out-of-focus holder edge, inward from the
/// opening, and the density it adds at the opening.
const SOFT_HOLDER_WIDTH: f32 = 12.0;
const SOFT_HOLDER_DENSITY: f32 = 2.5;
/// Faint negative image: density above the film base, reached over a soft
/// edge of `FAINT_EDGE_WIDTH` px. The blurred gradient stays below `G_min`.
const FAINT_IMAGE_DENSITY: f32 = 0.10;
pub(crate) const FAINT_EDGE_WIDTH: f32 = 6.0;
/// Subsamples per axis, so that the edges are smooth.
const SUBSAMPLES: usize = 3;

const NEGATIVE_BASE: [f32; CHANNELS] = [0.30, 0.18, 0.10];
/// About 2.5 density above the film base, as on real scans.
const NEGATIVE_HOLDER: f32 = 0.0006;
/// Dense sky of a well-exposed negative: 1.5 density above the film base.
const NEGATIVE_SKY_DENSITY: f32 = 1.5;
const NEGATIVE_BACKLIGHT: f32 = 0.9;
const NEGATIVE_PRINT_DENSITY: f32 = 0.8;
const NEGATIVE_SHADOW_DENSITY: f32 = 0.03;
const SLIDE_HOLDER: f32 = 0.0003;
const SLIDE_REBATE: f32 = 0.003;
const SLIDE_REBATE_LIKE_HOLDER: f32 = 0.0004;
const SLIDE_BACKLIGHT: f32 = 1.0;
const SLIDE_PRINT: f32 = 0.2;
const SLIDE_SHADOW: f32 = 0.01;

/// Ground truth of one pixel center.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Region {
    Holder,
    Backlight,
    Rebate,
    EdgePrint,
    Image,
}

/// Synthetic scan with the region of each pixel.
pub(crate) struct Scene {
    pub image: LinearImage,
    pub labels: Vec<Region>,
    pub rebate_color: [f32; CHANNELS],
    frame_angle_deg: f32,
    image_half: (f32, f32),
}

impl Scene {
    /// Center of the scan in pixels.
    pub fn center(&self) -> (usize, usize) {
        (WIDTH / 2, HEIGHT / 2)
    }

    /// Signed distance in pixels of a continuous position to the true image
    /// edge of `side`. Positive values are outside the image area.
    pub fn edge_distance(&self, side: Side, point: [f32; 2]) -> f32 {
        let (u, v) = to_local((point[0], point[1]), self.frame_angle_deg);
        match side {
            Side::Left => -u - self.image_half.0,
            Side::Right => u - self.image_half.0,
            Side::Top => -v - self.image_half.1,
            Side::Bottom => v - self.image_half.1,
        }
    }

    /// Share of the scan pixels in `region`.
    pub fn region_share(&self, region: Region) -> f32 {
        self.region_mask(region).count() as f32 / self.labels.len() as f32
    }

    /// Indices of the `region` pixels without another region within `slack` pixels.
    pub fn deep_pixels(&self, region: Region, slack: usize) -> Vec<usize> {
        let deep = self.region_mask(region).erode(slack);
        (0..self.labels.len())
            .filter(|&i| deep.contains(i))
            .collect()
    }

    fn region_mask(&self, region: Region) -> Mask {
        Mask::from_fn(WIDTH, HEIGHT, |index| self.labels[index] == region)
    }
}

/// Builder of a [`Scene`]. The frame and the holder turn around the scan center.
pub(crate) struct SceneBuilder {
    polarity: Polarity,
    frame_angle_deg: f32,
    holder_angle_deg: f32,
    sprocket_holes: bool,
    film_gaps: bool,
    edge_print: bool,
    opening_half: (f32, f32),
    opening_shift: (f32, f32),
    negative_density: (f32, f32),
    dark_shadows: bool,
    dense_sky: bool,
    rebate_like_holder: bool,
    base_strip: bool,
    soft_holder: bool,
    faint_image: bool,
    image_half: (f32, f32),
}

impl SceneBuilder {
    pub fn new(polarity: Polarity) -> Self {
        Self {
            polarity,
            frame_angle_deg: 0.0,
            holder_angle_deg: 0.0,
            sprocket_holes: false,
            film_gaps: false,
            edge_print: false,
            opening_half: OPENING_HALF,
            opening_shift: (0.0, 0.0),
            negative_density: NEGATIVE_IMAGE_DENSITY,
            dark_shadows: false,
            dense_sky: false,
            rebate_like_holder: false,
            base_strip: false,
            soft_holder: false,
            faint_image: false,
            image_half: IMAGE_HALF,
        }
    }

    /// Image area with `half` size, for other film formats.
    pub fn image_area(mut self, half: (f32, f32)) -> Self {
        self.image_half = half;
        self
    }

    /// Rotation of the film, positive = clockwise.
    pub fn frame_angle(mut self, degrees: f32) -> Self {
        self.frame_angle_deg = degrees;
        self
    }

    /// Rotation of the holder, positive = clockwise.
    pub fn holder_angle(mut self, degrees: f32) -> Self {
        self.holder_angle_deg = degrees;
        self
    }

    /// Sprocket holes in the rebate above and below the image area.
    pub fn sprocket_holes(mut self) -> Self {
        self.sprocket_holes = true;
        self
    }

    /// Backlight gaps between the film strip and the holder.
    pub fn film_gaps(mut self) -> Self {
        self.film_gaps = true;
        self
    }

    /// Text-like marks in the rebate below the image area.
    pub fn edge_print(mut self) -> Self {
        self.edge_print = true;
        self
    }

    /// Holder on all four sides over the image area, as a slide mount.
    pub fn mount(mut self) -> Self {
        self.opening_half = MOUNT_HALF;
        self
    }

    /// Holder opening that shows only a narrow rebate ring around the image area.
    pub fn narrow_rebate(mut self) -> Self {
        self.opening_half = NARROW_OPENING_HALF;
        self
    }

    /// Holder opening that covers the top and bottom of the image area, so
    /// the holder touches the image area there.
    pub fn holder_on_image(mut self) -> Self {
        self.opening_half = ON_IMAGE_OPENING_HALF;
        self
    }

    /// Holder opening with `half` size, moved by `shift` from the scan
    /// center (in holder coordinates, before the holder rotation).
    pub fn opening(mut self, half: (f32, f32), shift: (f32, f32)) -> Self {
        self.opening_half = half;
        self.opening_shift = shift;
        self
    }

    /// Very dense band (a bright sky) at the top of the negative image area.
    pub fn dense_sky(mut self) -> Self {
        self.dense_sky = true;
        self
    }

    /// Negative image with low density (0.2–0.6), so it is bright.
    pub fn thin_image(mut self) -> Self {
        self.negative_density = THIN_IMAGE_DENSITY;
        self
    }

    /// Shadows near the rebate level at the upper part of the right side of
    /// the image area.
    pub fn dark_shadows(mut self) -> Self {
        self.dark_shadows = true;
        self
    }

    /// Slide rebate almost as dark as the holder.
    pub fn rebate_like_holder(mut self) -> Self {
        self.rebate_like_holder = true;
        self
    }

    /// Thin vertical strip with the film base color in the image area, not
    /// connected to the rebate.
    pub fn base_strip(mut self) -> Self {
        self.base_strip = true;
        self
    }

    /// Negative only: out-of-focus holder edge. Its blur adds density to the
    /// film inside the opening, up to `SOFT_HOLDER_WIDTH` from it.
    pub fn soft_holder(mut self) -> Self {
        self.soft_holder = true;
        self
    }

    /// Negative only: flat image area a little denser than the film base,
    /// with a soft edge.
    pub fn faint_image(mut self) -> Self {
        self.faint_image = true;
        self
    }

    pub fn build(&self) -> Scene {
        let step = 1.0 / SUBSAMPLES as f32;
        let mut data = Vec::with_capacity(WIDTH * HEIGHT * CHANNELS);
        let mut labels = Vec::with_capacity(WIDTH * HEIGHT);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let mut sum = [0.0; CHANNELS];
                for sy in 0..SUBSAMPLES {
                    for sx in 0..SUBSAMPLES {
                        let point = (
                            x as f32 + (sx as f32 + 0.5) * step,
                            y as f32 + (sy as f32 + 0.5) * step,
                        );
                        let rgb = self.holder_blur(self.color(self.region_at(point), point), point);
                        sum.iter_mut().zip(rgb).for_each(|(s, v)| *s += v);
                    }
                }
                let samples = (SUBSAMPLES * SUBSAMPLES) as f32;
                data.extend(sum.map(|s| s / samples));
                labels.push(self.region_at((x as f32 + 0.5, y as f32 + 0.5)));
            }
        }
        Scene {
            image: LinearImage::try_new(WIDTH, HEIGHT, data).unwrap(),
            labels,
            rebate_color: self.rebate_color(),
            frame_angle_deg: self.frame_angle_deg,
            image_half: self.image_half,
        }
    }

    fn region_at(&self, point: (f32, f32)) -> Region {
        let (hx, hy) = to_local(point, self.holder_angle_deg);
        let (hx, hy) = (hx - self.opening_shift.0, hy - self.opening_shift.1);
        let opening = self.opening_half;
        if hx.abs() >= opening.0 || hy.abs() >= opening.1 {
            return Region::Holder;
        }
        let (u, v) = to_local(point, self.frame_angle_deg);
        let film_half_height = if self.film_gaps {
            FILM_HALF_HEIGHT_WITH_GAPS
        } else {
            FILM_HALF_HEIGHT
        };
        if v.abs() >= film_half_height || self.is_sprocket_hole(u, v) {
            Region::Backlight
        } else if u.abs() < self.image_half.0 && v.abs() < self.image_half.1 {
            Region::Image
        } else if self.is_edge_print(u, v) {
            Region::EdgePrint
        } else {
            Region::Rebate
        }
    }

    fn is_sprocket_hole(&self, u: f32, v: f32) -> bool {
        self.sprocket_holes
            && (SPROCKET_ROWS.0..SPROCKET_ROWS.1).contains(&v.abs())
            && u.rem_euclid(SPROCKET_PERIOD) < SPROCKET_WIDTH
    }

    fn is_edge_print(&self, u: f32, v: f32) -> bool {
        self.edge_print
            && (PRINT_ROWS.0..PRINT_ROWS.1).contains(&v)
            && (PRINT_COLUMNS.0..PRINT_COLUMNS.1).contains(&u)
            && u.rem_euclid(PRINT_PERIOD) < PRINT_MARK_WIDTH
    }

    fn color(&self, region: Region, point: (f32, f32)) -> [f32; CHANNELS] {
        let (u, v) = to_local(point, self.frame_angle_deg);
        let in_shadow = self.dark_shadows
            && u > self.image_half.0 - SHADOW_WIDTH
            && (SHADOW_ROWS.0..SHADOW_ROWS.1).contains(&v);
        let in_sky = self.dense_sky && v < SKY_HEIGHT - self.image_half.1;
        let in_base_strip = self.base_strip
            && (BASE_STRIP_COLUMNS.0..BASE_STRIP_COLUMNS.1).contains(&u)
            && v.abs() < BASE_STRIP_HALF_HEIGHT;
        match (self.polarity, region) {
            (Polarity::Negative, Region::Holder) => [NEGATIVE_HOLDER; CHANNELS],
            (Polarity::Negative, Region::Backlight) => [NEGATIVE_BACKLIGHT; CHANNELS],
            (Polarity::Negative, Region::Rebate) => NEGATIVE_BASE,
            (Polarity::Negative, Region::EdgePrint) => negative(NEGATIVE_PRINT_DENSITY),
            (Polarity::Negative, Region::Image) if in_shadow => negative(NEGATIVE_SHADOW_DENSITY),
            (Polarity::Negative, Region::Image) if in_sky => negative(NEGATIVE_SKY_DENSITY),
            (Polarity::Negative, Region::Image) if in_base_strip => NEGATIVE_BASE,
            (Polarity::Negative, Region::Image) if self.faint_image => {
                let inside = (self.image_half.0 - u.abs()).min(self.image_half.1 - v.abs());
                negative(FAINT_IMAGE_DENSITY * (inside / FAINT_EDGE_WIDTH).min(1.0))
            }
            (Polarity::Negative, Region::Image) => {
                let (center, amplitude) = self.negative_density;
                negative(center + amplitude * texture(u, v))
            }
            (Polarity::Slide, Region::Holder) => [SLIDE_HOLDER; CHANNELS],
            (Polarity::Slide, Region::Backlight) => [SLIDE_BACKLIGHT; CHANNELS],
            (Polarity::Slide, Region::Rebate) => self.rebate_color(),
            (Polarity::Slide, Region::EdgePrint) => [SLIDE_PRINT; CHANNELS],
            (Polarity::Slide, Region::Image) if in_shadow => [SLIDE_SHADOW; CHANNELS],
            // Image luminance 0.05–0.55, below the backlight limit.
            (Polarity::Slide, Region::Image) => [0.3 + 0.25 * texture(u, v); CHANNELS],
        }
    }

    /// Adds the blur of an out-of-focus holder edge to a pixel inside the opening.
    fn holder_blur(&self, rgb: [f32; CHANNELS], point: (f32, f32)) -> [f32; CHANNELS] {
        let (hx, hy) = to_local(point, self.holder_angle_deg);
        let (hx, hy) = (hx - self.opening_shift.0, hy - self.opening_shift.1);
        let distance = (self.opening_half.0 - hx.abs()).min(self.opening_half.1 - hy.abs());
        if !self.soft_holder || !(0.0..SOFT_HOLDER_WIDTH).contains(&distance) {
            return rgb;
        }
        let density = SOFT_HOLDER_DENSITY * (1.0 - distance / SOFT_HOLDER_WIDTH).powi(2);
        rgb.map(|value| value * 10f32.powf(-density))
    }

    fn rebate_color(&self) -> [f32; CHANNELS] {
        match self.polarity {
            Polarity::Negative => NEGATIVE_BASE,
            Polarity::Slide if self.rebate_like_holder => [SLIDE_REBATE_LIKE_HOLDER; CHANNELS],
            Polarity::Slide => [SLIDE_REBATE; CHANNELS],
        }
    }
}

/// Edge candidates of the four sides of `scene`, first pass, default parameters.
pub(crate) fn detect_edges(scene: &Scene, polarity: Polarity) -> Vec<SideEdges> {
    let params = DetectParams::default();
    let proxy = Proxy::new(&scene.image, params.proxy_long_side, params.blur_sigma);
    let masks = frame_masks(&proxy, polarity, &params, RollEstimates::default());
    let gradients = Gradients::new(proxy.blurred_density(), proxy.width());
    Side::ALL
        .map(|side| scan_side(&proxy, &gradients, &masks, polarity, side, &params, None))
        .to_vec()
}

/// Film base color with `density` added in each channel.
fn negative(density: f32) -> [f32; CHANNELS] {
    NEGATIVE_BASE.map(|base| base * 10f32.powf(-density))
}

/// Smooth picture content between -1 and 1, fixed to the film.
fn texture(u: f32, v: f32) -> f32 {
    (u / 23.0).sin() * (v / 17.0).cos()
}

/// Position relative to the scan center in a frame turned by `angle_deg`
/// clockwise (y down): the inverse rotation of the point.
fn to_local(point: (f32, f32), angle_deg: f32) -> (f32, f32) {
    let (x, y) = (point.0 - WIDTH as f32 / 2.0, point.1 - HEIGHT as f32 / 2.0);
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    (x * cos + y * sin, -x * sin + y * cos)
}
