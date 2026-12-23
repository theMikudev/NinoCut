//! Native temporal motion blur settings for scenes.

use serde::{Deserialize, Serialize};

use crate::SceneError;

/// Default shutter angle in degrees (180 degrees = half-frame open shutter).
pub const DEFAULT_SHUTTER_ANGLE_DEGREES: f32 = 180.0;
/// Largest allowed shutter angle in degrees.
pub const MAX_SHUTTER_ANGLE_DEGREES: f32 = 360.0;
/// Default temporal subframe sample count per output frame.
pub const DEFAULT_MOTION_BLUR_SAMPLES: u32 = 8;
/// Smallest allowed temporal subframe sample count (1 bypasses extra renders).
pub const MIN_MOTION_BLUR_SAMPLES: u32 = 1;
/// Largest allowed temporal subframe sample count per output frame.
pub const MAX_MOTION_BLUR_SAMPLES: u32 = 32;

const fn default_shutter_angle_degrees() -> f32 {
    DEFAULT_SHUTTER_ANGLE_DEGREES
}

const fn default_motion_blur_samples() -> u32 {
    DEFAULT_MOTION_BLUR_SAMPLES
}

/// Optional scene-level native temporal motion blur configuration.
///
/// The scene field is omitted from JSON when absent. Motion blur is only
/// active when `enabled` is true, `shutter_angle_degrees` is greater than
/// zero, and `samples` is greater than one; all other combinations bypass
/// subframe rendering and match the existing single-frame output.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MotionBlurSettings {
    /// Whether temporal motion blur is enabled for this scene.
    #[serde(default)]
    pub enabled: bool,
    /// Shutter openness in degrees: 0..=360 (0 bypasses blur).
    #[serde(default = "default_shutter_angle_degrees")]
    pub shutter_angle_degrees: f32,
    /// Temporal subframe samples per output frame: 1..=32 (1 bypasses blur).
    #[serde(default = "default_motion_blur_samples")]
    pub samples: u32,
}

impl Default for MotionBlurSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            shutter_angle_degrees: DEFAULT_SHUTTER_ANGLE_DEGREES,
            samples: DEFAULT_MOTION_BLUR_SAMPLES,
        }
    }
}

impl MotionBlurSettings {
    /// Validate bounds and finiteness of every setting.
    pub fn validate(&self) -> Result<(), SceneError> {
        if !self.shutter_angle_degrees.is_finite()
            || !(0.0..=MAX_SHUTTER_ANGLE_DEGREES).contains(&self.shutter_angle_degrees)
        {
            return Err(SceneError::InvalidMotionBlur {
                reason: format!(
                    "shutter_angle_degrees must be finite and within 0..=360, got {}",
                    self.shutter_angle_degrees
                ),
            });
        }
        if !(MIN_MOTION_BLUR_SAMPLES..=MAX_MOTION_BLUR_SAMPLES).contains(&self.samples) {
            return Err(SceneError::InvalidMotionBlur {
                reason: format!(
                    "samples must be within {MIN_MOTION_BLUR_SAMPLES}..={MAX_MOTION_BLUR_SAMPLES}, got {}",
                    self.samples
                ),
            });
        }
        Ok(())
    }

    /// Whether rendering must accumulate temporal subframes.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.enabled && self.shutter_angle_degrees > 0.0 && self.samples > 1
    }

    /// Number of rendered subframes per output frame (1 when inactive).
    #[must_use]
    pub fn subframe_count(&self) -> u32 {
        if self.is_active() {
            self.samples
        } else {
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MotionBlurSettings, DEFAULT_MOTION_BLUR_SAMPLES, DEFAULT_SHUTTER_ANGLE_DEGREES,
        MAX_MOTION_BLUR_SAMPLES, MAX_SHUTTER_ANGLE_DEGREES, MIN_MOTION_BLUR_SAMPLES,
    };
    use crate::SceneError;

    #[test]
    fn defaults_are_disabled_180_degrees_and_eight_samples() {
        let settings = MotionBlurSettings::default();
        assert!(!settings.enabled);
        assert_eq!(settings.shutter_angle_degrees, DEFAULT_SHUTTER_ANGLE_DEGREES);
        assert_eq!(settings.samples, DEFAULT_MOTION_BLUR_SAMPLES);
        assert!(!settings.is_active());
        assert_eq!(settings.subframe_count(), 1);
        settings.validate().unwrap();
    }

    #[test]
    fn activity_requires_enabled_positive_shutter_and_multiple_samples() {
        let active = MotionBlurSettings {
            enabled: true,
            shutter_angle_degrees: 180.0,
            samples: 2,
        };
        assert!(active.is_active());
        assert_eq!(active.subframe_count(), 2);
        for inactive in [
            MotionBlurSettings { enabled: false, ..active },
            MotionBlurSettings { shutter_angle_degrees: 0.0, ..active },
            MotionBlurSettings { samples: 1, ..active },
        ] {
            inactive.validate().unwrap();
            assert!(!inactive.is_active());
            assert_eq!(inactive.subframe_count(), 1);
        }
    }

    #[test]
    fn validation_enforces_shutter_and_sample_bounds() {
        let mut settings = MotionBlurSettings::default();
        for angle in [-0.1, 360.1, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            settings.shutter_angle_degrees = angle;
            assert!(
                matches!(settings.validate(), Err(SceneError::InvalidMotionBlur { .. })),
                "angle {angle:?} must be rejected"
            );
        }
        for angle in [0.0, 180.0, 360.0] {
            settings.shutter_angle_degrees = angle;
            settings.validate().unwrap();
        }
        settings.shutter_angle_degrees = 180.0;
        for samples in [0, MAX_MOTION_BLUR_SAMPLES + 1] {
            settings.samples = samples;
            assert!(
                matches!(settings.validate(), Err(SceneError::InvalidMotionBlur { .. })),
                "samples {samples} must be rejected"
            );
        }
        for samples in [MIN_MOTION_BLUR_SAMPLES, MAX_MOTION_BLUR_SAMPLES] {
            settings.samples = samples;
            settings.validate().unwrap();
        }
        settings.samples = 0;
        assert_eq!(settings.validate().unwrap_err().code(), "invalid_motion_blur");
    }
}
