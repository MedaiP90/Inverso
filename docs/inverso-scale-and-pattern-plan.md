# Inverso — Plan: Defect Scale in mm and Pattern Rule

Plan for two changes to the defect detector in `crates/retouch/src/detect`.
It is based on the repository at commit `c52c7dc` (19 Dec 2026).

| Part | Change | Proposed decision |
|---|---|---|
| A | The pixel scale of the detector comes from the film size in mm, not from the scan megapixels. | D-210 |
| B | A new hard-case rule lowers the dust score of repeated spots with the same size, contrast and spacing (polka dots, fabric, mesh). | D-213 |

Do Part A first. Part B uses the scale of Part A for its search radius.

---

## 1. Terms

| Term | Meaning |
|---|---|
| Reference scale | 166.7 px/mm: a 35mm frame (36 mm) on the 6000 px long side of a 24 MP scan. All `_px` parameters are for this scale. |
| Pixel scale | `px_per_mm / 166.7`. It multiplies every `_px` parameter (areas with its square). |
| Image area | The frame area that frame detection finds (`FrameGeometry::quad`), before the inner margin. |
| Format size | The nominal size of the image area of a format, in mm (table in A.3). |
| Pattern member | A dust candidate that is part of a group of similar spots with regular spacing. |

---

# Part A — Scale in mm

## A.1 Problem

Now `pixel_scale()` in `detect/params.rs` gives `sqrt(scan pixels / 24 MP)`. The scale follows the sensor, not the film. The size of dust, hairs and grain on the film is fixed in mm, so the same parameters mean different physical sizes for different formats.

At 24 MP:

| Format | Image area on the sensor | px/mm | Largest dust (34 px) | Shortest hair (60 px) |
|---|---|---|---|---|
| 35mm, frame fills the sensor | 6000 px / 36 mm | 167 | 0.20 mm | 0.36 mm |
| 6x6 | 4000 px / 56 mm | 71 | 0.48 mm | 0.84 mm |
| 6x9 | 6000 px / 84 mm | 71 | 0.48 mm | 0.84 mm |

Results on 120 film:

- The spot octagon, the noise blocks and the texture radius are 2.3× too large in mm.
- More image detail passes as dust (the largest dust is too large).
- Short hairs are missed (the shortest hair is too long).

A 35mm frame almost never fills the scan: the scan also shows the rebate or the holder. So 35mm has a smaller error of the same kind (about 15% on the xtra400 scans).

## A.2 Goal

1. Every `_px` parameter keeps its value. Its meaning becomes "pixels at the reference scale".
2. The detected image area is the real frame and has the size in mm of the table in A.3, also if it covers only a part of the scan. A 35mm image area of 6000 × 4000 px has the factor 1.00. A smaller area has a smaller factor, so its result can differ from the megapixel rule (D-209).
3. For other formats and magnifications, the parameters have the same size in mm as for 35mm.

## A.3 Format sizes

Use the nominal image area. These are the same values as the doc comments of `inverso_detect::FrameFormat`.

| `FilmFormat` | Long side (mm) | Short side (mm) |
|---|---|---|
| `Mm35` | 36.0 | 24.0 |
| `Mm645` | 56.0 | 41.5 |
| `Mm66` | 56.0 | 56.0 |
| `Mm67` | 69.5 | 56.0 |
| `Mm69` | 84.0 | 56.0 |

Real cameras differ by a few percent (for example, 6x7 from 67 to 70 mm). An error of 5% in the scale is acceptable, because the detector limits are not more exact than that.

## A.4 Source of px/mm

The engine calculates `px_per_mm` for each frame. It uses the first source that is available:

1. **Detected image area** (`Frame::geometry`).
   1. Convert the normalized `quad` corners to full-scan pixels.
   2. Measure the four sides. Pair them as long and short sides.
   3. Ignore a dimension that a side in `fallback_sides` limits (D-207): `Left` or `Right` makes the width unmeasured, `Top` or `Bottom` makes the height unmeasured. The position of the side comes from the expected size or a fixed limit, so the distance to the opposite side is not a measurement. If no dimension is measured, go to source 2.
   4. `long_scale = mean long side px / long side mm`. `short_scale = mean short side px / short side mm`.
   5. If both scales are available and they agree within 5%, use their mean. If only one is available, use it. If they do not agree, use the long side and log a warning.
