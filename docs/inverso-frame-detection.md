# Inverso — Frame Detection Pipeline

> Part of the Inverso development plan (section 3.3 and 3.4).
> Crate: `detect`. Status: design. Implemented by the prompts in `docs/prompts/m2-frame-detection/`.

## 1. Purpose

This document describes how Inverso finds the image area in each scan. For each scan, the pipeline calculates:

1. the rotation angle of the frame;
2. the four edges of the image area;
3. the final crop rectangle;
4. a confidence score.

**Main constraint:** Scans often show the film holder (the plastic part that keeps the film flat). The holder is almost black and has straight, regular edges. **The pipeline must ignore the holder.** The frame is not always parallel to the holder edges. Thus the rotation must come only from the edges of the image area, never from the holder edges.

---

## 2. Terms

This document uses these terms with one meaning only.

| Term | Meaning |
|---|---|
| **Scan** | One input file. It shows one frame. |
| **Holder** | The plastic film holder. It blocks all light, so it is the darkest area of the scan. |
| **Backlight** | Areas where the light source is visible directly (for example, sprocket holes or gaps next to the film). It is the brightest area of the scan. |
| **Rebate** | The film border outside the image area. It is not exposed. On negatives, it shows the film base. |
| **Image area** | The exposed part of the frame. This is the area to keep. |
| **Edge point** | One pixel position where the image area starts. |
| **Side** | One of the four sides of the image area: top, bottom, left, right. |
| **Inward** | The direction from the scan border to the scan center. |
| **Proxy** | A reduced copy of the scan for detection. |

---

## 3. Why the gradient sign is the key

From the scan border to the scan center, a typical scan has three zones.

| Zone | C-41 negative | B&W negative | E-6 slide |
|---|---|---|---|
| 1. Holder | darkest | darkest | darkest |
| 2. Rebate | brightest (orange film base) | brightest (gray film base) | very dark (maximum density), but brighter than the holder |
| 3. Image area | darker than the rebate | darker than the rebate | brighter than the rebate |

Thus the two transitions have a known direction:

| Transition (inward) | C-41 / B&W | E-6 |
|---|---|---|
| Holder → rebate | dark → bright (strong) | dark → slightly less dark (weak) |
| Rebate → image area | **bright → dark** | **dark → bright** |

**Rule:** For negatives, the pipeline keeps only the edges that go from bright to dark in the inward direction. For slides, the pipeline keeps only the edges that go from dark to bright, and it removes the holder with a mask (step 5.2).

Canny gives clean edges, but it does not keep the sign of the gradient. Sobel and Scharr keep the sign. Thus the pipeline uses **Scharr** (a Sobel variant that is more accurate for small angles) for all edge measurements. Canny is not necessary.

---

## 4. Input and output

### 4.1 Input

- The linear RGB data of the scan (32-bit float), after the optional flat-field correction.
- The film type: C-41, B&W, or E-6.
- The film format: 35mm, or 120 (6x4.5, 6x6, 6x7, or 6x9), selected by the user.
- Optional: the roll estimate of the film base color (from earlier frames).
- Optional: the roll estimate of the holder mask (see section 7).

### 4.2 Output

```rust
pub struct FrameGeometry {
    /// Rotation in degrees. Positive value = clockwise in image coordinates (y points down).
    pub angle_deg: f32,
    /// The four corners of the image area, in normalized coordinates (0.0–1.0)
    /// of the scan, before rotation. Order: top-left, top-right, bottom-right, bottom-left.
    pub quad: [Point2<f32>; 4],
    /// Final crop after rotation and inner margin, in normalized coordinates
    /// of the scan before rotation (same convention as the project file).
    pub crop: Rect<f32>,
    /// 0.0 = no confidence, 1.0 = full confidence.
    pub confidence: f32,
    /// Reasons for low confidence. The UI uses them for the "Check" badge.
    pub flags: Vec<DetectionFlag>,
    /// Sides set by the weak-side fallback (5.10). The aspect check skips them.
    pub fallback_sides: Vec<Side>,
    /// The factors of `confidence` (5.12), for the debug output and the UI tooltip.
    pub confidence_factors: ConfidenceFactors,
}

pub enum DetectionFlag {
    WeakEdge(Side),
    HolderLimitsSide(Side),
    AspectRatioMismatch,
    FarFromRollMedian,
    SidesNotParallel,
}
```

---

## 5. Pipeline steps

