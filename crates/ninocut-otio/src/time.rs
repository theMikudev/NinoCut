//! Rational time and time ranges with exact frame conversion helpers.

use std::fmt;

use ninocut_core::{FrameRate, Time};
use serde::{Deserialize, Serialize};

use crate::error::OtioError;
use crate::schema::{expect_kind, SchemaKind, SchemaTag};

/// OTIO rational time: `value` units at `rate` units per second.
///
/// The wire format keeps OTIO's floating-point `value` and `rate` fields, but
/// every conversion into NinoCut time goes through exact decimal fractions so
/// no frame index accumulates floating-point drift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RationalTime {
    /// Number of time units.
    pub value: f64,
    /// Units per second, always finite and positive.
    pub rate: f64,
}

impl RationalTime {
    /// Construct a validated rational time.
    pub fn new(value: f64, rate: f64) -> Result<Self, OtioError> {
        if !value.is_finite() {
            return Err(OtioError::time("RationalTime.value", "value must be finite"));
        }
        if !rate.is_finite() || rate <= 0.0 {
            return Err(OtioError::time(
                "RationalTime.rate",
                "rate must be finite and positive",
            ));
        }
        Ok(Self { value, rate })
    }

    /// Zero time at `rate`.
    pub fn zero(rate: f64) -> Result<Self, OtioError> {
        Self::new(0.0, rate)
    }

    /// Exact frame count at `rate`.
    #[must_use]
    pub fn from_frames(frames: i64, rate: FrameRate) -> Self {
        Self {
            value: frames as f64,
            rate: rate.fps(),
        }
    }

    /// Time in seconds as an exact NinoCut rational value.
    pub fn seconds(self) -> Result<Time, OtioError> {
        let (value_numerator, value_denominator) = fraction_from_f64(self.value, "RationalTime.value")?;
        let (rate_numerator, rate_denominator) = fraction_from_f64(self.rate, "RationalTime.rate")?;
        let numerator = i128::from(value_numerator) * i128::from(rate_denominator);
        let denominator = i128::from(value_denominator) * i128::from(rate_numerator);
        let (numerator, denominator) = reduce(numerator, denominator, "RationalTime")?;
        Time::new(numerator, denominator)
            .map_err(|error| OtioError::time("RationalTime", error.to_string()))
    }

    /// Same time expressed at a different rate.
    pub fn rescaled(self, rate: f64) -> Result<Self, OtioError> {
        let value = self.value * rate / self.rate;
        Self::new(value, rate)
    }

    /// Frame index at `rate`, rounding to the nearest frame.
    pub fn frame_index_round(self, rate: FrameRate) -> Result<i64, OtioError> {
        let (numerator, denominator) = self.frame_fraction(rate)?;
        round_div(numerator, denominator, "RationalTime.frame")
    }

    /// Frame index at `rate`, flooring toward negative infinity.
    pub fn frame_index_floor(self, rate: FrameRate) -> Result<i64, OtioError> {
        let (numerator, denominator) = self.frame_fraction(rate)?;
        let quotient = numerator / denominator;
        let remainder = numerator % denominator;
        let value = if remainder < 0 { quotient - 1 } else { quotient };
        i64::try_from(value).map_err(|_| OtioError::time("RationalTime.frame", "frame index overflows i64"))
    }

    fn frame_fraction(self, rate: FrameRate) -> Result<(i128, i128), OtioError> {
        let (value_numerator, value_denominator) = fraction_from_f64(self.value, "RationalTime.value")?;
        let (rate_numerator, rate_denominator) = fraction_from_f64(self.rate, "RationalTime.rate")?;
        let numerator = i128::from(value_numerator)
            .checked_mul(i128::from(rate_denominator))
            .and_then(|value| value.checked_mul(i128::from(rate.numerator)))
            .ok_or_else(|| OtioError::time("RationalTime.frame", "frame calculation overflows"))?;
        let denominator = i128::from(value_denominator)
            .checked_mul(i128::from(rate_numerator))
            .and_then(|value| value.checked_mul(i128::from(rate.denominator)))
            .ok_or_else(|| OtioError::time("RationalTime.frame", "frame calculation overflows"))?;
        if denominator == 0 {
            return Err(OtioError::time("RationalTime.frame", "zero denominator"));
        }
        Ok((numerator, denominator))
    }

    /// Add two times, expressing the sum at `self.rate`.
    pub fn checked_add(self, other: Self) -> Result<Self, OtioError> {
        if self.rate == other.rate {
            return Self::new(self.value + other.value, self.rate);
        }
        let other_value = other.value * self.rate / other.rate;
        Self::new(self.value + other_value, self.rate)
    }

