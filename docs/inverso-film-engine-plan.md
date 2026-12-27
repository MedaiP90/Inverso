# Development plan: film engine in Inverso, with GPU

**Date:** 2026-12-26
**Inverso version:** 1.1.0, commit `f54c1bd`
**Source of the engine:** spektrafilm-rs fork, tag `v0.2.0-inverso.1`, commit `747489f`

This plan is milestone **M13**. The decisions are D-263 to D-267 in [README.md](README.md).

---

## 1. Goal

1. The used code of the spektrafilm-rs fork moves into this repository. Inverso then has no git dependency, and an engine change needs no new tag.
2. The full render of a digital print can run on the GPU. The setting "GPU processing" (Off / Auto / On) and the CLI option `--gpu` control it, as for rolls.

The fork was made only for changes that Inverso needs. The user does not use its CLI or GUI, and archives it after M13-03.

### Not in scope

- The CUDA backend, the GUI, the CLI, and the image input and output of the fork
- A change of the preview LUT, the thumbnails, or the roll workflow
- New films, papers, or effects
- One shared implementation of the color math of the engine and `inverso-core`. Small differences there change the colors (D-236).

---

## 2. Architecture

```text
film-engine  <- no internal dependencies      (color science, data, CPU path; no wgpu)
gpu          <- core, film-engine             (shaders and GPU film chain)
print        <- core, film-engine             (settings, catalog, preview LUT, full render)
engine       <- ... gpu, print                (selects the GPU or the CPU)
```

| Crate | Change |
|---|---|
| `inverso-film-engine` (new, `crates/film-engine`) | The code of `spektrafilm-core`, `-math`, and `-model`, and the CPU backend of `-gpu`. Contains the film data. License `GPL-3.0-only`. |
| `inverso-gpu` | Gets the wgpu film chain and its shaders. Implements the interface of the film engine. |
| `inverso-print` | Uses the new crate. Accepts an optional GPU film chain. |
| `inverso-engine` | `SessionEngine` gets a `Backend`, as `Engine` has. |
| `inverso-cli`, `inverso-app` | Give the selected backend to `SessionEngine`. |

### Main rules

1. **The CPU result does not change.** On Linux, the output of `inverso-print` is identical, bit for bit, before and after M13-01 and M13-02.
2. **The film engine has no wgpu.** It defines one interface for the full film chain. `GpuContext` implements it, as it implements `DefectFilters` for the dust detection. `inverso-gpu` stays the only crate with compute code.
3. **`inverso-print` shows no other type of the film engine.** The interface of the film chain is the only exception.
4. **The CPU is the fallback for the full photo.** If the GPU fails, the CPU renders the photo from the start. There is no fallback for one step of the chain.

### License

- The code of the fork is `GPL-3.0-only`. The new crate has this license, not `GPL-3.0-or-later`. The files that move to `inverso-gpu` keep it too, with a short notice of their source.
- The film data is the work of Andrea Volpato, CC BY-SA 4.0. `SPEKTRAFILM_LICENSE.txt` moves with the data, without a change.

### Unsafe code

The workspace forbids unsafe code. The fork has unsafe code only for the Accelerate framework on macOS (`gemm.rs`, `vforce.rs`). The new crate uses the pure Rust path on all systems. Thus the CPU result on macOS can change by a very small value, and the CPU render there can be slower. The reference tests (limit 0.05 of 255) check the result.

---

## 3. GPU film chain

The fork already has the full chain in WGSL: exposure, halation, development, couplers, grain, print, scan, glare, gamut compression, and sharpening. It has one upload and one readback.

### Measured values

Release build of the fork, GTX 1650 Max-Q (4 GB), synthetic images, Portra 400 on Portra Endura, default effects, 2026-12-26:

| Photo | GPU render | Peak GPU memory |
|---|---|---|
| 6 MP | 0.3 s | 0.6 GB |
| 24 MP | 1.5 s | 2.2 GB |
| 45 MP | 5.1 s | 3.7 GB |

The chain in `inverso-gpu` (M13-03), same GPU, film, and effects: 6 MP 0.3 s and 0.5 GB, 24 MP 1.4 s and 1.9 GB, 45 MP 3.4 s and 3.7 GB.

The CPU needs about 14 s for 24 MP (D-261). An export of 24 MP takes 17 to 20 s now. With the GPU, it takes 4.0 to 4.3 s (measured in M13-04, table in `README.md`).

### Where the GPU is used

| Operation | GPU | Reason |
|---|---|---|
| Export, `inverso-cli print` | Yes | The largest gain |
| "Preview effects" | Yes | 1.9 to 6.3 s on the CPU (D-257) |
| Preview LUT | No | The render is small, and the GPU already applies the LUT |
| Thumbnails | No | The decode takes most of the time |
| Auto exposure | No | It reads a small copy, and its result is one number |

### Known problems

1. **Error handling.** `GpuContext` uses error scopes. The fork collects errors in a callback and forbids an open error scope during its render. With both methods on one device, a scope can hide an error, and the image can be wrong with no message. The chain must use error scopes, as `PixelPipeline::run` does.
2. **Memory.** The chain keeps up to 8 images of 12 bytes for each pixel: about 96 bytes for each pixel. Above about 40 MP, a card with 4 GB is slower or has not sufficient memory. In this case, the CPU renders the photo and the user sees no error (D-266). M13-05 corrected this: the chain keeps 3 images, 36 bytes for each pixel (D-273).
3. **Long work.** The chain is one submission. The driver time limit on Windows is about 2 s, so a slow GPU can fail there. The beta can have this problem. M13-05 corrected it: the work runs in short parts, and a cancel stops it between two parts (D-272).
4. **Differences from the CPU.** The tests of the fork permit a mean of 0.2 and a maximum of 4 levels of 255, without grain and glare. This is less strict than the limit of rolls (D-184). M13-03 measures the difference and sets the limit with the user.
5. **Grain.** The GPU grain has the same strength and another pattern. The same session can thus have a different grain pattern on another computer. The user accepts this (D-265).

---

## 4. Order of work

| Step | Prompt | Result |
|---|---|---|
| 1 | M13-01 | The engine is in the repository, with identical CPU output |
| 2 | M13-02 | The unused code is removed |
| 3 | M13-03 | The GPU film chain is in `inverso-gpu` |
| 4 | M13-04 | Export, CLI, and "Preview effects" use the GPU setting |
| 5 | M12-12 | Credits, documentation, and `v1.2.0-beta.1` |
| 6 | M13-05 | Less GPU memory, split submission, cancel during a GPU render |
| 7 | M13-06 | `v1.2.0-beta.2`, then the final release `v1.2.0` |

---

## 5. Risks

| Risk | Action |
|---|---|
| The removal of code changes the colors | Compare the output bit for bit after each step |
| A wrong GPU image without a message | Error scopes, tests with a forced error, and a comparison with the CPU |
| The driver stops the GPU on Windows (beta) | The CPU renders the photo. The beta checklist has a test on Windows. M13-05 splits the work |
| The repository becomes larger | About 12.5 MB of data, one time. Do not add the tables that Inverso does not use |