### 5.1 Prepare the proxy

1. Scale the scan down to **1000 px on the long side**. Use an area filter (box average), not nearest-neighbor.
2. Calculate the luminance `Y` from linear RGB (Rec. 709 weights).
3. Convert to density: `D = -log10(max(Y, 1e-5))`. Density makes the contrast more uniform between dark and bright areas.
4. Apply a Gaussian blur with **sigma = 1.5 px**. This removes film grain and dust before the gradient calculation.
5. Keep a second proxy in linear RGB without blur. Steps 5.2 and 5.3 use it for color tests.

### 5.1a Order of the mask steps

The holder threshold, the backlight threshold, and the rebate need each other. The pipeline calculates them in this order:

1. **Reference level** (no mask needed):
   - Negatives with a roll estimate of the film base: use the luminance of that color. Slides do not use the roll estimate here: their roll film base is the dark rebate, and the slide reference level is used only for the backlight threshold (D-41).
   - Negatives without a roll estimate: the 90th percentile of `Y` on the full proxy. The holder is dark, so it only moves this value down a little. This assumes that the backlight covers less than 10% of the proxy. If it covers more, the reference level is the backlight level: then the roll film base estimate (second pass, section 7) or a manual film base area corrects the frame.
   - Slides without a roll estimate: the 98th percentile of `Y` on the full proxy (the image highlights).
2. Holder mask (5.2) with the reference level.
3. Backlight mask (5.3) with the reference level.
4. Rebate mask and film base color (5.4).
5. **Negatives only:** if the final rebate level differs from the reference level by more than 0.05 density, make the backlight mask and the rebate mask again with the final rebate level. Do not repeat more than once.

### 5.2 Make the holder mask

The holder is the darkest area. It is connected to the scan border.

1. Calculate the histogram of `Y` on the proxy.
2. Set the holder threshold `T_holder`:
   - For negatives: `T_holder` in density = `D_ref + 0.75 × (D_holder − D_ref)`, where `D_ref` is the density of the reference level (5.1a) and `D_holder` the density of the 0.5th percentile of `Y`. A dense sky of a well-exposed negative can be 1.5 density above the film base, so a fixed 25% of the reference level (0.6 density) put skies that touch the holder into `holder_mask` (D-44).
   - For slides: `T_holder` = halfway between the 0.5th percentile (holder) and the level of the darkest large non-holder area (rebate). Use Otsu's method on the darkest 30% of the histogram.
   - **Slides, separation test:** the unexposed slide rebate can be almost as dark as the holder. If the two Otsu class means differ by less than the holder separation limit (0.3 density), the holder and the rebate are **not separated**. Then:
     - use the roll holder mask if one is available (section 7);
     - if not, make `holder_mask` empty. The holder and the rebate become one dark area. The scan lines (5.6) still find the dark → bright edge of the image area, because the holder edge is not a rebate → non-rebate transition;
     - the frame gives no film base color (5.4), so the roll black point does not include holder pixels;
     - side limits by the holder (5.9) are not possible on this frame.
3. Mark the pixels with `Y < T_holder`. There is no saturation test: at holder levels, pixel noise gives a high saturation, so the test rejected almost all holder pixels on real scans (D-42).
4. Keep only the connected components that touch the scan border (flood fill from the border).
5. Apply a morphological closing (3 px), then a dilation (**3 px**). The dilation moves the mask over the holder edge, so the holder edge does not create edge points.

Result: `holder_mask`. All later steps ignore these pixels.

### 5.3 Make the backlight mask

The backlight is the brightest area: sprocket holes on 35mm film, and gaps between the film and the holder.

1. Mark the pixels with `Y` above the 99.5th percentile, and at least **2.5 times brighter** (negatives) or **1.5 times brighter** (slides) than the reference level (5.1a), or the final rebate level after step 5 of 5.1a.
2. Keep only the connected components with a small area (sprocket holes), or that touch the scan border or `holder_mask` (gaps). A gap between the film and the holder is often closed by the holder on the outside, so it does not touch the scan border (D-40).
3. Dilate the mask by 3 px.

Result: `backlight_mask`. All later steps ignore these pixels.

### 5.4 Find the rebate

**For negatives (C-41, B&W):**