2. **Effective crop** (`effective_params(roll, frame).crop`), if there is no detected geometry and the crop aspect ratio agrees with the format within 4%. Divide by `1 - 2 × inner_margin` of the roll (`detect_params`, 1.5% on each side by default) to remove the inner margin (D-208). A crop with another aspect ratio is a user crop of a detail, so it does not give the film size.
3. **Megapixel rule** (current behavior), if there is no geometry and no usable crop.

Then clamp the pixel scale to `0.25..=4.0` and log the source and the value.

**Known limit:** a manual crop that keeps the format aspect ratio but is smaller than the frame gives a scale that is too small. This is rare, and the result is only a bias toward smaller limits.

## A.5 API changes

### `inverso_retouch`

Add a scale type and replace the `scan_size` input:

```rust
/// Pixel size of the frame on the film. The detector parameters are for
/// 166.7 px/mm (a 35mm frame on the 6000 px side of a 24 MP scan).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PixelScale(f32);

impl PixelScale {
    pub const REFERENCE_PX_PER_MM: f32 = 6000.0 / 36.0;

    /// Scale from the pixels per mm of the frame on the film.
    pub fn from_px_per_mm(px_per_mm: f32) -> Self;

    /// Scale from the full scan size: the rule before D-210. For callers
    /// that do not know the film size.
    pub fn from_scan_size(width: usize, height: usize) -> Self;

    pub fn factor(self) -> f32;
}
```

Change these signatures (`scan_size: (usize, usize)` becomes `scale: PixelScale`):

- `detect_defects`
- `detect_defects_with`
- `candidate_masks` (feature `test-utils`)
- `Candidates::find` and `Candidates::find_with`
- `write_debug_images`, if it uses the scan size

`params::pixel_scale()` becomes the body of `PixelScale::from_scan_size`. Update the doc comment of `DetectParams`: "All pixel values are for 166.7 px/mm."

### `inverso_engine`

1. Add `film_scale(roll, frame, scan_size) -> (PixelScale, ScaleSource)` in `engine/src/defects.rs`, next to `film_axis`. `ScaleSource` is `Geometry`, `Crop` or `ScanSize`. It is for the log and the debug output.
2. In `Pipeline::detected_defects`, call `film_scale` and pass the scale to the detector.
3. Add the scale to `DefectKey`, as the factor rounded to 3 decimals (stored as an integer, so the key keeps `Eq`). A new frame detection that moves the image area then gives a new detection.
4. Add the scale and its source to the `tracing::info!` line "defects detected".

## A.6 Small-scale floors

At 6x6 on 24 MP the factor is about 0.43. Some parameters then fall below a useful size. Add floors:

| Parameter | At factor 0.43 | Floor | Reason |
|---|---|---|---|
| `noise_block_px` (32) | 14 px | 16 px | A block needs enough pixels for a robust MAD. |
| `line_scales_half_px` (smallest 1.0) | 0.43 | 0.7 | A Hessian below 0.7 px only measures pixel noise. |
| `spot_radii_px` (smallest 3.0) | 1.3 px | 1 px | Already set by `scaled_px`. |
| `min_area_px` (4.0) | 0.74 px² | 2 px² | A 1 px region is noise. |
| `texture_radius_px` (3.0) | 1.3 px | 1 px | Already set by `scaled_px`. |

Add the floors in the scaling helpers, not in the call sites, so every use gets them.

## A.7 Tests

**Unit tests (`engine/src/defects.rs`)**

- 35mm image area of 6000 × 4000 px → factor 1.00.
- 6x6 image area of 4000 × 4000 px → factor 0.43.
- 6x9 image area of 6000 × 4000 px → factor 0.43.
- A fallback that limits the long side (`Left` or `Right` of a landscape frame) → only the short side is used.
- Long and short scales that differ by 10% → the long side is used, and a warning is logged.
- No geometry, crop with the format aspect ratio → crop source.
- No geometry, crop of a detail with another aspect ratio → scan size source.

**Unit tests (`retouch`)**

- `PixelScale::from_scan_size(6000, 4000).factor() == 1.0`.
- `from_px_per_mm(166.7)` gives 1.0 within 0.001.
- The floors of A.6 hold at factor 0.25.

**Detection tests**

- Same synthetic frame, rendered at full size and at 0.43× size, with dust, a hair and a scratch of the same size in mm: the region count and classes are the same, and the region areas scale with the square of the factor (±20%).
- The existing tests and the GPU comparison tests pass with `PixelScale::from_scan_size(...)` in place of `scan_size`. Their results do not change.

