//! The frame on screen, converted and drawn on the GPU of the window: the
//! iced `Shader` widget draws the display textures of
//! [`ViewPipeline`] with zoom and pan.
//!
//! The conversion runs on the device of the window renderer, inside
//! `prepare`, and only when the input or the conversion changes; the other
//! frames only draw. The zoom and pan are the same [`Viewport`] as in the
//! image view, so the overlays stay aligned.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use iced::mouse::{self, Cursor};
use iced::widget::shader::{self, Action, Shader};
use iced::{Element, Event, Length, Point, Rectangle, Size};
use inverso_engine::{
    Conversion, FrameView, PrintConversion, PrintView, ViewInput, ViewPipeline, ViewTile,
};

use super::image_view::{PanState, Viewport, pan_cursor, pan_zoom};

/// The id of the next picture.
static NEXT_PICTURE_ID: AtomicU64 = AtomicU64::new(0);

/// Draws the display textures, one tile at a time.
const SHADER: &str = r"
struct Tile {
    // Clip-space corners of the tile: left, top, right, bottom.
    rect: vec4<f32>,
    // Texture coordinates at the top left corner (xy), and their change
    // from the left to the right side (zw).
    origin_along_s: vec4<f32>,
    // Change of the texture coordinates from the top to the bottom side
    // (xy); z is 1 if the target stores linear light.
    along_t_decode: vec4<f32>,
}

@group(0) @binding(0) var<uniform> tile: Tile;
@group(0) @binding(1) var display: texture_2d<f32>;
@group(0) @binding(2) var display_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// The four vertices of a triangle strip over the tile rectangle.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    let corner = vec2<f32>(f32(index & 1u), f32(index >> 1u));
    var out: VertexOut;
    out.position = vec4<f32>(mix(tile.rect.xy, tile.rect.zw, corner), 0.0, 1.0);
    out.uv = tile.origin_along_s.xy
        + corner.x * tile.origin_along_s.zw
        + corner.y * tile.along_t_decode.xy;
    return out;
}

fn srgb_decode(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let encoded = textureSample(display, display_sampler, in.uv).rgb;
    let rgb = select(encoded, srgb_decode(encoded), tile.along_t_decode.z > 0.5);
    return vec4<f32>(rgb, 1.0);
}
";

/// Values of the `Tile` uniform of the shader.
const TILE_VALUES: usize = 12;

/// How the GPU makes the shown colors from the input.
#[derive(Debug)]
enum Colors {
    /// The positive of a scanned frame.
    Frame(Conversion),
    /// The print of a digital photo.
    Print(PrintConversion),
}

/// A frame or a photo that the GPU view converts and shows.
#[derive(Clone, Debug)]
pub struct GpuPicture {
    /// Different for each conversion, so the view converts only when it
    /// changes.
    id: u64,
    input: ViewInput,
    colors: Arc<Colors>,
    mirror: bool,
    quarter_turns: u8,
}

impl GpuPicture {
    pub fn new(view: &FrameView) -> Self {
        Self::with_colors(
            &view.input,
            Colors::Frame(view.conversion.clone()),
            (view.mirror, view.quarter_turns),
        )
    }

    /// The print of a digital photo.
    pub fn of_print(view: &PrintView) -> Self {
        Self::with_colors(
            &view.input,
            Colors::Print(view.conversion()),
            (view.mirror, view.quarter_turns),
        )
    }

    fn with_colors(input: &ViewInput, colors: Colors, (mirror, quarter_turns): (bool, u8)) -> Self {
        Self {
            id: NEXT_PICTURE_ID.fetch_add(1, Ordering::Relaxed),
            input: input.clone(),
            colors: Arc::new(colors),
            mirror,
            quarter_turns,
        }
    }

    /// The same picture, mirrored horizontally if `mirror` is `true` and
    /// then turned `quarter_turns` × 90° clockwise. No new conversion runs.
    pub fn turned(&self, mirror: bool, quarter_turns: u8) -> Self {
        let (mirror, quarter_turns) =
            then_oriented((self.mirror, self.quarter_turns), (mirror, quarter_turns));
        Self {
            mirror,
            quarter_turns,
            ..self.clone()
        }
    }
}

