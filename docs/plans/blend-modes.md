# Blend modes

Status: discussed, not started.

## Planned set (~20)
One shared list for brushes and layers.

- Basics: Normal, Erase, Behind
- Darken: Darken, Multiply, Color Burn, Linear Burn
- Lighten: Lighten, Screen, Color Dodge, Add
- Contrast: Overlay, Soft Light, Hard Light
- Compare: Difference, Subtract
- Color: Hue, Saturation, Color, Luminosity
- Mix: Parallel (user likes it)

## Engine status (`crates/sketch_core/src/brush/blend.rs`, `ColorBlendMode`)
- Already in the enum: Normal, Multiply, Screen, Overlay, Darken, Lighten, ColorDodge, ColorBurn, Add, LinearBurn, Subtract, HardLight, SoftLight, Difference, Behind, Erase, Parallel.
- Missing from the enum: Hue, Saturation, Color, Luminosity.
- Enum also has extras not in the planned set: Exclusion, Divide, VividLight, LinearLight, PinLight, HardMix.

## Gap
- From a .kpp we only read `CompositeOp` erase. Other brush blend modes paint as Normal.
- Brush blending modes are separate from texturing modes.
