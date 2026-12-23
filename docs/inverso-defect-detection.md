# Inverso — Dust, Hair and Scratch Detection

Design document for the defect detector of Inverso (`io.github.MedaiP90.Inverso`).
This document replaces the detection part of step 3.8 in the development plan.
Repair (inpainting) is not part of this document. The app keeps its existing inpaint (exemplar fill, Telea fallback, D-146).
The implementation prompts are M6-06b to M6-07 (`docs/prompts/m6-dust-orientation/`).

---

## 1. Scope

| Item | Decision |
|---|---|
| Function | Detection only. The output is a credibility map and a region list. |
| Method | Rules only. No trained model. |
| Defect classes | Dust spots, hairs and fibers, scratches |
| Film types | C-41, B&W, E-6 |
| Reference input | Camera scan of about 24 MP (6000 × 4000 px, about 6 µm/px on 35mm) |
| Optional input | One dark-field image per frame (deferred after M6, D-149) |
| Speed target | About 2 s per 24 MP frame on an 8-core CPU (guideline, not a hard limit) |
| Default bias | Fewer false positives. Miss some faint dust, do not mark real image detail. |
| User controls | Per frame only, on demand: a "Detect defects" switch, then on/off and sensitivity for each class (D-150). |

---

## 2. Terms

| Term | Meaning |
|---|---|
| Density image | `D_c = -log10(value_c / base_c)` per channel, from the linear scan, after base division |
| Background | A detail-less version of the density image |
| Residual | Density image minus background |
| z-map | Residual divided by the local grain noise |
| Candidate | A connected group of pixels that can be a defect |
| Region | A candidate after feature measurement and scoring |
| Credibility | Value from 0 to 1. It tells how probable it is that a pixel is a defect. |
| Polarity | `DensityUp`: the defect adds density. `DensityDown`: the defect removes density. |
| Dark-field image | A shot of the same frame with the backlight off and the film lit from the side at a low angle |
| Film axis | The direction of the film length in the frame |

---

## 3. Basic principles

### 3.1 Work in density, before inversion

The detector uses the density image. The reasons:

- In density, dust, hair and base scratches always add density (`DensityUp`). This is true for all film types.
- Emulsion scratches remove dye, so they remove density (`DensityDown`).
- Density is additive. An opaque object adds the same density to the three channels.

### 3.2 Polarity and film type

The polarity of image highlights depends on the film type. This decides which real image content can look like dust.

| Film type | Image highlights in density | Dust in density | Risk |
|---|---|---|---|
| C-41 negative | Up | Up | Stars, catchlights and speculars have the same polarity as dust |
| B&W negative | Up | Up | Same as C-41. No color test is possible. |
| E-6 positive | Down | Up | Highlights have the opposite polarity. Stars and catchlights are safe. |

### 3.3 Neutrality

Opaque dust and hair add the same density `ΔD` to R, G and B. Image detail in a color film is almost never neutral, because of the dyes and the orange mask. Neutrality is the strongest single test against texture (foliage, fabric).

Three effects make small spots less neutral at their edges:

1. Demosaicing artifacts at 2–3 px.
2. Chromatic aberration of the scanning lens.
3. Fibers that are partly transparent.

For this reason, the detector measures neutrality on the core of the region only. The core is the region after an erosion of 1 px (2 px for regions wider than 8 px).

Neutrality is not available for B&W. Section 7.3 gives the B&W weights.

### 3.4 Defect sizes at 24 MP

| Object | Typical size |
|---|---|
| Grain | 1–3 px |
| Dust spot | 2–15 px diameter |
| Hair or fiber | 8–15 px wide, 60 px to full frame long, curved |
| Scratch | 1–6 px wide, long, usually straight |

### 3.5 Two kinds of scratch

| Kind | Cause | Polarity | Edge |
|---|---|---|---|
| Emulsion scratch | Dye removed | `DensityDown` | Sharp |
| Base scratch | Light scatter on the film base | Usually `DensityUp`, sometimes an up/down pair | Soft |

Transport scratches are almost always parallel to the film axis.

---

## 4. Input and output

### 4.1 Input

- Linear 32-bit float scan of one frame (RAW, TIFF or JPEG after linearization).
- Film base color of the roll (from the main pipeline).
- Film type: C-41, B&W or E-6.
- Frame crop from frame detection. The detector runs only inside the crop. It skips the rebate, the edge print and the sprocket holes.
- Optional dark-field image of the same frame.
- Detection settings (section 9).