/// The orientation (mirror, then quarter turns clockwise) that has the
/// effect of `first` and then `second`.
fn then_oriented(first: (bool, u8), (mirror, quarter_turns): (bool, u8)) -> (bool, u8) {
    let (first_mirror, first_turns) = first;
    // A mirror after a turn is the opposite turn after a mirror.
    let turns_before = if mirror {
        4 - first_turns % 4
    } else {
        first_turns % 4
    };
    (first_mirror != mirror, (turns_before + quarter_turns) % 4)
}

/// Why the GPU view cannot draw. The GPU part of the widget sets it once;
/// the widget then publishes [`GpuViewEvent::Failed`].
pub type Failure = Arc<OnceLock<String>>;

#[derive(Debug, Clone)]
pub enum GpuViewEvent {
    /// A new zoom or pan.
    Viewport(Viewport),
    /// The window GPU cannot show the picture: the reason.
    Failed(String),
}

/// The `Shader` program that shows a [`GpuPicture`] with a [`Viewport`].
pub struct GpuView<'a> {
    picture: &'a GpuPicture,
    /// Size of the shown view at full resolution, as in the image view.
    size: Size,
    viewport: Viewport,
    failure: &'a Failure,
}

impl<'a> GpuView<'a> {
    pub fn new(
        picture: &'a GpuPicture,
        size: Size,
        viewport: Viewport,
        failure: &'a Failure,
    ) -> Self {
        Self {
            picture,
            size,
            viewport,
            failure,
        }
    }

    pub fn view(self) -> Element<'a, GpuViewEvent> {
        Shader::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

/// Interaction state: the pan drag, and whether the failure was published.
#[derive(Debug, Default)]
pub struct ViewState {
    pan: PanState,
    reported: bool,
}

impl shader::Program<GpuViewEvent> for GpuView<'_> {
    type State = ViewState;
    type Primitive = FramePrimitive;

    fn update(
        &self,
        state: &mut ViewState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<GpuViewEvent>> {
        // The failure comes from a draw, so it is published with the next event.
        if !state.reported
            && let Some(error) = self.failure.get()
        {
            state.reported = true;
            return Some(Action::publish(GpuViewEvent::Failed(error.clone())));
        }
        pan_zoom(
            self.viewport,
            self.size,
            &mut state.pan,
            event,
            bounds,
            cursor,
            GpuViewEvent::Viewport,
        )
    }

    fn draw(&self, _state: &ViewState, _cursor: Cursor, bounds: Rectangle) -> FramePrimitive {
        FramePrimitive {
            picture: self.picture.clone(),
            image_rect: self.viewport.image_rect(bounds.size(), self.size),
            failure: Arc::clone(self.failure),
        }
    }

    fn mouse_interaction(
        &self,
        state: &ViewState,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        pan_cursor(self.viewport, self.size, &state.pan, bounds, cursor)
    }
}

/// What one window frame draws.
#[derive(Debug)]
pub struct FramePrimitive {
    picture: GpuPicture,
    /// The shown image in the coordinates of the widget.
    image_rect: Rectangle,
    failure: Failure,
}

impl shader::Primitive for FramePrimitive {
    type Pipeline = FramePipeline;

    fn prepare(
        &self,
        pipeline: &mut FramePipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &shader::Viewport,
    ) {
        if self.failure.get().is_some() {
            return;
        }
        if let Err(error) = pipeline.prepare(self, device, queue, bounds.size()) {
            tracing::error!("the GPU frame view failed: {error}");
            pipeline.clear();
            // Only the first error is kept; the view stops at it.
            _ = self.failure.set(error);
        }
    }

