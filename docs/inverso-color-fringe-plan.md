# Inverso — Plan: Color Fringe Removal

Plan for the removal of the color fringes that the **scanning lens** adds: purple fringing and chromatic aberration. It is based on the repository at commit `ecc1cbf` (23 Dec 2026).

| Part | Change |
|---|---|
| A | Lateral chromatic aberration: measure the size difference of the red and blue images against green, and remove it in the crop step. |
| B | Purple fringing: limit the color at strong edges to the colors on the two sides of the edge. |
| C | One roll switch, "Remove color fringes", and two sliders in the side panel of the light table. |
| D | Remove "Flip horizontally" from the "New roll" dialog. |

Part B needs Part A. Without Part A, most of the fringe that Part B sees is a shift, and Part B removes a shift badly (section 3).

---

## 1. References

| Source | What we use | What we do not use |
|---|---|---|
| [1] [RayXie29/Chromatic_aberration_correction](https://github.com/RayXie29/Chromatic_aberration_correction), an implementation of "Removing chromatic aberration by digital image processing" (Optical Engineering 49(6), 2010) | At an edge, the color differences R−G and B−G must stay between their values on the two sides of the edge. Green is the reference. | The search along rows, then columns, and the 8-bit thresholds. It changes thin bars to the color of their background (section 3). |
| [2] [Kim and Park, EUSIPCO 2008](https://www.eurasip.org/Proceedings/Eusipco/Eusipco2008/papers/1569101556.pdf), purple fringing with gradient information and desaturation | A fringe is only near a strong edge next to a bright area, so all other pixels stay as they are. | The fixed purple test (`B−G > 25`, `R−B < 25`), the 90% highlight test, and the desaturation to gray (section 2). |

Repository [1] has no license file. Use the idea only. Do not copy its code.

## 2. Why the methods need a change for film scans

1. **The scan of a negative is not neutral.** The orange mask gives each channel another level, so a fixed RGB test for "purple" has no meaning. The log values have no such problem: a gain of one channel adds a constant, and the constant is the same on both sides of an edge.
2. **The inversion changes the fringe color.** The rule must work in both directions:

   | In the scan (light) | In the print of a negative | In the print of a slide |
   |---|---|---|
   | Too much red and blue at the edge (purple) | Green | Purple |
   | Too much green at the edge | Purple | Green |

3. **"Near a highlight" also changes.** The bright side of the scan is the shadow of the print. The contrast between the two sides is the useful test, not an absolute level.
4. **Desaturation to gray is wrong on camera RGB.** Gray in the scan is not gray in the print. The limit from the two sides of the edge has no such error.

So the plan keeps the edge condition of [2] and replaces its color test and its correction with the color limits of [1], in log values.

## 3. Measurements on real scans

Prototype results on full scans in linear camera RGB. The prototype is not in the repository.

**Shift.** The shift of red and blue against green grows linearly with the distance from the scan center. This is lateral chromatic aberration. Median for each frame, in pixels at the image corner:

| Roll | Red | Blue |
|---|---|---|
| `c41-35mm-unknown` (Canon, 11 frames) | −3.5 to −3.9 | +3.6 to +4.2 |
| `c41-35mm-xtra400` (X-T4, 9 usable frames of 12) | −0.1 to +0.4 | −0.7 to −1.0 |
| `c41-35mm-portra160` (X-T4, 2 frames) | +0.1, +0.7 | −0.8, −1.6 |
| `bw-35mm-ortho400` (X-T4, 2 frames, from the shift at 0.6–0.8 of the corner distance) | about +1.2 | about −1.2 |

- The value is stable in a roll, so one value for the roll is correct. The two Portra frames differ, probably because of another focus.
- Frames with little detail give 0 to 5 usable patches. They must not vote.
- TIFF files from another program (`Cinestill400d`) give a wide spread. The measurement needs a rejection rule.

**Visual comparison** at 300%, on one Canon and one xtra400 frame:

| Variant | Canon (large fringe) | xtra400 (small fringe) |
|---|---|---|
| Method of [1] in log values | Most of the fringe goes; some color stays | **Thin brown bars become blue.** It changes about 50% of the pixels |
| Shift only (Part A) | Almost all of the fringe goes | The fringe goes, the bars keep their color |
| Shift, then the rule of Part B (radius 5) | The same or a little better | The bars keep their color. It changes about 6% of the pixels |

**Purple fringing (defocus of one color).** The checked frames have only a small part of this type, so a synthetic edge gives the numbers. Red and blue, or green, get a larger blur than the other channels. Total color error with the rule of Part B:

| Case | Radius 5 | Radius 8 | Radius 12 |
|---|---|---|---|
| Red and blue, small blur | −71% | −72% | −72% |
| Red and blue, wide blur | −61% | −83% | −85% |
| Green blurred (purple in the print) | −67% | −83% | −84% |
| Thin bar of 6 px, all cases | −8 to −14% | −8 to −16% | −8 to −16% |

Radius 8 is the start value. The rule does almost nothing on a thin bar. This is the safe result: the center of the bar is the only sample of its color, so the rule cannot know if this color is real.

**Open point:** Part B was not checked on a real scan with strong purple fringing. M11-05 needs one from the user.

## 4. Part A — Lateral shift

### 4.1 Type

In `inverso-core`:

```rust
/// Size difference of the red and blue images against the green image, from
/// the lateral chromatic aberration of the scanning lens. A value of 0.001
/// moves a point at 1000 px from the scan center by 1 px.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorShift {
    pub red: f32,
    pub blue: f32,
}
```

The value has no unit, so it is correct for each scan size of the same lens.

**Sign:** with the shift `s`, the scan has `C(r) = G(r · (1 + s))`, where `r` is the vector from the scan center. The corrected channel is `C'(r) = C(r · (1 − s))`. Green never moves.

### 4.2 Correction

The crop step already takes a bilinear sample for each output pixel. Give red and blue their own sample position there. Thus there is no second interpolation and no new pass.

1. `CropGeometry` gets the source center and the `ColorShift`. A zero shift gives the same values as now.
2. `crop_rotate` (CPU) and `crop_rotate.wgsl` (GPU) sample each channel at `scan_center + (p − scan_center) · (1 − s)`.
3. A frame without a crop needs the full scan as its crop if the shift is not zero. Now `crop_geometry` in `engine/src/pipeline.rs` gives `None` for it.

The green channel does not change, so crops, manual dust spots, and detection areas stay in place.

### 4.3 Measurement

For one full scan, after the decode:

1. Take `log10` of the values, with the floor `MIN_TRANSMISSION`. Use the mean of 3 × 3 pixels against the grain.
2. Divide the inner 80% of the scan into patches of 96 × 96 px. Use every second pixel of each axis.
3. In each patch, fit `log C = a + b · log G + c · dG/dr + d · lap(G)` for red and for blue. `dG/dr` is the gradient of `log G` away from the scan center, `lap(G)` its Laplacian. The Laplacian term takes a different blur, so it does not change the shift.
4. The shift of the patch in pixels is `c / b`. Divide it by the distance from the scan center in pixels to get `s`.
5. Skip a patch with an RMS of `dG/dr` below 0.01 per pixel, or nearer to the center than 15% of the corner distance.

For the roll:

1. Measure at most 8 frames, at equal steps through the roll.
2. Put the patches of all frames together. The median for each channel is the result.
3. The result is zero for both channels if there are fewer than 30 patches, or if a median is above 0.003 (about 11 px at the corner of a 26 MP scan), because a real lens does not reach it.
4. Log the patch count, the medians, and the quartiles.

The prototype needs about 3 s of CPU time for each 26 MP frame, decode included. So 8 frames need a few seconds on a desktop computer.

## 5. Part B — Purple fringing

A pure function in `inverso-core`, on linear camera RGB at full resolution:

1. Make `g = log10 G`, `r = log10 R − g`, and `b = log10 B − g`, each as the mean of 3 × 3 pixels. Use the floor `MIN_TRANSMISSION`.
2. For each pixel, find the darkest and the brightest `g` in a square window with the radius `FRINGE_RADIUS`.
3. If the difference of the two is below `FRINGE_CONTRAST`, the pixel does not change.
4. The allowed range of `r` is from the smaller to the larger of its values **at these two positions**, plus `FRINGE_TOLERANCE` on each side. The same for `b`.
5. If the value of the pixel is outside the range, move it to the nearest limit: multiply red (or blue) by `10^(limit − value)`. Green does not change.
6. The strength (0.0 to 1.0) sets how far the value moves to the limit: 1.0 is the full correction, 0.0 changes nothing.

| Constant | Start value | Reason |
|---|---|---|
| `FRINGE_RADIUS` | 8 px | Section 3. It is in scan pixels, because the width comes from the lens and the sensor, not from the film. |
| `FRINGE_CONTRAST` | 0.2 (log10) | Edges with less contrast show no visible fringe. |
| `FRINGE_TOLERANCE` | 0.02 (log10) | About 5%, near the grain level after the 3 × 3 mean. |

Two properties are important:

- **The brightest and darkest positions, not the ends of a line.** In a thin bar, the darkest position is the bar itself. Thus its own color is in the range.
- **Each pixel uses only the input image.** The result does not depend on a row or column order, and the rows run in parallel.

Use a separable search for the positions (rows, then columns). A full window of 17 × 17 is too slow. Target: at most 1 s for 26 MP on a desktop computer.

**Known limits**

- Fringes on structures thinner than the fringe stay in part. Part A removes their lateral component.
- A small object with a real color between a dark and a bright area, all inside 17 px, can lose some color.

## 6. Position in the pipeline

```
decode → flat field → crop + color shift (A) → defect detection → fringe rule (B)
       → downscale → dust fill → exposure gain (slide) → conversion → mirror, turn
```

- Part B runs after the defect detection. So the detector input does not depend on Part B.
- Part A changes the detector input. This is good: `inverso-defect-detection.md` lists chromatic aberration as a source of false edge color. The detection key must have the shift.
- Part B runs on the CPU. The dust fill does the same. An export on the GPU with the switch on then uses the split chain, not the single chain (`needs_no_cpu_step`).

**Film types:** C-41 and E-6. A B&W print has no color, so the setting has no effect on a B&W roll and the switch is hidden.

## 7. Roll setting

`Roll` gets one optional field:

```rust
/// Removal of the color fringes of the scanning lens. `None` until the
/// user turns it on for the first time.
pub fringe_removal: Option<FringeRemoval>,
```

```rust
pub struct FringeRemoval {
    pub enabled: bool,
    /// Color shift that the app measured on the scans of the roll.
    pub shift: ColorShift,
    /// Part of the measured shift to remove, 0.0 to 2.0; 1.0 = as measured.
    pub shift_amount: f32,
    /// Strength of the fringe rule, 0.0 to 1.0.
    pub fringe_amount: f32,
}
```

```toml
[fringe_removal]
enabled = true
shift_amount = 1.0
fringe_amount = 1.0

[fringe_removal.shift]
red = -0.00122
blue = 0.00124
```

- "Off" keeps the measured shift and the slider values. So the user can compare on and off without a new measurement.
- Both amounts are 1.0 by default. A load limits them to their range, and a value that is not finite gives the default.
- The measured shift does not change when a slider moves. The pipeline uses `shift × shift_amount`.
- Project format **version 11**. Older versions must refuse the file, because their save would drop the setting. A version 10 file loads with the setting off.
- The default is off. Existing projects do not change.

The app measures the shift when the user turns the switch on for the first time, not in the roll analysis. So old projects work in the same way as new ones, and a roll without the setting has no extra cost.

**App flow** (side panel of the light table, section "Roll", under "Flip all horizontally"):

1. The user turns on "Remove color fringes".
2. The switch is disabled and shows "Measuring the lens…" while `Engine::measure_color_shift` runs in a task.
3. The result goes into the roll with one undoable command. The frame view renders again. The thumbnails do not have the fringe removal, so they do not render again (D-222).
4. While the setting is on, two sliders show under the switch:

   | Slider | Range | Default | Field |
   |---|---|---|---|
   | "Purple fringing" | 0–100% | 100% | `fringe_amount` |
   | "Color shift" | 0–200% | 100% | `shift_amount` |

   "Purple fringing" is first, because it is the main purpose of the feature. "Color shift" goes above 100% because the measurement is a median: on a roll with more than one focus setting, some frames need more. One drag is one undo step.
5. A later "off" and "on" changes only `enabled`. There is no new measurement.
6. If the measurement finds no reliable shift, the setting is on with a zero shift. Part B still works. The "Color shift" slider is disabled, because it has nothing to change.
7. If no frame can be read, the setting stays off and the app shows the error.

**CLI:** `inverso-cli convert --remove-fringes` measures the shift and turns the setting on for the roll. A project keeps its stored setting without the option.

## 8. Mirror option

Remove "Flip horizontally" from the "New roll" dialog. "Flip all horizontally" in the light table and the per-frame flip stay. This changes D-214.

## 9. Not in scope

- Separate sliders for red and blue, and controls for the radius or the contrast of the fringe rule.
- Sliders in the frame view. The setting is for the full roll.
- A per-frame setting.
- Part B on the GPU. Do it only if the CPU time is a problem.
- Lens profiles, distortion, and a decentered lens.
- Sharpening of the channel with the larger blur.

## 10. Task order

| Prompt | Task | Depends on |
|---|---|---|
| M11-01 | Remove "Flip horizontally" from the "New roll" dialog | — |
| M11-02 | `ColorShift` in the crop step, CPU and GPU | — |
| M11-03 | Measurement of the shift | M11-02 |
| M11-04 | Fringe rule | — |
| M11-05 | Roll setting, pipeline, CLI, check on real scans | M11-02, M11-03, M11-04 |
| M11-06 | Switch and sliders in the light table | M11-01, M11-05 |

## 11. User choices

The user confirmed these choices on 23 Dec 2026. A prompt records each one in `docs/README.md` when it does the work.

1. One switch for both parts, off by default, with sliders for the amounts.
2. The measurement runs when the user turns the switch on, not in the roll analysis.
3. No effect on B&W rolls, and no switch for them.