**Metrics (M6-07 set)**

- The 35mm metrics with the scale of the image area are the baseline (D-209). Later changes must not make them worse by more than 0.5 point. The values of the megapixel rule are only for information.
- Add 6x6 frames (the 35mm synthetic frames, scaled down to 71 px/mm). Report the metrics before and after.

## A.8 Documentation

- `docs/inverso-defect-detection.md` section 10: replace the last line with the reference scale and the source order of A.4.
- `docs/README.md`: new decision D-210.

---

# Part B — Pattern rule

> **Changed (D-213).** M10-07 replaced the start values and the spacing test of this part:
> - The spacing test uses the median, not the coefficient of variation (B.2, B.3): 80% of the group must be within 10% of the median spacing. Only these spots become members.
> - `pattern_min_neighbors` is 8, not 3. `pattern_spacing_cv_max` does not exist; `pattern_spacing_tolerance` (0.1) and `pattern_regular_share` (0.8) replace it (B.6).
> - `pattern_weight` is 6.0, and there is no neutral relief (B.4).

## B.1 Problem

Some image content is a group of small spots with the same size and contrast: polka dots, woven fabric, a mesh, perforated metal, tiles. Each spot can pass all current rules:

- Isolation can stay high when the pattern is sparse.
- Texture energy can stay low between the dots.
- On B&W there is no neutrality test.

Real dust is random: its size, contrast and spacing all vary.

## B.2 Rule

A dust candidate is a **pattern member** if:

1. it has **3 or more similar neighbors**, and
2. the spacing of its group is **regular**.

A neighbor is **similar** if all of these are true:

| Test | Value |
|---|---|
| Distance from the candidate | more than `pattern_min_gap_px`, and at most `pattern_radius_px` |
| Area ratio (neighbor / candidate) | 0.6 to 1.65 |
| Peak ratio (neighbor / candidate) | 0.7 to 1.45 |

The spacing is **regular** if the coefficient of variation of the nearest-similar-neighbor distances in the group (the candidate and its similar neighbors) is below `pattern_spacing_cv_max`.

The area and peak ratios and the minimum of 3 come from SCN (`restore.dust`). The spacing test is new. SCN does not check the spacing, so its rule can also remove a frame with many similar fine specks.

## B.3 Algorithm

Add `SpotPattern` in `detect/hard_cases.rs`, with the same structure as `StarField`:

1. Take the `DensityUp` spot candidates with an area in `min_area..=max_spot_area` (scaled). These are the same spots that `StarField` counts.
2. For each spot, keep the center, the area and the peak (`Component::peak`).
3. Put the centers in a grid with a cell size of `pattern_radius_px` (scaled).
4. For each spot, find its similar neighbors in its cell and in the 8 cells around it.
5. For each spot with 3 or more similar neighbors:
   1. Make the group: the spot and its similar neighbors.
   2. For each group member, find the distance to its nearest similar spot.
   3. Calculate `cv = standard deviation / mean` of these distances.
   4. If `cv < pattern_spacing_cv_max`, mark every group member as a pattern member.
6. Store the pattern members as a set of component indices. Also store a center lookup, so that a region can be matched to its candidate (`contains(&Region)`, as in `StarField`).

The cost is about `O(n · k)` (n spots, k spots in the 9 cells). The step runs on the candidates, not on the pixels.

Run the step in `Detection::run_with`, after `StarField::find`. It must use all candidates, before the score, so the result does not change with the sensitivity.

## B.4 Score

Add a feature and a weight:

- `Features::pattern: f32`: 1.0 for a pattern member, else 0.0. `FeatureMeter` gets a reference to `SpotPattern`.
- `Weights::pattern`: subtracted. Dust: `pattern_weight` (start value 3.0). Hair and scratch: 0.

In `score_with_texture`:

```rust
let relief = 1.0 - PATTERN_NEUTRAL_RELIEF * features.neutrality.unwrap_or(0.0);
let sum = /* current terms */
    - w.pattern * features.pattern * relief;
```

`PATTERN_NEUTRAL_RELIEF` (start value 0.5) makes the penalty smaller for a neutral spot on color film. Dust is neutral, colored fabric dots are not. The value is only 0.5, not 1.0, because black-and-white polka dots on a color film are also almost neutral. B&W film has no neutrality, so the penalty is full.