    fn draw(&self, pipeline: &FramePipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        render_pass.set_pipeline(&pipeline.render);
        for tile in &pipeline.tiles {
            render_pass.set_bind_group(0, &tile.bind_group, &[]);
            render_pass.draw(0..4, 0..1);
        }
        true
    }
}

/// The GPU objects of the view on the window device. iced makes it once and
/// keeps it while the renderer lives; all frame views share it.
pub struct FramePipeline {
    render: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The target stores linear light, so the encoded values are decoded.
    decode: bool,
    view: Result<ViewPipeline, String>,
    /// Ids of the uploaded input and of the last conversion.
    input: Option<u64>,
    picture: Option<u64>,
    tiles: Vec<TileDraw>,
    /// A picture was prepared since the last trim.
    used: bool,
}

/// The uniform buffer and the bind group of one tile.
struct TileDraw {
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl shader::Pipeline for FramePipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let layout = bind_group_layout(device);
        let view = ViewPipeline::new(device).map_err(|error| error.to_string());
        if let Ok(view) = &view {
            tracing::debug!(tiles = ?view.size(), "GPU frame view ready");
        }
        Self {
            render: render_pipeline(device, &layout, format),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("frame view"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            layout,
            decode: format.is_srgb(),
            view,
            input: None,
            picture: None,
            tiles: Vec::new(),
            used: false,
        }
    }

    /// Frees the textures (some hundred MB) when no frame view is on screen.
    fn trim(&mut self) {
        if !self.used {
            self.clear();
        }
        self.used = false;
    }
}

impl FramePipeline {
    /// Uploads a new input, converts a new picture, and places the tiles.
    fn prepare(
        &mut self,
        primitive: &FramePrimitive,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: Size,
    ) -> Result<(), String> {
        self.used = true;
        let view = self.view.as_mut().map_err(|error| error.clone())?;
        let picture = &primitive.picture;
        if self.input != Some(picture.input.id()) {
            self.input = None;
            self.picture = None;
            self.tiles.clear();
            view.upload(device, queue, picture.input.image())
                .map_err(|error| error.to_string())?;
            self.tiles = view
                .tiles()
                .iter()
                .map(|tile| tile_draw(device, &self.layout, &self.sampler, tile))
                .collect();
            self.input = Some(picture.input.id());
        }
        if self.picture != Some(picture.id) {
            let converted = match picture.colors.as_ref() {
                Colors::Frame(conversion) => view.convert(device, queue, conversion),
                Colors::Print(conversion) => view.convert_print(device, queue, conversion),
            };
            converted.map_err(|error| error.to_string())?;
            self.picture = Some(picture.id);
        }
        let (width, height) = view.size();
        let input = Size::new(width as f32, height as f32);
        for (draw, tile) in self.tiles.iter().zip(view.tiles()) {
            let area = Rectangle::new(
                Point::new(tile.x as f32 / input.width, tile.y as f32 / input.height),
                Size::new(
                    tile.width as f32 / input.width,
                    tile.height as f32 / input.height,
                ),
            );
            let placement = TilePlacement::new(
                area,
                (picture.mirror, picture.quarter_turns),
                primitive.image_rect,
                bounds,
            );
            let bytes: Vec<u8> = placement
                .uniform(self.decode)
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect();
            queue.write_buffer(&draw.uniforms, 0, &bytes);
        }
        Ok(())
    }

