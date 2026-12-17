# GPU tests in CI: findings for M7-04

Written in M7-01. The CI runners of GitHub have no GPU. This note tells
whether a software adapter can run the `gpu` crate there.

## Software adapters

| Runner | Adapter | How to get it |
|---|---|---|
| Linux (`ubuntu-latest`) | Mesa **lavapipe** (Vulkan on the CPU) | `sudo apt-get install -y mesa-vulkan-drivers`. Ubuntu 24.04 has Mesa 24 or later, so it is new enough. (Lavapipe is conformant from Mesa 22.1.2. Ubuntu 22.04 has only 22.0.1.) |
| Windows (`windows-latest`) | **WARP** (D3D12 on the CPU) | Part of Windows. wgpu finds it as a `Cpu` device on the `dx12` backend. |
| macOS (`macos-latest`) | Metal of the runner | The Apple Silicon runners have a paravirtual Metal device. It is not a software adapter. |

The wgpu project runs its own tests this way: lavapipe on Linux and WARP on
Windows ([wgpu README](https://github.com/gfx-rs/wgpu)). Other wgpu projects
do the same, for example the Vello CI: `mesa-vulkan-drivers`, then
`cargo nextest`.

`WGPU_BACKEND=vulkan` (Linux) or `WGPU_BACKEND=dx12` (Windows) makes sure
that wgpu does not take the GL backend. `GpuContext::new` reads this
variable.

## Measured on the development machine (Linux, Mesa lavapipe, LLVM 23)

- wgpu finds lavapipe (`VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.x86_64.json`).
  The device type is `Cpu`, so `GpuInfo::software` is `true`.
- **The capability check of `GpuContext::new` refuses lavapipe:** its largest
  storage buffer binding is 128 MiB (134 MB). A 60 MP RGBA `f32` frame needs
  960 MB.
- The hardware GPUs of the same machine pass the check and the self-test:
  NVIDIA GeForce GTX 1650 Max-Q (Vulkan) and Intel UHD Graphics CML GT2
  (Vulkan).

## Decision (user choice, D-178)

The GPU tests run **only on the local machine**, not in CI. The CI stays as
it is: no Mesa install, no WARP setup, no test constructor that skips the
60 MP check. The GPU tests of M7-04 skip themselves (they pass) when
`GpuContext::new` finds no usable GPU, so the CI runners pass without a GPU.

The findings above stay here in case this changes later.
