//! Linear color values and blend modes.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

/// Straight-alpha color in linear working space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Self = Self::new(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Self = Self::new(1.0, 1.0, 1.0, 1.0);

    #[must_use]
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Convert 8-bit sRGB (as found in CSS) into linear values.
    #[must_use]
    pub fn from_srgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: srgb8_to_linear(r),
            g: srgb8_to_linear(g),
            b: srgb8_to_linear(b),
            a: f32::from(a) / 255.0,
        }
    }

    /// Convert linear values back into 8-bit sRGB for a PNG or video frame.
    #[must_use]
    pub fn to_srgba8(self) -> [u8; 4] {
        [
            channel_to_u8(linear_to_srgb(self.r)),
            channel_to_u8(linear_to_srgb(self.g)),
            channel_to_u8(linear_to_srgb(self.b)),
            channel_to_u8(self.a),
        ]
    }

    #[must_use]
    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self { a: alpha, ..self }
    }

    #[must_use]
    pub fn is_transparent(self) -> bool {
        self.a <= 0.0
    }

    #[must_use]
    pub const fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

impl Default for Color {
    fn default() -> Self {
        Self::TRANSPARENT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Add,
    Overlay,
}

fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

static SRGB8_TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    let mut table = [0.0_f32; 256];
    for value in 0..=u8::MAX {
        table[usize::from(value)] = srgb_to_linear(f32::from(value) / 255.0);
    }
    table
});

fn srgb8_to_linear(value: u8) -> f32 {
    SRGB8_TO_LINEAR[usize::from(value)]
}

fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn channel_to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::{BlendMode, Color, srgb8_to_linear, srgb_to_linear};

    #[test]
    fn white_and_black_stay_at_the_ends() {
        let white = Color::from_srgba8(255, 255, 255, 255);
        assert!((white.r - 1.0).abs() < 0.0001);
        assert_eq!(white.to_srgba8(), [255, 255, 255, 255]);

        let black = Color::from_srgba8(0, 0, 0, 255);
        assert_eq!(black.to_srgba8(), [0, 0, 0, 255]);
    }

    #[test]
    fn mid_gray_round_trips_within_one_step() {
        let gray = Color::from_srgba8(128, 128, 128, 255);
        assert!((gray.r - 0.215_86).abs() < 0.001);
        let back = gray.to_srgba8();
        assert!((i16::from(back[0]) - 128i16).abs() <= 1);
        assert_eq!(back[3], 255);
    }

    #[test]
    fn srgb8_lut_matches_direct_conversion_bits() {
        for value in 0..=u8::MAX {
            let expected = srgb_to_linear(f32::from(value) / 255.0);
            assert_eq!(
                srgb8_to_linear(value).to_bits(),
                expected.to_bits(),
                "LUT mismatch for sRGB8 {value}"
            );
            let color = Color::from_srgba8(value, value, value, value);
            for (channel, actual) in [color.r, color.g, color.b].into_iter().enumerate() {
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "channel {channel} mismatch for sRGB8 {value}"
                );
            }
            assert_eq!(
                color.a.to_bits(),
                (f32::from(value) / 255.0).to_bits(),
                "alpha mismatch for sRGB8 {value}"
            );
        }
    }

    #[test]
    fn all_srgb8_values_round_trip_within_one_step() {
        for value in 0..=u8::MAX {
            let color = Color::from_srgba8(value, value, value, value);
            assert_eq!(color.r.to_bits(), color.g.to_bits());
            assert_eq!(color.g.to_bits(), color.b.to_bits());
            let round_trip = color.to_srgba8();
            for channel in 0..3 {
                assert!(
                    round_trip[channel].abs_diff(value) <= 1,
                    "channel {channel} for {value} round-tripped to {}",
                    round_trip[channel]
                );
            }
            assert_eq!(round_trip[3], value);
        }
    }

    #[test]
    fn blend_modes_are_stable_json_names() {
        assert_eq!(serde_json::to_string(&BlendMode::Add).unwrap(), "\"add\"");
        assert_eq!(BlendMode::default(), BlendMode::Normal);
    }
}