The bias does not change: a region that is not a pattern member keeps its score.

## B.5 Flag

Add `DefectFlag::PatternSuspected`. Set it if one or more dust regions have `pattern == 1.0` and a score below the accept threshold, but would pass with `pattern == 0.0` (the same method as `fails_by_texture`).

In the app (`screens/frame_view.rs`), add the message: "Repeated small spots (fabric, mesh): some dust may stay."

## B.6 Parameters

New fields in `DetectParams`. Pixel values are at the reference scale (166.7 px/mm).

| Parameter | Default | In mm | Reason |
|---|---|---|---|
| `pattern_radius_px` | 200 | 1.2 | SCN uses 5 mm on prints. A 10×15 cm print is about 4× a 35mm frame. |
| `pattern_min_gap_px` | 12 | 0.075 | Ignores fragments of one speck. SCN: 0.3 mm on prints. |
| `pattern_area_ratio` | 0.6..=1.65 | — | SCN |
| `pattern_peak_ratio` | 0.7..=1.45 | — | SCN |
| `pattern_min_neighbors` | 3 | — | SCN |
| `pattern_spacing_cv_max` | 0.25 | — | Grid and woven patterns: about 0.1. Random points: about 0.5. |

New constants in `score.rs`:

| Constant | Start value |
|---|---|
| `pattern_weight` (dust) | 3.0 |
| `PATTERN_NEUTRAL_RELIEF` | 0.5 |

Tune these values with the synthetic test set (B.7).

## B.7 Tests

**Unit tests (`hard_cases.rs`)**

- A square grid of 25 equal dots, spacing 60 px → all are pattern members.
- 25 equal dots at random positions in the same area → no pattern member (cv above 0.25).
- A grid with alternate sizes 1× and 2× → no pattern member (area ratio).
- A grid with only 2 similar neighbors for each dot (a line of dots) → no pattern member.
- Dots closer than `pattern_min_gap_px` are not counted.

**Unit tests (`score.rs`)**

- A pattern member with `f_n = 0` loses 3.0 in `s`.
- A pattern member with `f_n = 1` loses 1.5 in `s`.
- B&W (`f_n = None`) loses 3.0.
- A region that is not a member keeps its score.

**Detection tests (synthetic frames)**

| Case | Film | Expected result |
|---|---|---|
| Colored polka-dot patch + neutral random dust | C-41 | Dots not accepted, dust accepted |
| Gray polka-dot patch + random dust | B&W | Dots not accepted, dust accepted |
| Dense random dust of similar size, no pattern | C-41, B&W | Recall within 2 points of the result without the rule |
| Regular mesh (thin grid lines, crossings as spots) | B&W | No dust accepted at the crossings |

**Metrics (M6-07 set)**

- Add the cases above to the synthetic set.
- Dust recall must not drop by more than 1 point.
- Report the false positives on the pattern frames, before and after.

## B.8 Documentation

- `docs/inverso-defect-detection.md` section 7.4: new row "Repeated small spots".
- Section 7.1: new feature `f_p`. Section 7.3: its weight.
- Section 4.2: new flag `PatternSuspected`.
- `docs/README.md`: new decision D-213.

---

## 2. Task order

| Step | Task | Depends on |
|---|---|---|
| 1 | `PixelScale` type, floors, new signatures, update the tests to `from_scan_size` | — |
| 2 | `film_scale` in the engine, `DefectKey`, log | 1 |
| 3 | Scale tests and 6x6 metrics | 2 |
| 4 | `SpotPattern` and its unit tests | 1 |
| 5 | Feature, weight, score tests | 4 |
| 6 | Flag and app message | 5 |
| 7 | Synthetic pattern frames, metrics, tuning | 3, 6 |
| 8 | Documentation (D-210, D-213) | 7 |

---

## 3. Decisions

1. **Format sizes:** the nominal table of A.3 is used. A per-roll field for the image area size is not in scope.
2. **Neutral relief:** the start value is 0.5. The synthetic tests of B.7 set the final value: lower it if black-and-white polka dots on color film still pass, raise it if neutral dust in a regular-looking group is lost. The final value is 0, so the code has no relief (D-213).
3. **Not in scope:** changes to the sharpness feature `f_s` and a width limit for line regions. The current behavior stays.

There are no open questions.
