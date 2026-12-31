//! Seeded random values for Krita's fuzzy sensors.
//!
//! Krita `KisDynamicSensorFuzzyBase::value` returns `2 * u - 1` for a uniform `u` in `[0, 1]`,
//! so a fuzzy sensor gives a value in `[-1, 1]` (KisDynamicSensorFuzzy.cpp:25-37).
//! `fuzzy` (per dab) draws a new value for every dab. `fuzzystroke` (per stroke) draws one value
//! per option for the whole stroke (KisDynamicSensorFuzzy.cpp:30-31, 46; KisPerStrokeRandomSource.cpp:59-84).
//!
//! The engine has no global random state. Every value is a pure function of the stroke seed,
//! the dab index and the option stream, so the same stroke with the same seed always paints the same.

/// Which brush option is asking for a random value. Each option gets its own stream, so size and
/// rotation of one dab do not share a number. Krita's per-stroke key is the option name plus
/// "FuzzyStroke" (KisDynamicSensorFuzzy.cpp:46), which this mirrors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuzzyStream {
    Size,
    Opacity,
    Flow,
    Rotation,
    Jitter,
    Softness,
    Ratio,
    Spacing,
    TextureStrength,
    /// Scatter's sensor curve (fuzzy sensors only).
    Scatter,
    /// Scatter's horizontal random draw.
    ScatterX,
    /// Scatter's vertical random draw.
    ScatterY,
    /// Texture's per-stroke random X offset.
    TextureOffsetX,
    /// Texture's per-stroke random Y offset.
    TextureOffsetY,
}

impl FuzzyStream {
    /// A distinct, fixed number per stream. Changing these values changes every fuzzy brush.
    fn salt(self) -> u64 {
        match self {
            Self::Size => 1,
            Self::Opacity => 2,
            Self::Flow => 3,
            Self::Rotation => 4,
            Self::Jitter => 5,
            Self::Softness => 6,
            Self::Ratio => 7,
            Self::Spacing => 8,
            Self::TextureStrength => 9,
            Self::Scatter => 10,
            Self::ScatterX => 11,
            Self::ScatterY => 12,
            Self::TextureOffsetX => 13,
            Self::TextureOffsetY => 14,
        }
    }
}

/// SplitMix64 finaliser. Turns any 64-bit input into a well-mixed 64-bit output.
#[inline]
pub fn splitmix64(value: u64) -> u64 {
    let mut z = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Maps 64 random bits to `[0, 1)` using the top 24 bits. 24 bits fit exactly in an `f32`
/// mantissa, so the result is never 1.0.
#[inline]
fn unit_from_bits(bits: u64) -> f32 {
    (bits >> 40) as f32 / 16_777_216.0
}

/// The per-dab context for fuzzy draws: the stroke's seed and this dab's index in the stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FuzzyDab {
    pub stroke_seed: u64,
    pub dab_index: u64,
}

impl FuzzyDab {
    pub fn new(stroke_seed: u64, dab_index: u64) -> Self {
        Self { stroke_seed, dab_index }
    }

    /// Fresh value in `[-1, 1)` for this dab and stream (Krita `fuzzy`, per dab).
    pub fn per_dab(&self, stream: FuzzyStream) -> f32 {
        2.0 * self.per_dab_unit(stream) - 1.0
    }

    /// Fresh value in `[0, 1)` for this dab and stream.
    pub fn per_dab_unit(&self, stream: FuzzyStream) -> f32 {
        let dab_bits = splitmix64(self.stroke_seed ^ splitmix64(self.dab_index));
        unit_from_bits(splitmix64(dab_bits ^ stream.salt()))
    }