1. Estimate the film base color. If a roll estimate is available, use it. If not, use the median color of the brightest 10% of the pixels that are not in `holder_mask` or `backlight_mask`.
2. For each pixel, calculate the color distance to the film base color, in density space, per channel: `dist = max_c |D_c - D_base_c|`.
3. Mark the pixels with `dist < 0.08` (density units). This is `rebate_mask`.
4. Apply a morphological opening (2 px) to remove isolated pixels.

**For slides (E-6):**

1. The rebate is the dark band between `holder_mask` and the image area.
2. Mark the pixels that are not in `holder_mask` and that have `Y` below a threshold: Otsu's method on the pixels outside `holder_mask`.

If the holder and the rebate are not separated (5.2, slides), the frame gives no film base color.

Result: `rebate_mask`. In a good scan, `rebate_mask` is a ring around the image area. The ring can be open on one or more sides (see 5.9).

### 5.5 Calculate oriented gradients

1. Calculate the Scharr derivatives `Gx` and `Gy` on the blurred density proxy.
2. For each side, calculate the **inward gradient** (the derivative in the inward direction):

| Side | Inward direction | Inward gradient |
|---|---|---|
| Left | +x | `+Gx` |
| Right | −x | `−Gx` |
| Top | +y | `+Gy` |
| Bottom | −y | `−Gy` |

3. In density space, "bright → dark" means that density goes up. Thus:
   - **Negatives:** a valid edge has an inward gradient **greater than** `+G_min`.
   - **Slides:** a valid edge has an inward gradient **less than** `−G_min`.
4. `G_min` = 0.02 density units per pixel (at proxy scale, D-54). Set it as a parameter.

### 5.6 Find the edge points with scan lines

The pipeline uses 1D scan lines. This method is simple, fast, and gives the correct side for each edge point.

1. For each side, define **N = 200** scan lines. The scan lines are parallel to the inward direction and are equally spaced between 10% and 90% of the side length. This excludes the corners, where the film holder and the rebate are less regular.
2. Walk along each scan line from the scan border to the scan center.
3. Skip all pixels in `holder_mask` or `backlight_mask`. Use only the **outer rebate ring** (D-50, D-51): the rebate components that come within 10 px of `holder_mask`, `backlight_mask`, or the scan border. The rebate is always at the outer side of the frame, so a thin picture area with the film base color in the middle of the scan (for example trees) is not rebate and gives no transition. The 10 px gap is for the soft holder edge, which is neither holder nor rebate (up to 7 px on the real proxies). The rebate width itself has no limit, because it differs between the sides. When the holder mask is empty (slide not separated), the dark area touches the scan border, so the rule still works.
4. Search only the outer part of the scan line: from the first pixel that is not in `holder_mask`, over the **search depth** `rebate_max + tan(max_rotation) × 0.4 × side_length + 10 px`, but not past the scan center. `rebate_max` is the edge search depth parameter (25%) of the proxy size along the scan line; `0.4 × side_length` is the distance from the side center to the outermost scan line (D-46). In the second pass (section 7), search only ±2% of the proxy size along the scan line around the roll median position of this side. A side that the first pass found (not weak) uses its own first-pass position instead, because a frame can sit a little higher or lower in the holder (D-86).
5. Find all **transitions**: a rebate pixel followed by a run of more than 8 px of non-rebate pixels. Masked pixels end a run. Call the position of the last rebate pixel `r`.
6. For each transition, search a window of ±6 px around `r` for the pixel with the largest valid inward gradient (see 5.5). If it is below `G_min`, the transition gives no candidate.
7. Refine each candidate to sub-pixel accuracy: the position where the **linear** luminance crosses the middle of the levels 3 px before and 3 px after the gradient peak. Pixel averaging is linear, so in density a high-contrast edge moves toward its dark side (0.15 px on negatives, 0.25 px on slides in the synthetic tests); a parabola fit on the density gradient keeps this bias (D-47).
8. Keep **all candidates** of the scan line (at most 4, the outermost ones). The line fit (5.7) selects the right one.

Why several candidates: one scan line can cross more than one transition. Examples: edge print (frame numbers, film name) in the rebate, and dark shadows of an underexposed negative that have almost the film base color. These give transitions that are not the image edge. Edge print covers only a part of the side, and shadow borders are not straight. Only the image edge gives a straight line on almost all scan lines.

**If a scan line finds no rebate** (the holder touches the image area directly), go to step 5.9.

Result: four sets of candidate edge points, one set for each side.

### 5.7 Fit the side lines

