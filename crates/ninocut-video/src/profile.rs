//! Export profiles and validation.

use ninocut_core::FrameRate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportProfile {
    pub width: u32,
    pub height: u32,
    pub frame_rate: FrameRate,
    pub codec: String,
    pub crf: u32,
    pub preset: String,
    pub pixel_format: String,
}

impl ExportProfile {
    #[must_use]
    pub fn new(width: u32, height: u32, frame_rate: FrameRate) -> Self {
        Self {
            width,
            height,
            frame_rate,
            codec: "libx264".to_string(),
            crf: 18,
            preset: "medium".to_string(),
            pixel_format: "yuv420p".to_string(),
        }
    }

    pub fn validate(&self) -> Result<(), crate::VideoError> {
        if self.width == 0 || self.height == 0 {
            return Err(crate::VideoError::invalid(
                "export width and height must be positive",
            ));
        }
        if self.frame_rate.numerator == 0 || self.frame_rate.denominator == 0 {
            return Err(crate::VideoError::invalid("frame rate must be positive"));
        }
        if self.codec.trim().is_empty() {
            return Err(crate::VideoError::invalid("codec must not be empty"));
        }
        if self.pixel_format.trim().is_empty() {
            return Err(crate::VideoError::invalid(
                "pixel format must not be empty",
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn with_alpha(mut self) -> Self {
        self.codec = "prores_ks".to_string();
        self.pixel_format = "yuva444p10le".to_string();
        self
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::FrameRate;

    use super::ExportProfile;

    #[test]
    fn default_profile_is_valid() {
        let profile = ExportProfile::new(1920, 1080, FrameRate::new(30, 1).unwrap());
        assert!(profile.validate().is_ok());
        assert_eq!(profile.codec, "libx264");
    }

    #[test]
    fn rejects_invalid_profiles() {
        let mut profile = ExportProfile::new(0, 1080, FrameRate::new(30, 1).unwrap());
        assert!(profile.validate().is_err());
        profile.width = 1920;
        profile.codec.clear();
        assert!(profile.validate().is_err());
    }
}