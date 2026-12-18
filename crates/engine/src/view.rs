//! The frame on screen for a viewer that converts on its own GPU device
//! (see [`crate::Engine::view`]).

use std::sync::Arc;

use inverso_core::LinearImage;
use inverso_gpu::Conversion;

use crate::backend::GpuNotice;
use crate::dust::DustSpots;
use crate::frame_cache::ConversionInput;

/// The conversion input of the frame on screen, shared with the frame
/// cache of the engine, so the viewer gets it without a copy.
#[derive(Clone, Debug)]
pub struct ViewInput(Arc<ConversionInput>);

impl ViewInput {
    /// Linear camera RGB after the flat field, the crop, the dust fill, the
    /// resize, and the slide exposure gain; not mirrored or turned.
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
        let (width, height) = (input.frame.full_width, input.frame.full_height);
        let (full_width, full_height) = if quarter_turns % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        };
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