Each side first gets its own line. Then the **rectangle rule** (D-49) makes the sides agree: the image area is a rectangle, so the four side lines must be at about 90° to each other (opposite sides parallel, adjacent sides perpendicular). A side line that breaks this rule is a wrong edge, even if it has a high inlier ratio. One good side gives the frame angle with high accuracy; the other sides then need only their position, which is a much simpler and more robust search.

The **angle gate** (D-50) rejects RANSAC sample lines at a wrong angle. The reference is the scan axis, with the maximum rotation (±7°) as the tolerance. The gate only rejects lines: it never gives the rotation. A gate relative to the holder edges (inner edge of `holder_mask`, tolerance about 3°) is not used: on all test scans the holder is close to the scan axes, so it would add nothing. Add it only if a scan with a strongly rotated holder needs it.

1. For each side, fit a line to the edge points with **RANSAC**:
   - Number of iterations: 500.
   - Inlier distance: 1.0 px (proxy scale).
   - Minimum inlier ratio: 40% of the scan lines.
   - A scan line counts as an inlier only once, even if more than one of its candidates is near the line.
   - Reject a sample line whose angle to the side axis is more than the maximum rotation (angle gate).
   - Select the line with the most inlier scan lines. If two lines have almost the same support (less than 10% difference), select the line with the higher mean gradient.
2. Refine each line with a least-squares fit on the inliers only.
3. Record for each side: the line, the inlier ratio, and the mean gradient at the inliers.
4. If a side has an inlier ratio below 40%, mark it as **weak** (`DetectionFlag::WeakEdge`).
5. **Frame angle:** the weighted mean of the angles of the sides that are not weak and are within the rectangle tolerance of their weighted median (angle relative to the side axis, as in 5.8; weight `inlier_ratio × mean_gradient`). The median rejects a side that disagrees; the mean averages the others, because the edges of a real frame are not exactly parallel (D-90).
6. **Rectangle rule:** a side that is weak, or whose angle is more than the **rectangle tolerance** (0.5°) from the frame angle, is fitted again with its direction fixed to the frame angle. With a fixed direction the fit is 1D: each candidate gives an offset, and the offset with the most inlier scan lines wins (same inlier distance and tie rule as step 1). The offset is then refined to the mean offset of its inliers (least squares with a fixed direction). The side is weak if the inlier ratio stays below 40%.
7. **No good side:** if all sides are weak, keep the lines of step 2 and do not set a frame angle. Section 5.8 handles the holder-limited exception.

Result: four side lines, and the frame angle. No side that is not weak is more than the rectangle tolerance from the frame angle.

### 5.8 Calculate the rotation

1. The rotation is the frame angle of 5.7 step 5: the **weighted mean around the weighted median** (D-90) of the angles of the lines that are not weak, relative to the nearest axis (horizontal for top and bottom, vertical for left and right). The weight is `inlier_ratio × mean_gradient`. The angle gate of 5.7 already rejects lines at more than **±7°**.
2. If the angles of opposite sides differ by more than 0.5°, add `DetectionFlag::SidesNotParallel`. Possible causes: film curl, lens distortion, or a wrong edge. After the rectangle rule (5.7 step 6) no accepted side is more than 0.5° from the frame angle, so two opposite sides differ by at most 1°.

**Important:** The holder edges are in `holder_mask`. Thus they never give edge points, and they never change the rotation.

**Exception: no rebate side.** If no side gives a valid angle and one or more sides are limited by the holder (5.9), use the angles of the holder-limited lines. Example: a mounted slide, where the mount covers the rebate on all four sides. In this case the mount opening is the correct crop, so its angle is also the correct rotation.

### 5.9 Sides limited by the holder

Some holders cover the rebate on one or more sides, or leave only a rebate strip of a few pixels. On these sides, the holder touches the image area directly, or so nearly that the blur keeps the strip above the rebate tolerance and the mask opening removes it (D-53). Such a scan line finds no rebate and gives no candidate. On the real proxies, 34 of 83 weak sides have scan lines without rebate: 16 sides on more than 60% of the scan lines, 18 sides on 10–60%.

