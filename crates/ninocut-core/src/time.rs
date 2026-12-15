//! Rational frame rates and times.
//!
//! NinoCut never accumulates floating-point time in the render path. Frame
//! indices are integers and durations are exact rational values in seconds.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A concrete frame index. Frame zero is the first frame.
pub type FrameIndex = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeError {
    message: String,
}

impl TimeError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for TimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for TimeError {}

fn gcd(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

/// Exact frame rate, for example `30000/1001` for 29.97 fps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    pub fn new(numerator: u32, denominator: u32) -> Result<Self, TimeError> {
        if numerator == 0 {
            return Err(TimeError::new("frame rate numerator must be positive"));
        }
        if denominator == 0 {
            return Err(TimeError::new("frame rate denominator must be positive"));
        }
        let divisor = gcd(u64::from(numerator), u64::from(denominator));
        let divisor = u32::try_from(divisor).map_err(|_| TimeError::new("invalid frame rate"))?;
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    #[must_use]
    pub fn fps(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// Duration of `frames` frames at this rate.
    #[must_use]
    pub fn duration_for_frames(self, frames: FrameIndex) -> Time {
        let numerator = i64::try_from(frames)
            .unwrap_or(i64::MAX)
            .saturating_mul(i64::from(self.denominator));
        Time::new(numerator, i64::from(self.numerator)).unwrap_or(Time::ZERO)
    }

    /// Number of whole frames that fit in `duration`.
    #[must_use]
    pub fn frames_in(self, duration: Time) -> FrameIndex {
        if duration.numerator <= 0 {
            return 0;
        }
        let scaled = i128::from(duration.numerator)
            .saturating_mul(i128::from(self.numerator));
        let divisor = i128::from(duration.denominator)
            .saturating_mul(i128::from(self.denominator));
        if divisor == 0 {
            return 0;
        }
        let frames = scaled / divisor;
        FrameIndex::try_from(frames.max(0)).unwrap_or(FrameIndex::MAX)
    }
}

/// Exact time in seconds, stored as `numerator / denominator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Time {
    pub numerator: i64,
    pub denominator: i64,
}

impl Time {
    pub const ZERO: Self = Self {
        numerator: 0,
        denominator: 1,
    };

    pub fn new(numerator: i64, denominator: i64) -> Result<Self, TimeError> {
        if denominator == 0 {
            return Err(TimeError::new("time denominator must not be zero"));
        }
        let sign = if denominator < 0 { -1 } else { 1 };
        let numerator = numerator.saturating_mul(sign);
        let denominator = denominator.saturating_mul(sign);
        let divisor = i64::try_from(gcd(
            u64::try_from(numerator.unsigned_abs()).map_err(|_| TimeError::new("time out of range"))?,
            u64::try_from(denominator.unsigned_abs()).map_err(|_| TimeError::new("time out of range"))?,
        ))
        .map_err(|_| TimeError::new("time out of range"))?
        .max(1);
        Ok(Self {
            numerator: numerator / divisor,
            denominator: denominator / divisor,
        })
    }

    #[must_use]
    pub fn from_frames(frame: FrameIndex, rate: FrameRate) -> Self {
        let numerator = i64::try_from(frame)
            .unwrap_or(i64::MAX)
            .saturating_mul(i64::from(rate.denominator));
        Self::new(numerator, i64::from(rate.numerator)).unwrap_or(Self::ZERO)
    }

    #[must_use]
    pub fn as_seconds(self) -> f64 {
        self.numerator as f64 / self.denominator as f64
    }

    /// Floor frame index at `rate`.
    #[must_use]
    pub fn frame_at(self, rate: FrameRate) -> i64 {
        let numerator = i128::from(self.numerator)
            .saturating_mul(i128::from(rate.numerator));
        let denominator = i128::from(self.denominator)
            .saturating_mul(i128::from(rate.denominator));
        if denominator == 0 {
            return 0;
        }
        i64::try_from(numerator / denominator).unwrap_or(0)
    }

    #[must_use]
    pub fn checked_add(self, other: Self) -> Option<Self> {
        let numerator = self
            .numerator
            .checked_mul(other.denominator)?
            .checked_add(other.numerator.checked_mul(self.denominator)?)?;
        let denominator = self.denominator.checked_mul(other.denominator)?;
        Self::new(numerator, denominator).ok()
    }

    #[must_use]
    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.checked_add(Self {
            numerator: other.numerator.checked_neg()?,
            denominator: other.denominator,
        })
    }
}

impl fmt::Display for Time {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.numerator, self.denominator)
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameRate, Time};

    #[test]
    fn frame_rates_reduce_and_validate() {
        let rate = FrameRate::new(60, 2).unwrap();
        assert_eq!(rate, FrameRate { numerator: 30, denominator: 1 });
        assert!(FrameRate::new(0, 1).is_err());
        assert!(FrameRate::new(1, 0).is_err());
    }

    #[test]
    fn ntsc_time_is_exact() {
        let rate = FrameRate::new(30000, 1001).unwrap();
        let time = Time::from_frames(30000, rate);
        assert_eq!(time, Time { numerator: 1001, denominator: 1 });
        assert_eq!(time.frame_at(rate), 30000);
    }

    #[test]
    fn times_normalize_sign_and_fraction() {
        assert_eq!(Time::new(1, -2).unwrap(), Time { numerator: -1, denominator: 2 });
        assert_eq!(Time::new(4, 8).unwrap(), Time { numerator: 1, denominator: 2 });
        assert!(Time::new(1, 0).is_err());
    }

    #[test]
    fn frame_count_floors() {
        let rate = FrameRate::new(30, 1).unwrap();
        assert_eq!(rate.frames_in(Time::new(10, 1).unwrap()), 300);
        assert_eq!(rate.frames_in(Time::new(1001, 30000).unwrap()), 1);
    }

    #[test]
    fn checked_arithmetic_stays_rational() {
        let one_third = Time::new(1, 3).unwrap();
        let one_sixth = Time::new(1, 6).unwrap();
        assert_eq!(one_third.checked_add(one_sixth).unwrap(), Time { numerator: 1, denominator: 2 });
        assert_eq!(one_third.checked_sub(one_sixth).unwrap(), Time { numerator: 1, denominator: 6 });
    }
}