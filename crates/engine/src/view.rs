//! The frame or the photo on screen for a viewer that converts on its own GPU
//! device (see [`crate::Engine::view`] and [`crate::SessionEngine::view`]).

use std::sync::Arc;

use inverso_core::{LinearImage, Matrix3, orient};
use inverso_gpu::{Conversion, PrintConversion};
use inverso_print::PreviewLut;

use crate::backend::GpuNotice;
use crate::dust::DustSpots;
use crate::frame_cache::ConversionInput;

/// The conversion input of the frame or the photo on screen, shared with the
/// cache of the engine, so the viewer gets it without a copy.
#[derive(Clone, Debug)]
pub struct ViewInput(Arc<ConversionInput>);

impl ViewInput {
    /// Linear camera RGB after all steps before the conversion; not mirrored
    /// or turned. For a frame, these steps are the flat field, the crop, the
    /// dust fill, the resize, and the slide exposure gain. For a photo, they
    /// are the EXIF orientation, the crop, and the resize.
    pub fn image(&self) -> &LinearImage {
        &self.0.frame.image
    }

    /// Different for each input that the engine makes, so a viewer uploads
    /// the image only when it changes.
    pub fn id(&self) -> u64 {
        self.0.id
    }
}

/// What a viewer needs to show a frame that it converts itself: the same
/// image as [`crate::Engine::render_with_histogram`] gives, as the input,
/// the conversion, and the orientation.
#[derive(Clone, Debug)]
pub struct FrameView {
    pub input: ViewInput,
    pub conversion: Conversion,
    /// The converted image, at most 1600 pixels on the long side and not
    /// mirrored or turned, made on the CPU: for statistics such as a
    /// luminance histogram.
    pub preview: LinearImage,
    /// Horizontal mirror of the converted image, before the turn.
    pub mirror: bool,
    /// Turn of the converted image clockwise, in 90° steps, after the mirror.
    pub quarter_turns: u8,
    /// Size of the shown view at full resolution, turned with the image.
    pub full_width: usize,
    pub full_height: usize,
    /// The dust spots, in the orientation of the shown view.
    pub dust: Option<DustSpots>,
    /// Why the GPU failed, if the CPU made a step of the input instead.
    pub gpu_notice: Option<GpuNotice>,
}

impl FrameView {
    pub(crate) fn new(
        input: Arc<ConversionInput>,
        conversion: Conversion,
        preview: LinearImage,
        (mirror, quarter_turns): (bool, u8),
        dust: Option<DustSpots>,
    ) -> Self {
        let (full_width, full_height) = turned_size(&input, quarter_turns);
        Self {
            gpu_notice: input.frame.gpu_notice.clone(),
            input: ViewInput(input),
            conversion,
            preview,
            mirror,
            quarter_turns,
            full_width,
            full_height,
            dust,
        }
    }
}

/// What a viewer needs to show the print of a photo: the photo, the colors of
/// the film and the paper, and the orientation. It has no grain, no halation,
/// and no other effect of adjacent pixels.
#[derive(Clone, Debug)]
pub struct PrintView {
    pub input: ViewInput,
    lut: PreviewLut,
    camera_to_light: Matrix3,
    /// Horizontal mirror of the converted image, before the turn.
    pub mirror: bool,
    /// Turn of the converted image clockwise, in 90° steps, after the mirror.
    pub quarter_turns: u8,
    /// Size of the shown view at full resolution, turned with the image.
    pub full_width: usize,
    pub full_height: usize,
}

impl PrintView {
    pub(crate) fn new(
        input: Arc<ConversionInput>,
        lut: PreviewLut,
        camera_to_light: Matrix3,
        (mirror, quarter_turns): (bool, u8),
    ) -> Self {
        let (full_width, full_height) = turned_size(&input, quarter_turns);
        Self {
            input: ViewInput(input),
            lut,
            camera_to_light,
            mirror,
            quarter_turns,
            full_width,
            full_height,
        }
    }

    /// The conversion for [`inverso_gpu::ViewPipeline::convert_print`]. The
    /// colors are the same `Arc` until the film, the paper, the print light,
    /// or the LUT size changes.
    pub fn conversion(&self) -> PrintConversion {
        PrintConversion {
            camera_to_light: self.camera_to_light,
            colors: Arc::clone(self.lut.colors()),
            points: self.lut.points(),
            axis: (PreviewLut::AXIS_START, PreviewLut::AXIS_END),
        }
    }

    /// Converts the photo on the CPU, for a viewer without a GPU. The image has
    /// encoded sRGB values and is mirrored and turned.
    pub fn render(&self) -> LinearImage {
        let picture = self.lut.apply(self.input.image(), &self.camera_to_light);
        orient(picture, self.mirror, self.quarter_turns)
    }
}

/// The full size of the view of `input` after the turn.
fn turned_size(input: &ConversionInput, quarter_turns: u8) -> (usize, usize) {
    let (width, height) = (input.frame.full_width, input.frame.full_height);
    if quarter_turns % 2 == 1 {
        (height, width)
    } else {
        (width, height)
    }
}
