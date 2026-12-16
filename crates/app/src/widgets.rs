//! Custom `Canvas` widgets: histogram, tone curve editor, crop overlay,
//! eyedropper overlay, zoomable image, and film decorations.
//!
//! Each widget owns its data and a draw cache. It does not change its data by
//! itself: it publishes an event, and the caller applies the change with the
//! widget setters (Elm architecture). The setters clear the cache, so the
//! canvas redraws only when the data changes.

pub mod crop_overlay;
pub mod curve_editor;
pub mod film;
pub mod histogram;
pub mod image_view;
pub mod sample_overlay;

pub use crop_overlay::{Crop, CropEvent, CropOverlay, rotate_inside};
pub use curve_editor::CurveEditor;
pub use film::{album, canister, film_progress, sprocket_band};
pub use histogram::Histogram;
pub use image_view::{ImageView, Viewport};
pub use sample_overlay::SampleOverlay;