    /// True when both times denote the same instant within a rate-normalized
    /// exact comparison.
    pub fn is_equivalent(self, other: Self) -> bool {
        match (self.seconds(), other.seconds()) {
            (Ok(left), Ok(right)) => left == right,
            _ => false,
        }
    }
}

impl fmt::Display for RationalTime {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.value, self.rate)
    }
}

impl Serialize for RationalTime {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        struct Wire {
            #[serde(rename = "OTIO_SCHEMA")]
            schema: SchemaTag,
            value: f64,
            rate: f64,
        }
        Wire {
            schema: SchemaTag::new(SchemaKind::RationalTime),
            value: self.value,
            rate: self.rate,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RationalTime {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(rename = "OTIO_SCHEMA")]
            schema: SchemaTag,
            value: f64,
            rate: f64,
        }
        let wire = Wire::deserialize(deserializer)?;
        expect_kind(wire.schema, SchemaKind::RationalTime, "RationalTime")
            .map_err(serde::de::Error::custom)?;
        Self::new(wire.value, wire.rate).map_err(serde::de::Error::custom)
    }
}

/// OTIO time range with a validated non-negative duration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeRange {
    /// Range start.
    pub start_time: RationalTime,
    /// Range duration.
    pub duration: RationalTime,
}

impl TimeRange {
    /// Construct a range. Durations must not be negative.
    pub fn new(start_time: RationalTime, duration: RationalTime) -> Result<Self, OtioError> {
        if duration.value < 0.0 {
            return Err(OtioError::value(
                "TimeRange.duration",
                "duration must not be negative",
            ));
        }
        Ok(Self {
            start_time,
            duration,
        })
    }

    /// End instant of the range.
    pub fn end_time(self) -> Result<RationalTime, OtioError> {
        self.start_time.checked_add(self.duration)
    }

    /// Duration in exact seconds.
    pub fn duration_seconds(self) -> Result<Time, OtioError> {
        self.duration.seconds()
    }
}

impl Serialize for TimeRange {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        struct Wire {
            #[serde(rename = "OTIO_SCHEMA")]
            schema: SchemaTag,
            start_time: RationalTime,
            duration: RationalTime,
        }
        Wire {
            schema: SchemaTag::new(SchemaKind::TimeRange),
            start_time: self.start_time,
            duration: self.duration,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for TimeRange {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(rename = "OTIO_SCHEMA")]
            schema: SchemaTag,
            start_time: RationalTime,
            duration: RationalTime,
        }
        let wire = Wire::deserialize(deserializer)?;
        expect_kind(wire.schema, SchemaKind::TimeRange, "TimeRange")
            .map_err(serde::de::Error::custom)?;
        Self::new(wire.start_time, wire.duration).map_err(serde::de::Error::custom)
    }
}

fn gcd_i128(mut left: i128, mut right: i128) -> i128 {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left.abs().max(1)
}

fn reduce(numerator: i128, denominator: i128, path: &str) -> Result<(i64, i64), OtioError> {
    if denominator == 0 {
        return Err(OtioError::time(path, "zero denominator"));
    }
    let sign = if denominator < 0 { -1 } else { 1 };
    let numerator = numerator * sign;
    let denominator = denominator * sign;
    let divisor = gcd_i128(numerator, denominator);
    let numerator = numerator / divisor;
    let denominator = denominator / divisor;
    let numerator = i64::try_from(numerator)
        .map_err(|_| OtioError::time(path, "numerator overflows i64"))?;
    let denominator = i64::try_from(denominator)
        .map_err(|_| OtioError::time(path, "denominator overflows i64"))?;
    Ok((numerator, denominator))
}

fn round_div(numerator: i128, denominator: i128, path: &str) -> Result<i64, OtioError> {
    if denominator == 0 {
        return Err(OtioError::time(path, "zero denominator"));
    }
    let negative = (numerator < 0) ^ (denominator < 0);
    let numerator = numerator.abs();
    let denominator = denominator.abs();
    let quotient = (numerator + denominator / 2) / denominator;
    let quotient = if negative { -quotient } else { quotient };
    i64::try_from(quotient).map_err(|_| OtioError::time(path, "frame index overflows i64"))
}

