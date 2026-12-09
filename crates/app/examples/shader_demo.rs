//! Shows a generated `Rgba32Float` texture with the iced `Shader` widget.
//! The mouse wheel zooms around the center.
//!
//! Run with `cargo run -p inverso-app --example shader_demo`.

use iced::widget::shader::{self, Shader, Viewport};
use iced::{Element, Length, Rectangle, mouse};

const PATTERN_SIZE: u32 = 256;
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 32.0;
const ZOOM_STEP: f32 = 1.1;

const SHADER: &str = r"
struct Uniforms { zoom: vec4<f32> }

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(0) @binding(1) var pattern: texture_2d<f32>;
@group(0) @binding(2) var pattern_sampler: sampler;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// One triangle that covers the whole viewport; the render pass viewport is the widget bounds.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let uv = (in.uv - 0.5) / uniforms.zoom.x + 0.5;
    return vec4<f32>(textureSample(pattern, pattern_sampler, uv).rgb, 1.0);
}
";

fn main() -> iced::Result {
    iced::application(|| PatternView, |_: &mut PatternView, _: ()| {}, view)
        .title("Inverso shader demo")
        .run()
}

fn view(program: &PatternView) -> Element<'_, ()> {
    Shader::new(program)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The shader program. The zoom is widget state, because nothing outside the widget uses it.
struct PatternView;

struct Zoom(f32);

impl Default for Zoom {
    fn default() -> Self {
        Self(1.0)
    }
}

impl<Message> shader::Program<Message> for PatternView {
    type State = Zoom;
    type Primitive = PatternPrimitive;

    fn update(
        &self,
        state: &mut Zoom,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        let iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) = event else {
            return None;
        };
        if !cursor.is_over(bounds) {
            return None;
        }
        let steps = match delta {
            mouse::ScrollDelta::Lines { y, .. } => *y,
            mouse::ScrollDelta::Pixels { y, .. } => *y / 50.0,
        };
        state.0 = (state.0 * ZOOM_STEP.powf(steps)).clamp(MIN_ZOOM, MAX_ZOOM);
        Some(shader::Action::request_redraw().and_capture())
    }

    fn draw(&self, state: &Zoom, _cursor: mouse::Cursor, _bounds: Rectangle) -> PatternPrimitive {
        PatternPrimitive { zoom: state.0 }
    }
}

/// What one frame draws: only the zoom changes between frames.
#[derive(Debug)]
struct PatternPrimitive {
    zoom: f32,
}

impl shader::Primitive for PatternPrimitive {
    type Pipeline = PatternPipeline;

    fn prepare(
        &self,
        pipeline: &mut PatternPipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _bounds: &Rectangle,
        _viewport: &Viewport,
    ) {
        if pipeline.bind_group.is_none() {
            pipeline.upload_pattern(device, queue);
        }
        let uniforms: Vec<u8> = [self.zoom, 0.0, 0.0, 0.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        queue.write_buffer(&pipeline.uniforms, 0, &uniforms);
    }

    fn draw(&self, pipeline: &PatternPipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some(bind_group) = &pipeline.bind_group else {
            return true;
        };
        render_pass.set_pipeline(&pipeline.render_pipeline);
        render_pass.set_bind_group(0, bind_group, &[]);
        render_pass.draw(0..3, 0..1);
        true
    }
}

/// GPU objects shared by all `PatternPrimitive`s. iced makes it once, on its own device.
struct PatternPipeline {
    render_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Holds the pattern texture; `None` until the first `prepare`.
    bind_group: Option<wgpu::BindGroup>,
}

impl shader::Pipeline for PatternPipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pattern shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pattern bind group layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    // iced requests no device features, so 32-bit float textures are not filterable.
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pattern pipeline layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pattern pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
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
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pattern uniforms"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pattern sampler"),
            ..wgpu::SamplerDescriptor::default()
        });

        Self {
            render_pipeline,
            bind_group_layout,
            uniforms,
            sampler,
            bind_group: None,
        }
    }
}

impl PatternPipeline {
    /// Makes the test pattern texture on the renderer device and binds it.
    fn upload_pattern(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let size = wgpu::Extent3d {
            width: PATTERN_SIZE,
            height: PATTERN_SIZE,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pattern texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &pattern_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(PATTERN_SIZE * 16),
                rows_per_image: Some(PATTERN_SIZE),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pattern bind group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        }));
    }
}

/// A linear gradient (red to the right, green down) with a checker, so the zoom is easy to see.
fn pattern_bytes() -> Vec<u8> {
    let last = (PATTERN_SIZE - 1) as f32;
    (0..PATTERN_SIZE)
        .flat_map(|y| (0..PATTERN_SIZE).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let checker = if (x / 32 + y / 32) % 2 == 0 { 1.0 } else { 0.6 };
            [
                x as f32 / last * checker,
                y as f32 / last * checker,
                0.25,
                1.0,
            ]
        })
        .flat_map(f32::to_le_bytes)
        .collect()
}