### 4.2 Output

```rust
pub struct DefectMap {
    /// Full resolution, 0..=255 maps to credibility 0.0..=1.0.
    pub credibility: GrayImage<u8>,
    pub regions: Vec<DefectRegion>,
    pub flags: Vec<DefectFlag>,
    pub used_dark_field: bool,
}

pub struct DefectRegion {
    pub id: u32,
    pub class: DefectClass,
    pub polarity: Polarity,
    pub score: f32,             // 0.0..=1.0
    pub bbox: Rect<u32>,        // full-resolution pixels
    pub area_px: u32,
    pub length_px: Option<f32>, // hairs and scratches only
    pub source: DetectionSource,
}

pub enum DefectClass { Dust, Hair, Scratch(ScratchKind) }
pub enum ScratchKind { Emulsion, Base }
pub enum Polarity { DensityUp, DensityDown }
pub enum DetectionSource { Software, DarkField, Both }

pub enum DefectFlag {
    DarkFieldMismatch,   // dark-field image ignored, software-only path used
    StarFieldSuspected,  // dust score lowered in one or more areas
    HighTextureFrame,    // many candidates rejected by the texture rule
    PatternSuspected,    // dust spots rejected only because they repeat (fabric, mesh)
}
```

The credibility map uses `u8` to save memory. A full-resolution `f32` map uses 96 MB per frame.

The repair plan reads this output. It can use the class, the score and the polarity of each region.

---

## 5. Pipeline overview

| Step | Name | Resolution |
|---|---|---|
| 6.1 | Density image | Full |
| 6.2 | Noise model | Full (sampled) |
| 6.3 | Background | Quarter, then upscale |
| 6.4 | Residual and z-map | Full |
| 6.5 | Spot candidates | Full |
| 6.6 | Line candidates | Half |
| 6.7 | Region extraction | Full |
| 7 | Features and score | Candidate boxes only |
| 8 | Dark-field (optional) | Full |
| 6.8 | Credibility map | Full |

The expensive steps (features, score) run only inside small boxes around the candidates. These boxes are usually less than 1% of the frame.

---

## 6. Detection steps

### 6.1 Density image

1. Divide each channel by the film base color.
2. Calculate `D_c = -log10(max(value_c / base_c, ε))`, with `ε = 1e-4`.
3. Make one combined channel `D_w` for detection. Use a weighted mean of R, G and B. Each weight is the inverse of the channel noise variance (from 6.2). The noisy blue channel then has less effect.

For B&W, `D_w` is the single channel.

### 6.2 Noise model

Grain noise changes with the channel and with the density level. One global value is not sufficient.

1. Apply a high-pass filter to each channel (image minus a 5 × 5 box blur).
2. Divide the frame into blocks of 32 × 32 px. Keep only flat blocks (low gradient energy in the background).
3. Put each block in one of 16 density bins.
4. For each channel and bin, calculate `σ = 1.4826 × MAD` of the high-pass values.
5. Fill empty bins by linear interpolation. Smooth the table.

The result is `σ_c(D)` for each channel, and `σ_w(D)` for `D_w`.

> **Changed (D-163).** The 5 × 5 high-pass sees only a part of clumped grain. `σ_w` is multiplied by the grain factor: the robust spread of `(D_w − background median) / σ_w` on the flat blocks, at least 1.

### 6.3 Background

A single median filter with a large radius makes false residuals at real corners and thin lines. The detector uses two estimators and keeps only the residual that both agree on.

1. Downscale `D_w` to quarter resolution.
2. Estimator A: median filter, radius 5 px (20 px at full resolution).
3. Estimator B: morphological opening then closing (for `DensityUp`), closing then opening (for `DensityDown`), octagon of radius 5 px.
4. Upscale both to full resolution (bilinear).

### 6.4 Residual and z-map

For each polarity:

1. `R_A = D_w − B_A` and `R_B = D_w − B_B` (sign changed for `DensityDown`).
2. `R = min(R_A, R_B)`. A pixel keeps a residual only if both estimators agree.
3. `z = R / σ_w(B_A)`.

### 6.5 Spot candidates (dust)

Full resolution.

