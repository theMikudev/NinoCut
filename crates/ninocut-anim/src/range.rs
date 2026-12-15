//! Half-open rational time ranges.

use ninocut_core::Time;
use serde::{Deserialize, Serialize};

use crate::time_util::{compare, validate_non_negative};
use crate::AnimError;

/// A half-open range `[start, start + duration)` in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: Time,
    pub duration: Time,
}

impl TimeRange {
    pub fn new(start: Time, duration: Time) -> Result<Self, AnimError> {
        validate_non_negative(start, "time range start")?;
        validate_non_negative(duration, "time range duration")?;
        Ok(Self { start, duration })
    }

    pub fn end(self) -> Result<Time, AnimError> {
        self.start
            .checked_add(self.duration)
            .ok_or(AnimError::InvalidTime {
                context: "time range end",
                numerator: self.start.numerator,
                denominator: self.start.denominator,
                reason: "range end overflows",
            })
    }

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.duration.numerator == 0
    }

    pub fn contains(self, time: Time) -> Result<bool, AnimError> {
        if compare(time, self.start) == std::cmp::Ordering::Less {
            return Ok(false);
        }
        let end = self.end()?;
        Ok(compare(time, end) == std::cmp::Ordering::Less)
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::Time;

    use super::TimeRange;

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    #[test]
    fn ranges_are_half_open_and_exact() {
        let range = TimeRange::new(time(1, 2), time(1, 3)).unwrap();
        assert_eq!(range.end().unwrap(), time(5, 6));
        assert!(range.contains(time(1, 2)).unwrap());
        assert!(range.contains(time(4, 6)).unwrap());
        assert!(!range.contains(time(5, 6)).unwrap());
    }

    #[test]
    fn negative_durations_are_rejected() {
        assert!(TimeRange::new(Time::ZERO, time(-1, 2)).is_err());
    }
}