/// Convert a finite `f64` into an exact decimal fraction.
///
/// OTIO writes times as decimal numbers, so the shortest decimal form of a
/// finite value is the intended rational value. Values with more than 18
/// fractional digits are rejected instead of being silently rounded.
pub(crate) fn fraction_from_f64(value: f64, path: &str) -> Result<(i64, i64), OtioError> {
    if !value.is_finite() {
        return Err(OtioError::time(path, "value must be finite"));
    }
    if value == 0.0 {
        return Ok((0, 1));
    }
    let negative = value.is_sign_negative();
    let text = format!("{}", value.abs());
    let (integer, fraction) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > 18 {
        return Err(OtioError::time(
            path,
            "value has more than 18 fractional decimal digits",
        ));
    }
    let digits = format!("{integer}{fraction}");
    let numerator = digits
        .parse::<i128>()
        .map_err(|_| OtioError::time(path, "value is out of rational range"))?;
    let denominator = 10i128
        .checked_pow(u32::try_from(fraction.len()).unwrap_or(0))
        .ok_or_else(|| OtioError::time(path, "value is out of rational range"))?;
    let numerator = if negative { -numerator } else { numerator };
    reduce(numerator, denominator, path)
}

#[cfg(test)]
mod tests {
    use super::{fraction_from_f64, RationalTime, TimeRange};
    use ninocut_core::{FrameRate, Time};

    fn rate(numerator: u32, denominator: u32) -> FrameRate {
        FrameRate::new(numerator, denominator).unwrap()
    }

    #[test]
    fn rational_times_validate_rates() {
        assert!(RationalTime::new(1.0, 24.0).is_ok());
        assert!(RationalTime::new(f64::NAN, 24.0).is_err());
        assert!(RationalTime::new(1.0, 0.0).is_err());
        assert!(RationalTime::new(1.0, f64::INFINITY).is_err());
        assert!(TimeRange::new(
            RationalTime::new(0.0, 24.0).unwrap(),
            RationalTime::new(-1.0, 24.0).unwrap()
        )
        .is_err());
    }

    #[test]
    fn decimal_values_convert_to_exact_seconds() {
        let time = RationalTime::new(1.5, 24.0).unwrap();
        assert_eq!(time.seconds().unwrap(), Time::new(1, 16).unwrap());
        let ntsc = RationalTime::new(1.0, 29.970_029_970_029_97).unwrap();
        let seconds = ntsc.seconds().unwrap().as_seconds();
        assert!(seconds > 0.033_36 && seconds < 0.033_37);
    }

    #[test]
    fn frame_conversions_are_exact_at_integer_rates() {
        let time = RationalTime::new(48.0, 24.0).unwrap();
        assert_eq!(time.frame_index_round(rate(24, 1)).unwrap(), 48);
        assert_eq!(time.frame_index_floor(rate(24, 1)).unwrap(), 48);
        let partial = RationalTime::new(1.5, 1.0).unwrap();
        assert_eq!(partial.frame_index_round(rate(1, 1)).unwrap(), 2);
        assert_eq!(partial.frame_index_floor(rate(1, 1)).unwrap(), 1);
    }

    #[test]
    fn frame_helpers_use_the_requested_rate() {
        let clips = RationalTime::from_frames(90, rate(30, 1));
        assert_eq!(clips.frame_index_round(rate(30, 1)).unwrap(), 90);
        assert_eq!(clips.frame_index_round(rate(60, 1)).unwrap(), 180);
        let half = clips.rescaled(15.0).unwrap();
        assert_eq!(half.frame_index_round(rate(15, 1)).unwrap(), 45);
    }

    #[test]
    fn addition_keeps_rational_values() {
        let start = RationalTime::new(10.0, 24.0).unwrap();
        let duration = RationalTime::new(14.0, 24.0).unwrap();
        assert_eq!(start.checked_add(duration).unwrap(), RationalTime::new(24.0, 24.0).unwrap());
        let other_rate = RationalTime::new(1.0, 48.0).unwrap();
        let sum = start.checked_add(other_rate).unwrap();
        assert_eq!(sum.value, 10.5);
    }

    #[test]
    fn decimal_fractions_reduce() {
        assert_eq!(fraction_from_f64(1.5, "test").unwrap(), (3, 2));
        assert_eq!(fraction_from_f64(-0.25, "test").unwrap(), (-1, 4));
        assert_eq!(fraction_from_f64(29.97, "test").unwrap(), (2997, 100));
    }

    #[test]
    fn rational_times_round_trip_through_json() {
        let time = RationalTime::new(12.0, 24.0).unwrap();
        let json = serde_json::to_string(&time).unwrap();
        assert!(json.contains("\"OTIO_SCHEMA\":\"RationalTime.1\""));
        assert_eq!(serde_json::from_str::<RationalTime>(&json).unwrap(), time);
        let range = TimeRange::new(time, RationalTime::new(6.0, 24.0).unwrap()).unwrap();
        let json = serde_json::to_string(&range).unwrap();
        assert_eq!(serde_json::from_str::<TimeRange>(&json).unwrap(), range);
        assert_eq!(range.end_time().unwrap().value, 18.0);
    }
}