1. White top-hat of `D_w` for `DensityUp` (black top-hat for `DensityDown`).
2. Use octagons of radius 3, 6, 10 and 16 px. Keep the maximum response.
3. Divide by `σ_w` to get `z_spot`.
4. Mark pixels with `z_spot ≥ z_high` (default 6.0). Grow them into pixels with `z_spot ≥ z_low` (default 3.5). This is hysteresis.

Use the van Herk/Gil-Werman algorithm. It has constant cost per pixel for any line length. Build the octagon from four line kernels (0°, 45°, 90°, 135°).

> **Changed (D-153, D-154).** The top-hat is by reconstruction from the erosion, lifted by the grain depth of the erosion, and only the largest octagon runs (it holds the smaller ones). `z_spot = min(top-hat / σ_w, z)` with the z-map of 6.4.
>
> **Changed (D-159).** The octagon is not built with van Herk/Gil-Werman line kernels: its four short lines are a max or min of shifted rows, in cache-sized tiles. This is faster for lines of radius 6 or less.

### 6.6 Line candidates (hairs and scratches)

Half resolution, for speed.

1. Downscale `D_w` to half resolution.
2. Calculate the Hessian at scales `σ = 1, 2, 3.5, 6` px (half resolution). This covers widths from about 2 px to 15 px at full resolution.
3. Calculate the Frangi ridge measure at each scale. The sign of the main eigenvalue gives the polarity. Keep the maximum over the scales.
4. Divide by the noise to get `z_line`.
5. Apply hysteresis (`z_high` = 5.0, `z_low` = 3.0).
6. Make a skeleton of each component. Measure its length and curvature.
7. Upscale the masks to full resolution.

> **Changed (D-154).** The Frangi structure term is not used: the ridge strength `σ² |λ2|` times the blob factor is divided by its own noise, measured on the flat noise blocks for each scale. `z_line = min(ridge z, z)` with the z-map of 6.4.

> **Changed (D-163).** An oriented line filter adds the mean of the z-map along segments near the film axis (62 px, ±15°, two band widths, both halves of the segment must see the line). `z_line = max(min(ridge z, z), oriented z)`. A thin scratch on grain is weak in each pixel, but its mean along the segment is strong.

Thin scratches of 1 px may be weak at half resolution. This is a known limit. The parameter `line_full_res` (default off) runs this step at full resolution.

### 6.7 Region extraction

1. Label connected components in the spot mask and in the line mask.
2. Merge a spot and a line component if they overlap. The line component wins.
3. Reject components smaller than `min_area_px` (default 4).
4. Reject spot components larger than `max_spot_area_px` (default 900, about 34 px diameter).
5. Give each region a first class:
   - **Dust**: from the spot mask, elongation < 3.
   - **Hair**: from the line mask, length ≥ 60 px, curvature allowed.
   - **Scratch**: from the line mask, length ≥ 100 px, straight (line fit residual < 1.5 px).
   - **Scratch kind**: `DensityDown` gives `Emulsion`. `DensityUp` gives `Base`.

> **Changed (D-162).** A thin line on grain is often too weak for the ridge filter of 6.6, but the spot mask holds all its length. A spot component that no line component holds and that has an elongation of 3 or more is not rejected: it is measured as a line at full resolution and gets the hair and scratch rules above. Without this, only the round parts of the line stay, as dust, and the repair leaves the rest of the line.

### 6.8 Credibility map

1. For each accepted region, paint its score into the map over the region pixels.
2. At the region edge, blend the score down over 2 px. The repair step then has a soft border.
3. If two regions overlap, keep the higher value.

> **Changed (D-166).** After the score, each accepted hair or scratch is traced from both ends along the mean of the z-map, while it beats parallel background paths and has the same density on both sides (a ridge, not an image edge). Faint ends and parts over texture join the region.

> **Changed (D-170).** The exemplar fill prefers a source that continues the copy of a filled neighbor, so the fill has fewer, longer seams and no longer looks like square grain. See D-170 in the README.

> **Changed (D-173).** The fill matches the level per copied piece (a plane over the piece, at most 2 grain deviations from the local level), not per pixel, so grain clumps larger than 9 px stay. At the border of two pieces the grain of both pieces is blended.

> **Changed (D-167).** The user can draw include and exclude rectangles per frame. They filter the accepted regions after the detection; a region is kept or dropped whole, never cut. See D-167 in the README.

> **Changed (D-164).** The border is 2 px for dust and 4 px for hairs and scratches. A line blends into the image over a wider band than its detected pixels. The dust mask grows each region by the border of its class.

