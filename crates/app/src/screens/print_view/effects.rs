//! The visible area of a print with grain, halation, and all other effects.
//! A render that nobody needs any more gets a cancel. The engine cannot stop a
//! render on the CPU, so that one continues in the background, and the next one
//! waits for its end.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use iced::widget::image;
use iced::{Element, Point, Rectangle, Size};
use inverso_engine::PrintPart;

use crate::widgets::{PartView, Viewport};

/// A render of a part of a print with all effects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub photo: usize,
    pub part: PrintPart,
    /// Screen pixels for each pixel of the photo.
    pub scale: f32,
    /// Time before the render starts. A cancel in this time stops it also on
    /// the CPU.
    pub delay: Duration,
    /// Different for each request, because the settings can change between two
    /// requests for the same part.
    pub revision: u64,
}

/// A finished render, ready for display.
#[derive(Clone, Debug)]
pub struct Rendered {
    /// The part that the picture shows, which can be larger than the request.
    pub part: PrintPart,
    pub picture: image::Handle,
    /// Why the GPU failed, if the CPU made the picture for this reason.
    pub gpu_notice: Option<String>,
}

/// The part on screen and the renders behind it.
#[derive(Debug, Default)]
pub struct EffectsPreview {
    /// The render that the user waits for.
    wanted: Option<Request>,
    /// The render that uses the engine. It can be older than `wanted`.
    running: Option<(Request, Arc<AtomicBool>)>,
    shown: Option<Rendered>,
}

impl EffectsPreview {
    /// Asks for `request`. [`Self::start`] tells when its render can run. The
    /// part on screen stays until then, and the running render gets a cancel.
    pub fn ask(&mut self, request: Request) {
        self.cancel_running();
        self.wanted = Some(request);
    }

    /// Goes back to the colors only: the part on screen, the waiting request,
    /// and the running render are not needed any more.
    pub fn drop_all(&mut self) {
        self.shown = None;
        self.wanted = None;
        self.cancel_running();
    }

    fn cancel_running(&self) {
        if let Some((_, cancel)) = &self.running {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// The request whose render must start now, with its cancel flag; `None` while
    /// a render runs.
    pub fn start(&mut self) -> Option<(Request, Arc<AtomicBool>)> {
        if self.running.is_some() {
            return None;
        }
        self.running = self.wanted.map(|request| (request, Arc::default()));
        self.running.clone()
    }

    /// Takes the result of the render of `request` and shows it if the user
    /// still waits for it. Returns the error to show.
    pub fn finish(&mut self, request: Request, result: Result<Rendered, String>) -> Option<String> {
        self.running = None;
        if self.wanted != Some(request) {
            return None;
        }
        self.wanted = None;
        match result {
            Ok(rendered) => {
                self.shown = Some(rendered);
                None
            }
            Err(error) => {
                self.shown = None;
                Some(error)
            }
        }
    }

    /// The user waits for a render.
    pub fn is_pending(&self) -> bool {
        self.wanted.is_some()
    }

    /// The user looks at the effects or waits for them.
    pub fn is_active(&self) -> bool {
        self.is_pending() || self.is_shown()
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// The part on screen, for a layer over the print of `size` at `viewport`.
    pub fn view<'a, M: 'a>(&'a self, size: Size, viewport: Viewport) -> Option<Element<'a, M>> {
        let Rendered { part, picture, .. } = self.shown.as_ref()?;
        let area = Rectangle::new(
            Point::new(part.x as f32, part.y as f32),
            Size::new(part.width as f32, part.height as f32),
        );
        Some(PartView::new(picture, area, size, viewport).view())
    }
}

/// The part of a print of `size` that shows at `viewport` in an image area of
/// `bounds`, in pixels of the print; `None` if nothing shows.
pub fn visible_part(viewport: Viewport, bounds: Size, size: Size) -> Option<PrintPart> {
    let area = Rectangle::with_size(bounds);
    let print = viewport.image_rect(bounds, size);
    let visible = area.intersection(&print)?;
    let scale = viewport.scale(bounds, size);
    // A pixel that shows only in part is in the part too.
    let range = |start: f32, length: f32, limit: f32| {
        let first = (start / scale).floor().max(0.0);
        let last = ((start + length) / scale).ceil().min(limit);
        (first as usize, (last - first) as usize)
    };
    let (x, width) = range(visible.x - print.x, visible.width, size.width);
    let (y, height) = range(visible.y - print.y, visible.height, size.height);
    (width > 0 && height > 0).then_some(PrintPart {
        x,
        y,
        width,
        height,
    })
}

/// The render stops when the screen closes.
impl Drop for EffectsPreview {
    fn drop(&mut self) {
        self.drop_all();
    }
}

#[cfg(test)]
impl EffectsPreview {
    pub fn wanted(&self) -> Option<Request> {
        self.wanted
    }

    pub fn running(&self) -> Option<Request> {
        self.running.as_ref().map(|(request, _)| *request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRINT: Size = Size::new(3000.0, 2000.0);

    #[test]
    fn a_render_that_is_not_needed_gets_a_cancel() {
        let end_preview: [fn(EffectsPreview); 2] = [|mut effects| effects.drop_all(), drop];
        for end in end_preview {
            let mut effects = EffectsPreview::default();
            effects.ask(Request {
                photo: 0,
                part: visible_part(Viewport::fit(), PRINT, PRINT).unwrap(),
                scale: 1.0,
                delay: Duration::ZERO,
                revision: 1,
            });
            let (_, cancel) = effects.start().unwrap();
            assert!(!cancel.load(Ordering::Relaxed));

            end(effects);

            assert!(cancel.load(Ordering::Relaxed));
        }
    }

    #[test]
    fn the_visible_part_is_the_image_area_at_full_size() {
        let viewport = Viewport::fit().actual_pixels();

        let part = visible_part(viewport, Size::new(800.0, 601.0), PRINT);

        // Half a pixel shows at the top and at the bottom.
        let expected = PrintPart {
            x: 1100,
            y: 699,
            width: 800,
            height: 602,
        };
        assert_eq!(part, Some(expected));
    }

    #[test]
    fn a_zoom_changes_the_visible_part() {
        let bounds = Size::new(750.0, 500.0);
        assert_eq!(
            visible_part(Viewport::fit(), bounds, PRINT),
            Some(PrintPart {
                x: 0,
                y: 0,
                width: 3000,
                height: 2000,
            })
        );
        // Half a pixel shows at the left and at the right.
        let double = Viewport::fit().zoomed(8.0, Point::new(375.0, 250.0), bounds, PRINT);
        assert_eq!(double.chosen_scale(), Some(2.0));
        assert_eq!(
            visible_part(double, bounds, PRINT).map(|part| (part.width, part.height)),
            Some((376, 250))
        );
    }

    #[test]
    fn a_print_smaller_than_the_image_area_is_visible_in_full() {
        let viewport = Viewport::fit().actual_pixels();

        let part = visible_part(viewport, Size::new(4000.0, 2500.0), PRINT);

        let expected = PrintPart {
            x: 0,
            y: 0,
            width: 3000,
            height: 2000,
        };
        assert_eq!(part, Some(expected));
        assert_eq!(visible_part(viewport, Size::ZERO, PRINT), None);
    }
}