    fn clear(&mut self) {
        self.tiles.clear();
        self.input = None;
        self.picture = None;
        if let Ok(view) = &mut self.view {
            view.clear();
        }
    }
}

/// Where one tile shows on screen.
#[derive(Debug, PartialEq)]
struct TilePlacement {
    /// Clip-space corners: left, top, right, bottom.
    rect: [f32; 4],
    /// Texture coordinates of the tile at the top left corner of `rect`,
    /// and their change from the left to the right side and from the top
    /// to the bottom side.
    origin: [f32; 2],
    along_s: [f32; 2],
    along_t: [f32; 2],
}

impl TilePlacement {
    /// Places the tile that covers `area` of the input image (normalized
    /// coordinates, before the mirror and the turn), for an image shown at
    /// `image_rect` in a widget of size `bounds`.
    fn new(area: Rectangle, orientation: (bool, u8), image_rect: Rectangle, bounds: Size) -> Self {
        let corner = to_shown(area.position(), orientation);
        let opposite = to_shown(
            Point::new(area.x + area.width, area.y + area.height),
            orientation,
        );
        let shown = Rectangle::new(
            Point::new(corner.x.min(opposite.x), corner.y.min(opposite.y)),
            Size::new((corner.x - opposite.x).abs(), (corner.y - opposite.y).abs()),
        );
        let clip = |point: Point| {
            [
                2.0 * (image_rect.x + point.x * image_rect.width) / bounds.width - 1.0,
                1.0 - 2.0 * (image_rect.y + point.y * image_rect.height) / bounds.height,
            ]
        };
        let [left, top] = clip(shown.position());
        let [right, bottom] = clip(Point::new(shown.x + shown.width, shown.y + shown.height));
        let texture = |s: f32, t: f32| {
            let input = to_input(
                Point::new(shown.x + s * shown.width, shown.y + t * shown.height),
                orientation,
            );
            [
                (input.x - area.x) / area.width,
                (input.y - area.y) / area.height,
            ]
        };
        let origin = texture(0.0, 0.0);
        let difference = |[x, y]: [f32; 2]| [x - origin[0], y - origin[1]];
        Self {
            rect: [left, top, right, bottom],
            origin,
            along_s: difference(texture(1.0, 0.0)),
            along_t: difference(texture(0.0, 1.0)),
        }
    }

