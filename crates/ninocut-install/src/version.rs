//! Semantic version parsing and precedence used by install, update, and the
//! versioned application directory layout.

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A strict `major.minor.patch` version with an optional pre-release suffix.
///
/// Build metadata is rejected: NinoCut names version directories after the
/// version string, so two versions that compare equal must also be identical
/// on disk.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<PreRelease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PreRelease {
    Numeric(u64),
    Alpha(String),
}

/// Failure returned when a version string is not `major.minor.patch[-pre]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionError {
    input: String,
    reason: &'static str,
}

impl VersionError {
    fn new(input: &str, reason: &'static str) -> Self {
        Self {
            input: input.to_owned(),
            reason,
        }
    }
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid version {:?}: {}", self.input, self.reason)
    }
}

impl std::error::Error for VersionError {}

impl Version {
    /// Parse a version string. Accepts `1.2.3` and `1.2.3-beta.1`.
    pub fn parse(input: &str) -> Result<Self, VersionError> {
        input.parse()
    }

    /// Numeric `major` component.
    #[must_use]
    pub const fn major(&self) -> u64 {
        self.major
    }

    /// Numeric `minor` component.
    #[must_use]
    pub const fn minor(&self) -> u64 {
        self.minor
    }

    /// Numeric `patch` component.
    #[must_use]
    pub const fn patch(&self) -> u64 {
        self.patch
    }

    /// Whether this is a pre-release version.
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    /// Name of the versioned application directory for this version.
    #[must_use]
    pub fn directory_name(&self) -> String {
        self.to_string()
    }
}

fn parse_number(input: &str, part: &str) -> Result<u64, VersionError> {
    if part.is_empty() {
        return Err(VersionError::new(input, "empty numeric component"));
    }
    if !part.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(VersionError::new(input, "numeric component is not a number"));
    }
    if part.len() > 1 && part.starts_with('0') {
        return Err(VersionError::new(input, "numeric component has a leading zero"));
    }
    part.parse::<u64>()
        .map_err(|_| VersionError::new(input, "numeric component overflows u64"))
}

fn parse_prerelease(input: &str, suffix: &str) -> Result<Vec<PreRelease>, VersionError> {
    let mut identifiers = Vec::new();
    for identifier in suffix.split('.') {
        if identifier.is_empty() {
            return Err(VersionError::new(input, "empty pre-release identifier"));
        }
        if !identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(VersionError::new(
                input,
                "pre-release identifiers may contain only alphanumerics and hyphens",
            ));
        }
        if identifier.bytes().all(|byte| byte.is_ascii_digit()) {
            identifiers.push(PreRelease::Numeric(parse_number(input, identifier)?));
        } else {
            identifiers.push(PreRelease::Alpha(identifier.to_owned()));
        }
    }
    Ok(identifiers)
}

impl FromStr for Version {
    type Err = VersionError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if input.trim() != input || input.is_empty() {
            return Err(VersionError::new(input, "version must not be empty or padded"));
        }
        if input.contains('+') {
            return Err(VersionError::new(
                input,
                "build metadata is not supported in installation versions",
            ));
        }
        let (core, pre) = match input.split_once('-') {
            Some((core, suffix)) => (core, Some(parse_prerelease(input, suffix)?)),
            None => (input, None),
        };
        let mut parts = core.split('.');
        let major = parse_number(input, parts.next().unwrap_or_default())?;
        let minor = parse_number(input, parts.next().unwrap_or_default())?;
        let patch = parse_number(input, parts.next().unwrap_or_default())?;
        if parts.next().is_some() {
            return Err(VersionError::new(input, "expected exactly three numeric components"));
        }
        Ok(Self {
            major,
            minor,
            patch,
            pre: pre.unwrap_or_default(),
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (index, identifier) in self.pre.iter().enumerate() {
            if index == 0 {
                f.write_str("-")?;
            } else {
                f.write_str(".")?;
            }
            match identifier {
                PreRelease::Numeric(value) => write!(f, "{value}")?,
                PreRelease::Alpha(value) => f.write_str(value)?,
            }
        }
        Ok(())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let core = (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if core != Ordering::Equal {
            return core;
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => compare_prerelease(&self.pre, &other.pre),
        }
    }
}

fn compare_prerelease(left: &[PreRelease], right: &[PreRelease]) -> Ordering {
    for (left_identifier, right_identifier) in left.iter().zip(right) {
        let ordering = match (left_identifier, right_identifier) {
            (PreRelease::Numeric(a), PreRelease::Numeric(b)) => a.cmp(b),
            (PreRelease::Numeric(_), PreRelease::Alpha(_)) => Ordering::Less,
            (PreRelease::Alpha(_), PreRelease::Numeric(_)) => Ordering::Greater,
            (PreRelease::Alpha(a), PreRelease::Alpha(b)) => a.as_bytes().cmp(b.as_bytes()),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::Version;

    fn version(input: &str) -> Version {
        input.parse().unwrap()
    }

    #[test]
    fn parses_and_displays_release_versions() {
        let parsed = version("1.2.3");
        assert_eq!(parsed.to_string(), "1.2.3");
        assert_eq!((parsed.major(), parsed.minor(), parsed.patch()), (1, 2, 3));
        assert!(!parsed.is_prerelease());
        assert_eq!(parsed.directory_name(), "1.2.3");
    }

    #[test]
    fn parses_and_displays_prerelease_versions() {
        let parsed = version("0.2.0-beta.1");
        assert_eq!(parsed.to_string(), "0.2.0-beta.1");
        assert!(parsed.is_prerelease());
    }

    #[test]
    fn rejects_malformed_versions() {
        for input in [
            "",
            " 1.2.3",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "01.2.3",
            "1.2.3+meta",
            "1.2.3-",
            "1.2.3-beta..1",
            "1.2.3-beta_1",
            "1.2.3-beta.01",
        ] {
            assert!(input.parse::<Version>().is_err(), "{input:?} should be rejected");
        }
    }

    #[test]
    fn orders_versions_by_semver_precedence() {
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "1.1.0",
            "2.0.0",
        ];
        for pair in ordered.windows(2) {
            let left = version(pair[0]);
            let right = version(pair[1]);
            assert!(left < right, "{} should sort before {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn serializes_as_a_string() {
        let parsed = version("0.1.0");
        let json = serde_json::to_string(&parsed).unwrap();
        assert_eq!(json, "\"0.1.0\"");
        let roundtrip: Version = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, parsed);
    }
}
