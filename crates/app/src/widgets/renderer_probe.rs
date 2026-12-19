//! An empty widget that tells which renderer draws the window: the GPU
//! renderer (`wgpu`) or the software fallback (`tiny-skia`). iced selects
//! the renderer at start and falls back to `tiny-skia` without a message,
//! and only the `wgpu` renderer can draw a `Shader` widget.

use iced::advanced::widget::{Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Theme};

/// An empty element that publishes `on_detect(true)` for the `wgpu`
/// renderer, or `on_detect(false)` for the software renderer, with the
/// first event that it gets.
pub fn renderer_probe<'a, M: 'a>(on_detect: impl Fn(bool) -> M + 'a) -> Element<'a, M> {
    Element::new(RendererProbe {
        on_detect: Box::new(on_detect),
    })
}

struct RendererProbe<'a, M> {
    on_detect: Box<dyn Fn(bool) -> M + 'a>,
}

/// The renderer was published.
#[derive(Default)]
struct Reported(bool);

impl<M> Widget<M, Theme, iced::Renderer> for RendererProbe<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Reported>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Reported::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(0.0), Length::Fixed(0.0))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        _event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        _viewport: &Rectangle,
    ) {
        let reported = tree.state.downcast_mut::<Reported>();
        if !reported.0 {
            reported.0 = true;
            // The first renderer of the fallback pair is `wgpu`.
            let wgpu = matches!(renderer, iced::Renderer::Primary(_));
            shell.publish((self.on_detect)(wgpu));
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }
}
