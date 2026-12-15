//! Exact rational-time helpers shared by the animation modules.

use std::cmp::Ordering;

use ninocut_core::{FrameRate, Time};

use crate::AnimError;

/// Compare two rational times exactly, without converting to seconds.
///
/// Denominators are expected to be positive after validation. Malformed
/// values (a zero denominator) fall back to a structural comparison so this
/// helper never divides by zero.
pub(crate) fn compare(left: Time, right: Time) -> Ordering {
    let left_denominator = i128::from(left.denominator);
    let right_denominator = i128::from(right.denominator);
    if left_denominator != 0 && right_denominator != 0 {
        let left_numerator = i128::from(left.numerator);
        let right_numerator = i128::from(right.numerator);
        let (left_numerator, left_denominator) = if left_denominator < 0 {
            (-left_numerator, -left_denominator)
        } else {
            (left_numerator, left_denominator)
        };
        let (right_numerator, right_denominator) = if right_denominator < 0 {
            (-right_numerator, -right_denominator)
        } else {
            (right_numerator, right_denominator)
        };
        return (left_numerator * right_denominator)
            .cmp(&(right_numerator * left_denominator));
    }
    left.numerator
        .cmp(&right.numerator)
        .then(left.denominator.cmp(&right.denominator))
}

pub(crate) fn subtract(left: Time, right: Time) -> Option<Time> {
    left.checked_sub(right)
}

pub(crate) fn zero_time() -> Time {
    Time::ZERO
}

pub(crate) fn validate_non_negative(
    time: Time,
    context: &'static str,
) -> Result<(), AnimError> {
    if time.denominator <= 0 {
        return Err(AnimError::InvalidTime {
            context,
            numerator: time.numerator,
            denominator: time.denominator,
            reason: "denominator must be positive",
        });
    }
    if time.numerator < 0 {
        return Err(AnimError::InvalidTime {
            context,
            numerator: time.numerator,
            denominator: time.denominator,
            reason: "time must not be negative",
        });
    }
    Ok(())
}

pub(crate) fn validate_positive(time: Time, context: &'static str) -> Result<(), AnimError> {
    validate_non_negative(time, context)?;
    if time.numerator == 0 {
        return Err(AnimError::InvalidTime {
            context,
            numerator: time.numerator,
            denominator: time.denominator,
            reason: "time must be greater than zero",
        });
    }
    Ok(())
}

pub(crate) fn validate_frame_rate(rate: FrameRate) -> Result<(), AnimError> {
    if rate.numerator == 0 || rate.denominator == 0 {
        return Err(AnimError::InvalidFrameRate {
            numerator: rate.numerator,
            denominator: rate.denominator,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;

    use ninocut_core::Time;

    use super::{compare, validate_frame_rate, validate_non_negative};
    use crate::AnimError;

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    #[test]
    fn compares_rationals_exactly() {
        assert_eq!(compare(time(1, 3), time(1, 2)), Ordering::Less);
        assert_eq!(compare(time(2, 4), time(1, 2)), Ordering::Equal);
        assert_eq!(compare(time(30000, 30000), time(1, 1)), Ordering::Equal);
        assert_eq!(compare(time(5, 1), time(10, 3)), Ordering::Greater);
    }

    #[test]
    fn rejects_negative_and_zero_denominator_times() {
        assert!(validate_non_negative(time(-1, 2), "test").is_err());
        let malformed = Time {
            numerator: 1,
            denominator: 0,
        };
        assert!(matches!(
            validate_non_negative(malformed, "test"),
            Err(AnimError::InvalidTime { .. })
        ));
    }

    #[test]
    fn rejects_zero_frame_rate_terms() {
        assert!(validate_frame_rate(ninocut_core::FrameRate {
            numerator: 0,
            denominator: 1
        })
        .is_err());
    }
}