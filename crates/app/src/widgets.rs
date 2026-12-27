//! Custom widgets: histogram, tone curve editor, crop overlay, eyedropper
//! overlay, dust mask overlay, zoomable image, XY pad, and film decorations (all `Canvas`),
//! the GPU frame view (`Shader`), a double click wrapper, and a renderer probe.
//!
//! Each widget owns its data and a draw cache. It does not change its data by
//! itself: it publishes an event, and the caller applies the change with the
//! widget setters (Elm architecture). The setters clear the cache, so the
//! canvas redraws only when the data changes.

pub mod crop_overlay;
pub mod curve_editor;
pub mod double_click;
pub mod dust_overlay;
pub mod film;
pub mod gpu_view;
pub mod histogram;
pub mod image_view;
pub mod renderer_probe;
pub mod sample_overlay;
pub mod xy_pad;

pub use crop_overlay::{Crop, CropEvent, CropOverlay, rotate_inside};
pub use curve_editor::CurveEditor;
pub use double_click::on_double_click;
pub use dust_overlay::{AreaOutline, DiscTool, DustEvent, DustOverlay, Mark, MarkKind, Tool};
pub use film::{album, canister, film_progress, sd_card, sprocket_band};
pub use gpu_view::{Failure, GpuPicture, GpuView, GpuViewEvent};
pub use histogram::Histogram;
pub use image_view::{ImageView, PartView, Viewport};
pub use renderer_probe::renderer_probe;
pub use sample_overlay::SampleOverlay;
pub use xy_pad::{XyPad, XyPadEvent};
