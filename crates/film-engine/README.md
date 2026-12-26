# inverso-film-engine

The spectral simulation of film and paper, on the CPU. `inverso-print` uses it for the prints of
digital photos. This crate has no GPU code.

## Source

| Part | Repository | Authors |
|---|---|---|
| Original simulation (Python) and film data | [andreavolpato/spektrafilm](https://github.com/andreavolpato/spektrafilm), version 0.3.4, commit `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc` | Andrea Volpato |
| Port to Rust | [turbasvin/spektrafilm-rs](https://github.com/turbasvin/spektrafilm-rs), version 0.1.2, commit `9dd59b0` | turbasvin |
| Fork with corrections | [MedaiP90/spektrafilm-rs](https://github.com/MedaiP90/spektrafilm-rs), tag `v0.2.0-inverso.1`, commit `747489f76a0fba2d47f69070427d136074e95844` | Leonardo Cossutta |

The code of this crate is a copy of the fork at that commit. The `CHANGELOG.md` of the fork lists
its changes to the port.

The spectral table `irradiance_xy_tc.npy` comes from [Johannes Hanatos](https://github.com/hanatos),
the author of [vkdt](https://github.com/hanatos/vkdt).

## Licenses

- **Code:** `GPL-3.0-only`. The text is in `LICENSE` in the root of the repository. The other Inverso
  crates have `GPL-3.0-or-later`, but this crate does not.
- **Data in `data/`:** the film and paper profiles are the work of Andrea Volpato, CC BY-SA 4.0. The
  text is in `data/SPEKTRAFILM_LICENSE.txt`. The binary contains the data, so the application must
  show this license and the credit.

## Version

Session files store the name and the version of this crate. Change the version in `Cargo.toml` only
when the colors of a print change. It does not follow the version of Inverso.

## Changes since the copy

- The packages `spektrafilm-core`, `-math`, `-model`, and `-gpu` are one crate. The modules of
  `-core` are in the root, and the others are `math`, `model`, and `backend`.
- The wgpu and CUDA backends, the shaders, `select_backend`, and the tests of the GPU are not here.
- The Accelerate code for macOS is removed. All systems use the same Rust loops, so the crate has no
  unsafe code. `math/vforce.rs` is now `math/exp10.rs`.
- The data is always in the binary: the feature `embedded-data` does not exist. `data/` has only the
  files that the binary contains.
- The tests read the data from the binary.
- `NAME_AND_VERSION` is new.
