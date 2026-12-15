//! Stable identifiers for tracks and clips.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::AnimError;

const MAX_ID_LEN: usize = 128;

pub(crate) fn valid_identifier(value: &str) -> Result<(), &'static str> {
    if value.is_empty() {
        return Err("must not be empty");
    }
    if value.len() > MAX_ID_LEN {
        return Err("is longer than 128 bytes");
    }
    if value.contains("..") {
        return Err("must not contain `..`");
    }
    if !value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._:-".contains(character))
    {
        return Err("may only contain ASCII letters, digits, `.`, `_`, `:`, and `-`");
    }
    Ok(())
}

fn validate_id_value(kind: &'static str, value: &str) -> Result<(), AnimError> {
    valid_identifier(value).map_err(|reason| AnimError::InvalidId {
        kind,
        value: value.to_owned(),
        reason,
    })
}

macro_rules! anim_id {
    ($name:ident, $kind:literal) => {
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, AnimError> {
                let value = value.into();
                validate_id_value($kind, &value)?;
                Ok(Self(value))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Re-check an identifier that may have arrived through serde.
            pub fn validate(&self) -> Result<(), AnimError> {
                validate_id_value($kind, &self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = AnimError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl TryFrom<String> for $name {
            type Error = AnimError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }
    };
}

anim_id!(TrackId, "track id");
anim_id!(ClipId, "clip id");

#[cfg(test)]
mod tests {
    use super::{ClipId, TrackId};

    #[test]
    fn accepts_stable_ids() {
        assert_eq!(TrackId::new("video.main").unwrap().as_str(), "video.main");
        assert_eq!(ClipId::new("clip:001").unwrap().as_str(), "clip:001");
    }

    #[test]
    fn rejects_unsafe_ids() {
        assert!(TrackId::new("").is_err());
        assert!(ClipId::new("../escape").is_err());
        assert!(ClipId::new("with space").is_err());
        assert!(ClipId::new("a".repeat(129)).is_err());
    }
}