1. Each scan line without rebate gives one **holder-edge candidate**: the first pixel outside `holder_mask` on the scan line (the inner edge of the mask). This also works for a side where only a part of the scan lines finds no rebate.
2. Holder-edge candidates never go into the free RANSAC fit of 5.7 (steps 1–4), so they never change the frame angle. They go only into the fit with a fixed direction (5.7 step 6), together with the rebate candidates of the side: the holder angle cannot change the side direction.
3. If most inliers of the accepted line are holder-edge candidates, mark the side with `DetectionFlag::HolderLimitsSide`. The side is not weak for this reason alone.
4. **Exception: no rebate side.** If no side is good (5.7 step 7), fit the holder-limited sides with RANSAC on their holder-edge candidates and use their angles for the rotation (see the exception in 5.8).
5. After the rotation, move this side inward until the crop rectangle is fully inside the holder opening. The holder edge is outside the image edge by at most the thin rebate strip, so the inner margin (5.10) removes the rest. The push applies to every side, because a rotated holder can cover a part of a side that is not holder-limited, and it also keeps the crop inside the scan. First it tests only the 10–90% span of each edge (a holder band along an adjacent side crosses the ends of the edge), then the full edges for the corners. Each step moves only the side with the largest blocked share of its edge, so a holder corner moves the side that it covers most and not a correct adjacent side (D-64).

### 5.10 Make the crop rectangle

1. Rotate the four lines by `−angle_deg` around the proxy center.
   **Weak sides:** do not use the fitted line of a weak side (5.7) that is not limited by the holder. Replace it with a line parallel to the opposite side, at this distance:
   - the roll median crop size, if available (second pass, section 7);
   - else the size that the expected aspect ratio (5.11) gives from the length of the two other sides. The long side of the frame lies along the long side of the scan.

   A side set by the expected size is placed again from the crop after the holder push (5.9 step 5), because a fixed-position side can be in the holder before the push. If the weak side has a fitted line within the aspect tolerance (4%) of the expected size, that line is used (D-65).

   If two opposite sides are both weak, or if most scan lines of a weak side find no rebate (the holder or the scan border touches the image area, D-59), use the roll median crop position if available. If not, use the scan border or the inner edge of `holder_mask` (whichever is nearer to the center), and keep `WeakEdge`. A side set by this fallback does not count in the aspect ratio check (5.11).
2. Intersect the lines to get the four corners (`quad`).
3. Calculate the largest axis-aligned rectangle inside `quad`.
4. Apply the **inner margin**: move each side inward by 1% of the rectangle size (parameter). This removes the remaining rebate pixels and the soft edge of the frame.
5. Convert all coordinates from proxy pixels to normalized coordinates (0.0–1.0). The result does not depend on the proxy size or on the full resolution.

### 5.11 Check the aspect ratio

1. Calculate the aspect ratio of the crop rectangle (long side / short side).
2. Compare it with the expected aspect ratio:

| Format | Expected ratio |
|---|---|
| 35mm | 1.50 |
| 6x4.5 | 1.35 |
| 6x6 | 1.00 |
| 6x7 | 1.24 |
| 6x9 | 1.50 |

The 120 ratios come from the real image areas (6x4.5 ≈ 56 × 41.5 mm, 6x7 ≈ 56 × 69.5 mm), not from the nominal names (D-138).

3. The user selects the format of the roll; there is no automatic format (D-138).
4. If the difference is more than 4%, add `DetectionFlag::AspectRatioMismatch`.

Note: the inner margin and camera framing change the ratio a little. Thus the tolerance is 4%, not 0%.

### 5.12 Calculate the confidence

The confidence is the product of these factors, each between 0.0 and 1.0:

| Factor | Calculation |
|---|---|
| Edge strength | mean of `min(1, mean_gradient / (3 × G_min))` over the four sides |
| Edge coverage | mean over the four sides of `min(1, inlier_ratio / spanned_share)`: `spanned_share` is the share of the scan lines of the side that cross it between its two corners (D-61) |
| Aspect ratio | `1 − min(1, aspect_error / 0.10)` |
| Parallel sides | `1 − min(1, angle_difference / 2°)` |
| Holder-limited sides | 0.9 for each side with `HolderLimitsSide` |
| Weak sides | 0.75 for each side with `WeakEdge` (D-62) |

Holder-edge candidates have no edge strength (D-58): the edge strength of a side is the mean over its image-edge inliers, and a side with only holder-edge inliers has the edge-strength factor 1.0. The reference stays `3 × G_min` = 0.06 (D-63).

The aspect factor is 1.0 when the aspect check does not apply (a side set by the weak-side fallback).

A frame gets the "Check" badge in the UI if it has `FarFromRollMedian` or `AspectRatioMismatch`, or if all four sides are weak (D-89). The confidence score is not used for the badge: on the test rolls it does not separate good and bad frames.