> **Changed (D-174).** The dust border is 3 px; a 2 px border left a faint outline after the fill. The manual "Repair" discs grow by the same border.

---

## 7. Features and score

### 7.1 Features

All features are measured inside a box around the region. The box is 3 × the region size, minimum 32 × 32 px.

| Feature | Symbol | Definition |
|---|---|---|
| Contrast | `f_z` | Median `z` in the region core, divided by 10, clamped to 0..1 |
| Neutrality | `f_n` | Mean residual vector `r = (ΔD_R, ΔD_G, ΔD_B)` in the core. `c = ‖r − mean(r)·1‖ / (√3 · |mean(r)|)`. `f_n = clamp(1 − c / 0.35, 0, 1)` |
| Isolation | `f_i` | Region peak `z` compared with the 95th percentile of residual peaks in the box. High value: the region is an outlier. |
| Edge sharpness | `f_s` | Mean gradient at the region border, divided by the region contrast. Dust and emulsion scratches have sharp edges. |
| Texture energy | `f_t` | High-frequency energy of the background in the box, divided by `σ_w`. High value: busy background. |
| Context | `f_c` | Maximum background gradient within 10 px of the region. High value: the region is near a strong image edge or a bright object. |
| Shape | `f_shape` | Class-specific: roundness for dust, length and width constancy for hair, straightness for scratch |
| Axis alignment | `f_a` | Scratch only. 1.0 if the line is within ±3° of the film axis, falls to 0 at ±15°. |

> **Changed (D-156, D-158).** The film axis is an input of `detect_defects`. D-158 gives the exact definitions of `f_i`, `f_s`, `f_t`, `f_c` and `f_shape`.

> **Changed (D-163).** `f_z` of a line is the larger of the core median and the 75th percentile of `z_line` along the line. `f_t` uses the grain factor of 6.2. New feature `f_len` (hair and scratch): `clamp((L − 300 px) / (1000 px − 300 px), 0, 1)`.

> **Changed (D-213).** New feature `f_p` (dust only): 1 for a spot of a regular pattern (section 7.4, "Repeated small spots"), else 0.

### 7.2 Score formula

Each class uses a gated logistic score:

1. **Gates.** If a gate fails, the score is 0.
   - `f_z ≥ gate_z` (class-specific).
   - Area and length inside the class limits.
2. **Sum.** `s = Σ w_k · f_k − w_t · f_t − w_c · f_c − b`
3. **Score.** `score = 1 / (1 + e^(−s))`
4. **Accept.** The region is accepted if `score ≥ accept_threshold`.

`b` comes from the class sensitivity setting (section 9). Higher sensitivity gives a lower `b`.

### 7.3 Default weights

| Feature | Dust | Hair | Scratch |
|---|---|---|---|
| `f_z` | 2.0 | 1.5 | 1.5 |
| `f_n` (color films) | 3.0 | 2.5 | 1.0 |
| `f_i` | 2.0 | 1.0 | 1.0 |
| `f_s` | 1.0 | 0.5 | 1.0 |
| `f_shape` | 1.0 | 2.0 | 2.0 |
| `f_a` | — | — | 1.5 |
| `f_t` (minus) | 2.0 | 1.5 | 1.0 |
| `f_c` (minus) | 1.5 | 1.0 | 0.5 |

**B&W:** `f_n` is not available. Move its weight to `f_i` (+1.5) and `f_s` (+1.0), and add 0.5 to `b`. B&W gets a higher threshold by default. Expect more misses on B&W fine texture.

**Neutrality for emulsion scratches:** an emulsion scratch can remove one dye layer only. It is then not neutral. For `Scratch(Emulsion)`, `f_n` has weight 0.

These weights are a start. Tune them with the synthetic test set (section 11).

> **Changed (D-163).** Scratch: `f_a` 4.5 and `b` + 3.0, so only off-axis lines lose. Hair and scratch: `f_len` 2.0.

> **Changed (D-171).** New feature `f_r` (hairs and scratches): the share of the line where the density has the same level on both sides, as next to a defect on the film; an image edge or outline has two levels. Weight 3.0, `b` + 2.7 (neutral at 0.9). Hair and scratch `b` + 0.7 more after the M6-07 metric.

> **Changed (D-175).** B&W dust and hairs: sharpness weight + 6, `b` + 3 (neutral at sharpness 0.5). Without color, blurred image detail (sky through leaves, grass blades) is the main false defect.