    /// The values of the `Tile` uniform of the shader.
    fn uniform(&self, decode: bool) -> [f32; TILE_VALUES] {
        let [left, top, right, bottom] = self.rect;
        [
            left,
            top,
            right,
            bottom,
            self.origin[0],
            self.origin[1],
            self.along_s[0],
            self.along_s[1],
            self.along_t[0],
            self.along_t[1],
            if decode { 1.0 } else { 0.0 },
            0.0,
        ]
    }
}

/// The point of the shown image at the normalized `point` of the input
/// image: mirrored, then turned clockwise, as the engine does.
fn to_shown(point: Point, (mirror, quarter_turns): (bool, u8)) -> Point {
    let mut point = if mirror {
        Point::new(1.0 - point.x, point.y)
    } else {
        point
    };
    for _ in 0..quarter_turns % 4 {
        point = Point::new(1.0 - point.y, point.x);
    }
    point
}

/// The inverse of [`to_shown`].
fn to_input(point: Point, (mirror, quarter_turns): (bool, u8)) -> Point {
    let mut point = point;
    for _ in 0..quarter_turns % 4 {
        point = Point::new(point.y, 1.0 - point.x);
    }
    if mirror {
        point.x = 1.0 - point.x;
    }
    point
}

/// The uniform buffer and the bind group that draw `tile`.
fn tile_draw(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    tile: &ViewTile,
) -> TileDraw {
    let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame view tile"),
        size: (TILE_VALUES * size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("frame view tile"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&tile.display_view()),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    TileDraw {
        uniforms,
        bind_group,
    }
}

fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("frame view"),
        entries: &[
            entry(
                0,
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(
                1,
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
            entry(
                2,
                wgpu::ShaderStages::FRAGMENT,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
        ],
    })
}

// shortcut: the bilinear filter does not blend across a tile edge, so a
// frame larger than one tile (8192 px) can show a faint seam when zoomed in;
// give the tiles a 1-pixel border if a seam shows on real scans.
fn render_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("frame view"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("frame view"),
        bind_group_layouts: &[layout],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("frame view"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use inverso_core::orient_pixels;

    use super::*;

    const EPSILON: f32 = 1e-5;

    fn assert_near(actual: &[f32], expected: &[f32]) {
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(a, e)| (a - e).abs() < EPSILON),
            "expected {expected:?}, got {actual:?}"
        );
    }

    fn whole() -> Rectangle {
        Rectangle::new(Point::ORIGIN, Size::new(1.0, 1.0))
    }

    #[test]
    fn an_upright_tile_fills_the_image_rect() {
        // The image covers the right half of a 200 × 100 widget.
        let image_rect = Rectangle::new(Point::new(100.0, 0.0), Size::new(100.0, 100.0));
        let placement =
            TilePlacement::new(whole(), (false, 0), image_rect, Size::new(200.0, 100.0));
        assert_near(&placement.rect, &[0.0, 1.0, 1.0, -1.0]);
        assert_near(&placement.origin, &[0.0, 0.0]);
        assert_near(&placement.along_s, &[1.0, 0.0]);
        assert_near(&placement.along_t, &[0.0, 1.0]);
    }

    #[test]
    fn tiles_split_the_image_rect_in_the_same_mapping() {
        let image_rect = Rectangle::new(Point::new(0.0, 0.0), Size::new(100.0, 100.0));
        let bounds = Size::new(100.0, 100.0);
        let right = Rectangle::new(Point::new(0.5, 0.0), Size::new(0.5, 1.0));
        let placement = TilePlacement::new(right, (false, 0), image_rect, bounds);
        assert_near(&placement.rect, &[0.0, 1.0, 1.0, -1.0]);
        // Turned once, the right half of the input is the bottom half.
        let turned = TilePlacement::new(right, (false, 1), image_rect, bounds);
        assert_near(&turned.rect, &[-1.0, 0.0, 1.0, -1.0]);
    }

    /// The texture coordinate that the shader samples for each pixel
    /// center of the shown image is the source pixel of `orient_pixels`.
    #[test]
    fn orientation_matches_the_engine_turn_and_mirror() {
        let (width, height) = (3_usize, 2_usize);
        let pixels: Vec<usize> = (0..width * height).collect();
        for mirror in [false, true] {
            for turns in 0..4 {
                let (shown_width, shown_height, expected) =
                    orient_pixels(&pixels, width, height, 1, mirror, turns);
                let placement = TilePlacement::new(
                    whole(),
                    (mirror, turns),
                    Rectangle::new(Point::ORIGIN, Size::new(1.0, 1.0)),
                    Size::new(1.0, 1.0),
                );
                for (index, &source) in expected.iter().enumerate() {
                    let s = ((index % shown_width) as f32 + 0.5) / shown_width as f32;
                    let t = ((index / shown_width) as f32 + 0.5) / shown_height as f32;
                    let u =
                        placement.origin[0] + s * placement.along_s[0] + t * placement.along_t[0];
                    let v =
                        placement.origin[1] + s * placement.along_s[1] + t * placement.along_t[1];
                    let sampled =
                        (v * height as f32) as usize * width + (u * width as f32) as usize;
                    assert_eq!(
                        sampled, source,
                        "mirror {mirror}, turns {turns}, pixel {index}"
                    );
                }
            }
        }
    }

    /// The view pipelines build on a device with the limits that iced asks
    /// for. Without a GPU the test skips itself.
    #[test]
    fn the_pipelines_build_with_the_default_limits_of_iced() {
        use iced::futures::executor::block_on;
        use shader::Pipeline as _;

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let Ok(adapter) =
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let limits = wgpu::Limits {
            max_bind_groups: 2,
            ..wgpu::Limits::default()
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        }))
        .unwrap();
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = FramePipeline::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
        assert!(block_on(device.pop_error_scope()).is_none());
        assert!(pipeline.view.is_ok(), "{:?}", pipeline.view.err());
        assert!(pipeline.decode);
    }

    #[test]
    fn a_turn_of_a_turned_picture_adds_up_as_on_the_pixels() {
        let (width, height) = (3_usize, 2_usize);
        let pixels: Vec<usize> = (0..width * height).collect();
        for (first_mirror, first_turns) in [(false, 1), (true, 1), (true, 3), (false, 2)] {
            for (mirror, turns) in [(false, 1), (true, 0), (true, 1)] {
                let (w, h, once) =
                    orient_pixels(&pixels, width, height, 1, first_mirror, first_turns);
                let (_, _, twice) = orient_pixels(&once, w, h, 1, mirror, turns);
                let (combined_mirror, combined_turns) =
                    then_oriented((first_mirror, first_turns), (mirror, turns));
                let (_, _, combined) =
                    orient_pixels(&pixels, width, height, 1, combined_mirror, combined_turns);
                assert_eq!(combined, twice);
            }
        }
    }
}