---

## 6. Roll consensus

All scans of one roll use the same setup. The pipeline uses this to correct bad detections.

1. Run steps 5.1 to 5.12 on all frames of the roll. Use `rayon` to process the frames in parallel.
2. Calculate the **roll median** of:
   - the rotation;
   - the crop width and height;
   - the crop center position.
3. Calculate the median absolute deviation (MAD) of each value.
4. A frame is an **outlier** if one or more values are more than **3 × MAD** from the median (with a minimum tolerance of 1.5° for rotation (D-82), 2% for size, and 4% for position (D-87)).
5. For each outlier (a frame with all four sides weak has no measured angle, so its rotation is always an outlier, D-88):
   - replace the bad values with the roll median values;
   - keep the values that agree with the median (for example, keep a good rotation and replace only a bad crop size);
   - add `DetectionFlag::FarFromRollMedian`.
6. The roll median also gives the expected crop size for the next step (section 7).

**Exception:** If the roll has fewer than 4 frames, do not apply the consensus. Use the single-frame results.

---

## 7. Second pass with roll data

After the first pass on the full roll, the pipeline has two roll estimates:

1. **Film base color**: the median of the rebate colors of all frames, less the outliers (3 × MAD). This is the film base of the inversion (D-139). The second pass gets only the median of the frames with confidence ≥ 0.8, because the base of each frame moves a little from the roll median and the second-pass masks need a close base.
2. **Holder mask**: the pixel-wise median of the holder masks of all frames. With a fixed setup, the holder stays in the same position.

The pipeline then runs steps 5.1a to 5.12 a second time on the frames with confidence < 0.8, with these two estimates as input. The roll estimates make the detection more stable on underexposed and overexposed frames.

---

## 8. Difficult cases

| Case | Problem | Solution |
|---|---|---|
| Underexposed negative | The image area has almost the same density as the rebate. The edge is weak. | Roll consensus. Second pass with roll base color. "Check" badge. |
| Overexposed slide | The image area near the edge is very bright, but the rebate is also brighter than usual. | Otsu threshold on the actual scan (step 5.4). Roll consensus. |
| Dark image edge (night photo) | The image area near one side is almost as dark as the holder. On slides, the edge disappears. | Weak side. The other three sides give the rotation. The weak side is set from the opposite side with the roll median size or the aspect ratio (5.10). |
| Holder covers the rebate | No rebate on one or more sides. | Step 5.9. |
| Film not flat (curl) | The image edges are slightly curved. | RANSAC ignores the curved ends. Scan lines exclude the corners (10%–90%). `SidesNotParallel` flag. |
| Sprocket holes | Very bright areas in the rebate make false edges. | Backlight mask (step 5.3). |
| Light leaks, edge fog | The rebate has a different color near the image area. | Per-channel color distance with a tolerance (step 5.4). Weak side if the edge is lost. |
| Edge print (frame numbers, film name) | Text in the rebate makes transitions on some scan lines. | Several candidates per scan line (5.6). The text covers only a part of the side, so the line fit selects the image edge (5.7). |
| Underexposed shadows at the edge | Shadows have almost the film base color, so the rebate mask goes into the image. | Several candidates per scan line (5.6). Second pass with a narrow window around the roll median edge (section 7). |
| Mounted slide | The mount covers the rebate on all sides. | Rotation from the mount opening (exception in 5.8). |
| E-6 rebate as dark as the holder | Otsu cannot separate holder and rebate. | Separation test (5.2): roll holder mask, or holder and rebate as one dark area. No film base color from this frame. |
| Frame partly outside the scan | One side of the image area is outside the scan. | No edge points on that side. Use the scan border as the limit. Add `WeakEdge`. |

---

## 9. Parameters

All parameters are in the roll settings file. The UI does not show them by default. The "Advanced detection" section of the new roll dialog shows the parameters that a user can understand (D-141); the others keep their defaults.

