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

fn gcd_u128(mut left: u128, mut right: u128) -> u128 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left.max(1)
}

fn rational_to_time(numerator: i128, denominator: i128) -> Option<Time> {
    if denominator == 0 {
        return None;
    }
    let (numerator, denominator) = if denominator < 0 {
        (numerator.checked_neg()?, -denominator)
    } else {
        (numerator, denominator)
    };
    if numerator == 0 {
        return Some(Time::ZERO);
    }
    let divisor = i128::try_from(gcd_u128(
        numerator.unsigned_abs(),
        denominator.unsigned_abs(),
    ))
    .ok()?;
    let reduced_numerator = numerator.checked_div(divisor)?;
    let reduced_denominator = denominator.checked_div(divisor)?;
    let numerator = i64::try_from(reduced_numerator).ok()?;
    let denominator = i64::try_from(reduced_denominator).ok()?;
    Time::new(numerator, denominator).ok()
}

/// Split a non-negative time into a whole number of `span` lengths and an
/// exact rational remainder in `[0, span)`.
pub(crate) fn split_by_span(time: Time, span: Time) -> Option<(i128, Time)> {
    if time.denominator <= 0
        || span.denominator <= 0
        || span.numerator <= 0
        || time.numerator < 0
    {
        return None;
    }
    let time_numerator = i128::from(time.numerator);
    let time_denominator = i128::from(time.denominator);
    let span_numerator = i128::from(span.numerator);
    let span_denominator = i128::from(span.denominator);
    let numerator = time_numerator.checked_mul(span_denominator)?;
    let denominator = time_denominator.checked_mul(span_numerator)?;
    if denominator <= 0 {
        return None;
    }
    let quotient = numerator / denominator;
    let remainder_numerator = numerator % denominator;
    let remainder_denominator = time_denominator.checked_mul(span_denominator)?;
    let remainder = rational_to_time(remainder_numerator, remainder_denominator)?;
    Some((quotient, remainder))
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

    use super::{compare, split_by_span, validate_frame_rate, validate_non_negative};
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
    fn splits_time_by_exact_span() {
        let span = time(2, 3);
        let (cycles, remainder) = split_by_span(time(5, 3), span).unwrap();
        assert_eq!(cycles, 2);
        assert_eq!(remainder, time(1, 3));
        let (cycles, remainder) = split_by_span(time(4, 3), span).unwrap();
        assert_eq!(cycles, 2);
        assert_eq!(remainder, Time::ZERO);
        assert!(split_by_span(time(-1, 2), span).is_none());
        assert!(split_by_span(time(1, 2), Time::ZERO).is_none());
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