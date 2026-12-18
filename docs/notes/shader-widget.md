# Shader widget: findings for the `gpu` crate (M7)

Prototype: `crates/app/examples/shader_demo.rs` (M0-06; removed in M7-05, its logic is now the frame view widget `crates/app/src/widgets/gpu_view.rs`, D-186).
Checked against the sources of `iced_widget` 0.14.2, `iced_wgpu` 0.14.0, and `wgpu` 27.0.1.

## Versions

- iced 0.14 uses `wgpu` **27.0.1** (`cargo tree -i wgpu`). The workspace pins `wgpu = "=27.0.1"` with `default-features = false` and the features `std` and `wgsl`. These are the features of `iced_wgpu`. The backends come from the iced `wgpu` feature.
- Only one copy of `wgpu` must be in the build. With a second copy, the `wgpu::Device` of iced and the `wgpu::Device` of the `gpu` crate are different types, and the code does not compile.
- `iced::wgpu` also re-exports the crate. The direct dependency is still necessary: the `gpu` crate must not depend on `iced`.

## API

- `iced::widget::shader::{Shader, Program, Primitive, Pipeline, Viewport}` are available with the current iced features (`wgpu`). No new feature is necessary.
- `Program` (widget side): `update` gets the events (here: mouse wheel), `draw` returns a `Primitive` value for each frame. The widget keeps `Program::State`.
- `Primitive` (GPU side): `prepare(&self, &mut Pipeline, &Device, &Queue, bounds, viewport)`, then `draw(&self, &Pipeline, &mut RenderPass)` or `render(&self, &Pipeline, &mut CommandEncoder, target, clip)`.
- `Pipeline::new(&Device, &Queue, TextureFormat)`: iced calls it once for each `Primitive` type and keeps the value in its renderer storage. All instances of this primitive type share it.

## Which device holds the texture

- The texture lives on the **iced renderer device**. iced gives the same `Device` and `Queue` to `Pipeline::new` and to each `prepare`.
- The app cannot give its own device to iced. The iced compositor makes the device itself (`required_features: Features::empty()`, limits `Limits::default()`, then `downlevel_defaults()` as fallback, with `max_bind_groups = 2`).
- In wgpu 27, `Device` and `Queue` are `Clone` (reference counted). `Pipeline::new` can clone them and give them to the `gpu` crate, for example through an `Arc<OnceLock<(Device, Queue)>>` that the primitive carries. This needs no `unsafe` and no fork of iced.

## Lifecycle

1. The first frame that draws the primitive calls `Pipeline::new`. Before this frame, the device is not available to the app.
2. Each frame: `Program::draw` makes a new primitive, then iced calls `prepare` (upload, uniforms) and then `draw` in its render pass. iced submits its command encoder after this.
3. `Pipeline::trim` runs at the end of each frame. The pipeline lives as long as the renderer. If the window or the surface is made again (for example a new renderer), the pipeline and its textures are made again. The `gpu` crate must then also make its resources again.
4. The demo uploads the texture once, in the first `prepare`, and keeps it in the pipeline.

## Limits and consequences for M7

- **Compute in `prepare`.** `prepare` has the `Device` and the `Queue`. The `gpu` crate can encode its compute passes in a separate encoder and call `queue.submit` there. Queue submissions run in order, so the output is ready before iced draws. Long compute work in `prepare` blocks the UI frame.
- **Compute on another thread, same device.** With a cloned `Device` and `Queue`, a worker thread can submit compute work. The texture is then usable by the render pass without a copy. The app must make sure that the texture is not written while a frame samples it (for example, two textures and a swap).
- **Separate device.** A device of the `gpu` crate itself cannot share textures with iced. The output must go through a copy (GPU → memory → GPU). Use this only if the iced device does not have the necessary features or limits.
- **Features and limits.** iced requests no features. Examples: `Rgba32Float` is not filterable (use `Rgba16Float`, a non-filtering sampler as in the demo, or filtering in the shader). `max_bind_groups` is 2. Storage buffers and storage textures have the default limits, or the downlevel limits on old hardware. The compute shaders must fit these limits.
- **Output format.** The render target format comes from `Pipeline::new` (the surface format, often sRGB). The shader writes linear values, and the hardware encodes them.
- **Software renderer.** With `ICED_BACKEND=tiny-skia` the fallback renderer only logs "Custom shader primitive is not supported with this renderer." and draws nothing. The app must detect this and use the `image` widget path.