> **Changed (D-213).** Dust: `f_p` (minus) 6.0, on all film types. The neutrality does not make the loss smaller.

### 7.4 Hard cases

| Case | Film types | Rule |
|---|---|---|
| Stars in a night sky | C-41, B&W | If a low-density area (dark in the positive) has more than 30 spot candidates per megapixel, add 1.5 to `b` for dust in that area. Set `StarFieldSuspected`. |
| Catchlights and speculars | C-41, B&W | The context feature `f_c` lowers the score near bright objects. |
| Backlit fine hair of a person, rigging, wires | All | Texture energy and context lower the score. A real hair of a person is often in a group of parallel lines. If 3 or more parallel line regions are within 20 px of each other, reject them. |
| Dark wires against a bright sky | All | Opposite polarity to dust. Only the `DensityDown` path can see them. The scratch rules need length, straightness and film-axis alignment, so most wires fail. |
| Foliage, fabric, gravel | All | Neutrality (color films), isolation and texture energy |
| Repeated small spots (polka dots, fabric, mesh, rows of bulbs) | All | A spot is a pattern member if it has 8 or more similar neighbors (area ratio 0.6 to 1.65, peak ratio 0.7 to 1.45, distance 12 to 200 px) and at least 80% of this group has a spacing within 10% of the median spacing of the group. Spots of the group with another spacing are not members. A member loses 6.0 in the dust score. Set `PatternSuspected` if a spot fails only because of this. |
| Out-of-focus areas | All | No special rule. Defects are sharper than the image, so detection is easier here. |

If more than 40% of the candidates in a frame fail because of `f_t`, set `HighTextureFrame`.

> **Changed (D-157, D-158).** The star field area is a grid of 512 px cells. The parallel hair rule runs before the score, on hairs within 10° of each other.

> **Changed (D-163).** A parallel neighbor counts only if the longer line is at most 3 times the shorter: a long scratch next to short branch lines stays.

---

## 8. Optional dark-field image

> **Deferred (D-149).** M6 implements the software-only path. Until the dark field comes, `DefectMap` has no `used_dark_field` and `DefectRegion` has no `source`.

### 8.1 What it is

The user takes a second shot of each frame:

1. Keep the film and the camera in the same position.
2. Switch the backlight off.
3. Light the film from the side at a low angle, from two or more sides.

Dust, hairs and scratches scatter light. They glow bright on a dark background. The real image content does not scatter light, so it is almost invisible.

This works for C-41, E-6 and B&W. It needs no new hardware. It removes most hard cases of section 7.4, because stars and catchlights do not glow in the dark-field image.

Each frame needs its own dark-field image, because film dust is different on every frame.

### 8.2 Pairing the files

1. **Default: alternating order with automatic recognition.** The app classifies each imported image. An image is a dark-field image if:
   - its median level is below 2% of the white level, and
   - its bright pixels (above 10 × median) cover less than 5% of the area.

   A dark-field image pairs with the scan just before it.
2. **Manual override: file name suffix.** `DSC_0123.ARW` pairs with `DSC_0123_df.ARW`. If a suffix file exists, it wins over the automatic order.
3. A scan without a dark-field image uses the software-only path.

### 8.3 Alignment

1. Make gradient magnitude images of the scan and of the dark-field image at quarter resolution.
2. Find the translation with phase correlation.
3. Refine at full resolution in a ±4 px window.
4. Check the result:
   - phase correlation peak ratio ≥ 3.0;
   - residual shift after refinement ≤ 1.5 px.
5. If the check fails, ignore the dark-field image for this frame. Use the software-only path. Set `DarkFieldMismatch`. The frame gets the "Check" badge.

The model is translation only. The camera and the focus do not change between the two shots.

### 8.4 Dark-field map

1. Convert the dark-field image to a linear single channel.
2. Estimate a local background (median, radius 15 px).
3. White top-hat with octagons of radius 3, 6, 10 and 16 px.
4. Divide by the local noise (MAD of the background area) to get `z_df`.
5. Map to `p_df = clamp((z_df − 3) / 7, 0, 1)`.

### 8.5 Combination with the software score

For each region from section 7:

| Dark-field support (`p_df` mean in region) | Action | Source |
|---|---|---|
| ≥ 0.5 | `score = max(score, 0.5 + 0.5 · p_df)` | `Both` |
| 0.1 to 0.5 | No change | `Software` |
| < 0.1, class Dust or Hair | `score × 0.3` | `Software` |
| < 0.1, class Scratch(Emulsion) | No change. An emulsion scratch may scatter little light. | `Software` |

Add new regions from the dark-field map:

1. Find components with `p_df ≥ 0.7`.
2. Keep a component only if the scan shows a residual there too: median `z ≥ 2.0` in the same pixels. Very small transparent dust glows but is invisible in the scan, so it needs no repair.
3. Classify it with the shape rules of 6.7. Its score is `p_df`. Its source is `DarkField`.

---

## 9. Settings

| Setting | Values | Default |
|---|---|---|
| Dust detection | On / Off | On |
| Dust sensitivity | Low / Medium / High | Low |
| Hair detection | On / Off | On |
| Hair sensitivity | Low / Medium / High | Low |
| Scratch detection | On / Off | On |
| Scratch sensitivity | Low / Medium / High | Low |
| Detect defects (frame) | On / Off | Off |
| Use dark-field images (deferred) | On / Off | On (if present) |

Sensitivity changes `b` in the score formula:

| Sensitivity | `b` change |
|---|---|
| Low | +1.0 |
| Medium | 0 |
| High | −1.0 |

The default "Low" matches the bias "fewer false positives".

The settings are per frame only (D-150). There is no roll value and no app default. "Paste settings" does not copy them. The defaults above apply when the user turns detection on for a frame.

---

## 10. Parameters

| Parameter | Default | Step |
|---|---|---|
| `noise_block_px` | 32 | 6.2 |
| `noise_bins` | 16 | 6.2 |
| `bg_radius_quarter_px` | 5 | 6.3 |
| `spot_radii_px` | 3, 6, 10, 16 | 6.5 |
| `spot_z_high` / `spot_z_low` | 6.0 / 3.5 | 6.5 |
| `line_scales_half_px` | 1, 2, 3.5, 6 | 6.6 |
| `line_z_high` / `line_z_low` | 5.0 / 3.0 | 6.6 |
| `line_full_res` | false | 6.6 |
| `min_area_px` | 4 | 6.7 |
| `max_spot_area_px` | 900 | 6.7 |
| `hair_min_length_px` | 60 | 6.7 |
| `scratch_min_length_px` | 100 | 6.7 |
| `scratch_max_fit_residual_px` | 1.5 | 6.7 |
| `neutrality_c_max` | 0.35 | 7.1 |
| `axis_tolerance_deg` | 3 (full) / 15 (zero) | 7.1 |
| `accept_threshold` | 0.5 | 7.2 |
| `star_field_density_per_mp` | 30 | 7.4 |
| `parallel_hair_group` | 3 lines within 20 px | 7.4 |
| `df_dark_median_max` | 0.02 | 8.2 |
| `df_peak_ratio_min` | 3.0 | 8.3 |
| `df_max_residual_shift_px` | 1.5 | 8.3 |
| `df_add_min_p` | 0.7 | 8.5 |
| `df_add_min_scan_z` | 2.0 | 8.5 |

All pixel values are for the reference scale of 166.7 px/mm on the film: a 35mm frame (36 mm) on the 6000 px side of a 24 MP scan. For another scale, multiply the lengths by `px_per_mm / 166.7` and the areas by its square. The factor stays in 0.25 to 4.0.

The engine takes the px/mm of a frame from the first source that is available (D-210):

1. The detected image area and the nominal size of the film format. A dimension that a fallback side limits is not used (D-207).
2. The crop, if its aspect ratio is that of the format within 4%. The inner margin of the roll is added back (D-208).
3. The scan size, if the film size is not known: the factor is `sqrt(megapixels / 24)`.

Three values have a floor for small scales: `noise_block_px` 16 px, the line scales 0.7 px (half resolution), and `min_area_px` 2 px².

---

## 11. Speed

Target: about 2 s per 24 MP frame on an 8-core CPU. A 36-frame roll then takes about 1 minute.

This target is a guideline, not a hard limit. A time near 2 s is acceptable. The budget per step below is an estimate only.

| Step | Estimated time |
|---|---|
| Density image and noise model | 0.3 s |
| Background (quarter resolution) | 0.1 s |
| Spot top-hats (full resolution) | 0.6 s |
| Hessian line filter (half resolution) | 0.5 s |
| Oriented line filter (D-163) | 0.75 s (measured) |
| Regions, features, score | 0.3 s |
| Dark-field alignment and map | 0.3 s |