| Parameter | Default | Unit |
|---|---|---|
| Proxy long side | 1000 | px |
| Blur sigma | 1.5 | px (proxy) |
| `G_min` | 0.02 | density / px (proxy), D-54 |
| Rebate color tolerance | 0.08 | density |
| Holder mask dilation | 3 | px (proxy) |
| Scan lines per side | 200 | — |
| Scan line range | 10%–90% | of side length |
| Edge search window | ±6 | px (proxy) |
| Edge search depth | 25% | of proxy size along the scan line, plus rotation shift and 10 px (D-46) |
| Candidates per scan line | 4 | — |
| Second-pass search window | ±2% | of proxy size along the scan line |
| Holder separation limit (slides) | 0.3 | density |
| Backlight factor (negatives) | 2.5 | × reference level (D-43) |
| Backlight factor (slides) | 1.5 | × reference level |
| RANSAC iterations | 500 | — |
| RANSAC inlier distance | 1.0 | px (proxy) |
| Minimum inlier ratio | 40% | — |
| Maximum rotation (also the angle gate of the line fit) | ±7 | degrees |
| Rectangle tolerance | 0.5 | degrees (D-49) |
| Inner margin | 1.5% (D-83) | of crop size |
| Aspect ratio tolerance | 4% | — |
| "Check" confidence limit | 0.6 | — |
| Roll outlier limit | 3 × MAD | — |

---

## 10. Implementation notes

### 10.1 Crates

| Function | Crate |
|---|---|
| Resize, blur | `image`, `imageproc` (`gaussian_blur_f32`) or a custom separable filter |
| Scharr filter | `imageproc` (`gradients`) or a custom 3×3 kernel |
| Connected components, flood fill, morphology | `imageproc` (`region_labelling`, `morphology`) |
| Otsu threshold | `imageproc` (`contrast::otsu_level`) |
| RANSAC, least-squares fit | Custom code (short) or `nalgebra` for the linear algebra |
| Parallel processing | `rayon` |

### 10.2 Code structure

```
crates/detect/src/
├── lib.rs           # public API: detect_roll() (detect_frame() only for tests)
├── proxy.rs         # 5.1
├── mask.rs          # binary mask: morphology, connected components
├── masks.rs         # 5.2, 5.3, 5.4
├── gradient.rs      # 5.5
├── scanlines.rs     # 5.6
├── fit.rs           # 5.7 (RANSAC, angle gate, rectangle rule)
├── geometry.rs      # 5.8, 5.9, 5.10
├── validate.rs      # 5.11, 5.12
├── consensus.rs     # 6, 7
└── params.rs        # 9
```

### 10.3 Debug output

The `detect` crate has a debug mode. In debug mode, it writes one PNG image for each step:

1. the proxy in density;
2. `holder_mask`, `backlight_mask`, and `rebate_mask` as colored overlays;
3. the edge points for each side (different colors for inliers and outliers);
4. the four lines and the final crop.

The CLI enables debug mode with `inverso-cli detect --debug ./out`. These images make the tuning of the parameters much faster.

---

## 11. Tests

### 11.1 Test dataset

The dataset has at least 5 rolls:

- 35mm C-41, 35mm B&W, 35mm E-6;
- 120 C-41 (6x6 and 6x7);
- at least one roll with the holder visible on all sides;
- at least one roll with the holder touching the image area on one side;
- frames that are underexposed, overexposed, and with dark image edges.

Each frame has a **reference geometry**: rotation and crop. It starts from the detection output, and the user reviews and corrects it (D-28).

### 11.2 Metrics

| Metric | Target |
|---|---|
| Rotation error (median) | < 0.1° |
| Rotation error (95th percentile) | < 0.3° |
| Crop IoU with the reference (median, crop without the inner margin) | > 0.97 (D-81) |
| Frames with holder pixels in the crop | 0% |
| Frames with rebate pixels in the crop, more than 5 proxy pixels outside the reference (D-77, D-92) | < 2% |
| False "Check" badges (good frame marked) | < 10% |
| Missed bad frames (bad frame without badge) | < 2% |

The CI workflow runs these tests on `main` and fails if a metric is below its target.

### 11.3 Unit tests

- Synthetic images: a dark holder, a bright rebate, and a darker image area, with known rotation (−5° to +5°) and known holder angle (different from the frame angle). The test makes sure that the rotation comes from the frame and not from the holder.
- Synthetic images with one side covered by the holder (step 5.9).
- Synthetic images with sprocket holes (step 5.3).
- Synthetic E-6 images (inverted polarity).
- Synthetic E-6 images where the rebate is as dark as the holder (separation test, 5.2).
- Synthetic mounted slides: holder on all four sides, rotated (exception in 5.8).
- Synthetic edge print in the rebate on one long side (5.6, 5.7).
- Synthetic underexposed frame with shadows near the base color at one edge, and a frame with one weak side (5.10 fallback).
