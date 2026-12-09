# iced_audio compatibility check

| Item | Result |
|---|---|
| Date of the check | 2026-12-09 |
| Latest release on crates.io | `iced_audio` **0.17.1** (released 2026-09-24) |
| Supported iced version | **0.14** (`iced = "^0.14.0"`, `iced_core = "^0.14.0"`, `iced_graphics = "^0.14.0"`) |
| Source | crates.io release. A git dependency is not necessary. |
| License | MIT (compatible with GPL-3.0-or-later) |
| Widgets | `Knob`, `HSlider`, `VSlider`, `XYPad`, `Ramp`, `ModRangeInput` |

Versions 0.14.1 to 0.17.1 all use iced 0.14.

## Result

`iced_audio` 0.17.1 supports iced 0.14. M4 can use its `Knob` and `XYPad` (for
example temperature and tint together) and does not need a custom Canvas knob.

The dependency is not added yet. Add it in the prompt that first uses a knob or
the XY pad, pin it with `=0.17.1` in `[workspace.dependencies]`, and run
`cargo deny check licenses`. Its iced features (`advanced`, `canvas`, `image`)
must not pull a second iced version: check `cargo tree -d` after you add it.