    /// Value in `[-1, 1)` that is the same for every dab of the stroke (Krita `fuzzystroke`).
    /// The top bit of the salt separates it from the per-dab values.
    pub fn per_stroke(&self, stream: FuzzyStream) -> f32 {
        let stroke_bits = splitmix64(self.stroke_seed ^ splitmix64(stream.salt() | (1 << 63)));
        2.0 * unit_from_bits(stroke_bits) - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_STREAMS: [FuzzyStream; 12] = [
        FuzzyStream::Size,
        FuzzyStream::Opacity,
        FuzzyStream::Flow,
        FuzzyStream::Rotation,
        FuzzyStream::Jitter,
        FuzzyStream::Softness,
        FuzzyStream::Ratio,
        FuzzyStream::Spacing,
        FuzzyStream::TextureStrength,
        FuzzyStream::Scatter,
        FuzzyStream::ScatterX,
        FuzzyStream::ScatterY,
    ];

    #[test]
    fn same_seed_and_dab_give_the_same_value() {
        let a = FuzzyDab::new(42, 7);
        let b = FuzzyDab::new(42, 7);
        for stream in ALL_STREAMS {
            assert_eq!(a.per_dab(stream), b.per_dab(stream));
            assert_eq!(a.per_stroke(stream), b.per_stroke(stream));
        }
    }

    #[test]
    fn per_dab_values_stay_in_minus_one_to_one() {
        for seed in [0u64, 1, 42, u64::MAX] {
            for dab in [0u64, 1, 1000, u64::MAX] {
                for stream in ALL_STREAMS {
                    let v = FuzzyDab::new(seed, dab).per_dab(stream);
                    assert!(v.is_finite() && (-1.0..1.0).contains(&v), "seed {seed} dab {dab}: {v}");
                }
            }
        }
    }

    #[test]
    fn per_dab_values_change_between_dabs_and_streams() {
        let values: Vec<f32> = (0..64).map(|dab| FuzzyDab::new(9, dab).per_dab(FuzzyStream::Size)).collect();
        let distinct = values.iter().filter(|v| **v != values[0]).count();
        assert!(distinct > 50, "dab values should vary, got {distinct} distinct changes");
        let dab = FuzzyDab::new(9, 3);
        assert_ne!(dab.per_dab(FuzzyStream::Size), dab.per_dab(FuzzyStream::Rotation));
    }

    #[test]
    fn per_dab_values_are_roughly_uniform() {
        // Mean of U[-1, 1) is 0 and the mean of the absolute value is 0.5.
        let count = 20_000u64;
        let sum: f32 = (0..count).map(|dab| FuzzyDab::new(1234, dab).per_dab(FuzzyStream::Size)).sum();
        let mean = sum / count as f32;
        assert!(mean.abs() < 0.02, "mean {mean}");
    }

    #[test]
    fn per_stroke_value_is_constant_within_a_stroke() {
        for stream in ALL_STREAMS {
            let first = FuzzyDab::new(77, 0).per_stroke(stream);
            for dab in [1u64, 2, 500, u64::MAX] {
                assert_eq!(FuzzyDab::new(77, dab).per_stroke(stream), first);
            }
            assert!((-1.0..1.0).contains(&first));
        }
    }

    #[test]
    fn different_seeds_give_different_strokes() {
        let a = FuzzyDab::new(1, 0).per_stroke(FuzzyStream::Size);
        let b = FuzzyDab::new(2, 0).per_stroke(FuzzyStream::Size);
        assert_ne!(a, b);
    }

    #[test]
    fn zero_seed_is_still_a_valid_stream() {
        let v = FuzzyDab::new(0, 0).per_dab(FuzzyStream::Size);
        assert!(v.is_finite() && (-1.0..1.0).contains(&v));
        assert_ne!(FuzzyDab::new(0, 0).per_dab(FuzzyStream::Size), FuzzyDab::new(0, 1).per_dab(FuzzyStream::Size));
    }

    #[test]
    fn unit_draw_is_in_zero_to_one() {
        for dab in [0u64, 1, u64::MAX] {
            let u = FuzzyDab::new(5, dab).per_dab_unit(FuzzyStream::Jitter);
            assert!((0.0..1.0).contains(&u), "{u}");
        }
    }
}