Rules that make the budget possible:

- Features run only inside candidate boxes. A box with more than 65 536 background pixels (a long line) takes a regular sample of them (D-176).
- Morphology runs in cache-sized tiles, with vectorized line steps (D-159).
- Each class runs at the lowest resolution that keeps it visible.
- Image operations run in tiles with overlap, in parallel (`rayon`).

The GPU option of the main plan can run steps 6.3 to 6.6 later. The CPU version is the reference.

---

## 12. Tests

### 12.1 Synthetic test set

Start from clean, sharp 24 MP scans of all three film types. Add defects in density, with known positions:

| Defect | How to make it |
|---|---|
| Dust | Irregular blobs, 2–15 px, soft edge of 1 px, neutral `ΔD` of 0.1 to 1.5 |
| Hair | Random Bézier curves, 8–15 px wide, 60 px to full frame long, neutral `ΔD` |
| Emulsion scratch | Straight lines, 1–6 px wide, along the film axis ±2°, `DensityDown`, one or more channels |
| Base scratch | Straight lines, soft edge, `DensityUp`, sometimes with a weak `DensityDown` side line |
| Edge color | Shift R and B by 0.5 px at the edges, to copy chromatic aberration |
| Dark-field | Render a matching dark-field image from the same shapes. Add noise and a small shift (0–3 px). |

Also include frames with hard cases: night sky with stars, portraits with catchlights, foliage, fabric, wires.

### 12.2 Metrics

| Metric | Target (default settings) |
|---|---|
| Region precision, all classes | ≥ 0.95 |
| Dust recall, `ΔD ≥ 0.3` | ≥ 0.85 |
| Hair recall | ≥ 0.90 |
| Scratch recall, width ≥ 2 px | ≥ 0.80 |
| False positives on clean frames | ≤ 2 per megapixel |
| Recall gain with dark-field image | Measure and report |
| Time per 24 MP frame | About 2 s (guideline, not a CI failure condition) |

A region matches a ground-truth defect if their IoU is ≥ 0.3.

> **Changed (D-172).** The tiles are local only, so CI does not run the defect metric. The painted defects get the blur of the scan optics, and the ground truth is the footprint above a quarter of the peak. The tiles are real scans with real dust: the clean target counts hairs and scratches only, and a painted variant ignores the regions found on the clean tile. The targets are the reached values (precision 0.90, dust 0.85, hair 0.80, scratch 0.75, 2.5 false lines per MP).

CI runs the metrics on every push to `main`, as in the main plan. A drop of more than 2 points in any metric fails the run.

### 12.3 Unit tests

- Polarity: a `DensityUp` spot is found on the `DensityUp` path only.
- Neutrality: a neutral spot gives `f_n` > 0.9. A colored spot gives `f_n` < 0.3.
- Noise model: a flat frame with known noise gives `σ` within 5%.
- Alignment: a known shift is found within 0.5 px. A wrong pair sets `DarkFieldMismatch`.
- Pairing: an alternating import list pairs correctly. A `_df` suffix wins over the order.

---

## 13. Code structure

```
crates/retouch/src/detect/
  mod.rs          // public API: detect_defects(...) -> DefectMap
  params.rs       // parameters and settings
  density.rs      // 6.1
  noise.rs        // 6.2
  background.rs   // 6.3, 6.4
  morph.rs        // octagon filter (tiled), reconstruction
  spots.rs        // 6.5
  lines.rs        // 6.6 Hessian, Frangi, skeleton
  regions.rs      // 6.7
  features.rs     // 7.1
  score.rs        // 7.2, 7.3
  hard_cases.rs   // 7.4
  dark_field.rs   // 8.2 to 8.5
  output.rs       // 4.2, 6.8
```

Debug mode: `inverso-cli defects --debug ./out ./roll` writes these images for each frame:

- density, background, z-map for each polarity;
- spot and line responses;
- each feature as a heat map;
- final credibility map, with regions colored by class;
- dark-field map and alignment result (if present).

Use the debug images to tune the weights.

---

## 14. Out of scope

- Repair (inpainting). The existing inpaint of the app does it.
- Dust on the light source or on the holder glass (roll median or blank scan). Possible future item.
- Infrared helper images. They need a modified camera.
- Trained models.
