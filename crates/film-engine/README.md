# inverso-film-engine

The spectral simulation of film and paper, on the CPU. `inverso-print` uses it for the prints of
digital photos. This crate has no GPU code: the module `film_chain` has only the interface, and
`inverso-gpu` implements it.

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
- **Profiles in `data/profiles/`:** the film and paper profiles are the work of Andrea Volpato, CC BY-SA 4.0. The
  text is in `data/SPEKTRAFILM_LICENSE.txt`. The binary contains the data, so the application must
  show this license and the credit (`CREDIT`). The 31 files are identical to the files of the author:
  the black-and-white profiles (`kodak_2302`, `kodak_doublex`, `kodak_trix`) to the branch `dev` of
  spektrafilm at commit `6cd00c8`, all others to the commit in the table above.
- **Other data:** `neutral_print_filters.json` and `irradiance_xy_tc.npy` come from the spektrafilm
  repository too. The port added one entry, for `kodak_2302`, to the filters. The other entries and
  the spectral table are not changed.

## Version

Session files store the name and the version of this crate. Change the version in `Cargo.toml` only
when the colors of a print change. It does not follow the version of Inverso.

## Changes since the copy

- The packages `spektrafilm-core`, `-math`, `-model`, and `-gpu` are one crate. The modules of
  `-core` are in the root, and the others are `math` and `model`.
- The wgpu film chain and its shaders are in `crates/gpu`. The CUDA backend, `select_backend`, and
  the GPU tests of the fork are not in Inverso.
- The trait `ComputeBackend` and its CPU implementation do not exist. The stages call the CPU
  functions directly. The trait `FilmChain` runs the full chain on a GPU.
- `density_curve_gamma` is removed, because it was always 1.
- The Accelerate code for macOS is removed. All systems use the same Rust loops, so the crate has no
  unsafe code. `math/vforce.rs` is now `math/exp10.rs`.
- The data is always in the binary: the feature `embedded-data` does not exist. `data/` has only the
  files that the binary contains.
- The tests read the data from the binary.
- `NAME_AND_VERSION` and `CREDIT` are new.
- Code that Inverso does not use is removed. The output did not change, bit for bit:
  - the debug output and the stage timings;
  - the Mallett and `arctic2026alpha02` upsampling. Only Hanatos2025 stays;
  - the diffusion filters and the preflash of the enlarger;
  - the active print curve morph. `print_curves.rs` calculates the normal print curves;
  - the choice of the development time. The engine always uses the middle time of a film;
  - the white and black correction of the scanner;
  - all light meter modes, except the center-weighted mode, and the exposure settings of the
    camera and the enlarger that Inverso replaces with its own;
  - all output gamut methods, except CAM16-UCS, and the switches to turn off the gamut
    compression, CAT16, the neutral filters, and the Hanatos adaptation window;
  - the data sources, except the binary, and the profile fields that no code reads;
  - the resize of the input image, `Pipeline::with_params`, and the JSON form of the parameters;
  - the color spaces Rec. 2020 and ACES2065-1, and the light source D65;
  - the `precision-f64` feature. Pixels are always `f32`, so the type `Scalar` does not exist.
- Modules that no other crate needs are private.
- The highlight boost and the lens blur stay for a future feature, although nothing uses them now.
