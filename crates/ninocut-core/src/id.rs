//! Stable identifiers for scene objects and assets.
//!
//! IDs are strings with a deliberately small character set so they are safe in
//! JSON, Markdown, command lines, file names for checkpoint metadata, and HTML
//! attributes. They are never derived from pointer values or hash-map order.

use std::fmt;

use serde::{Deserialize, Serialize};

const MAX_ID_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdError {
    message: String,
}

impl IdError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for IdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for IdError {}

fn validate(kind: &str, value: &str) -> Result<(), IdError> {
    if value.is_empty() {
        return Err(IdError::new(format!("{kind} must not be empty")));
    }
    if value.len() > MAX_ID_LEN {
        return Err(IdError::new(format!(
            "{kind} is longer than {MAX_ID_LEN} bytes"
        )));
    }
    if value.contains("..") {
        return Err(IdError::new(format!("{kind} must not contain `..`")));
    }
    if !value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._:-".contains(character))
    {
        return Err(IdError::new(format!(
            "{kind} may only contain ASCII letters, digits, `.`, `_`, `:`, and `-`"
        )));
    }
    Ok(())
}

macro_rules! string_id {
    ($name:ident, $kind:literal) => {
        #[derive(
            Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
                let value = value.into();
                validate($kind, &value)?;
                Ok(Self(value))
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = IdError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }
    };
}

string_id!(NodeId, "node id");
string_id!(AssetId, "asset id");
string_id!(PrecompId, "precomp id");

#[cfg(test)]
mod tests {
    use super::{AssetId, NodeId};

    #[test]
    fn accepts_safe_ids() {
        assert_eq!(NodeId::new("hero-title").unwrap().as_str(), "hero-title");
        assert_eq!(NodeId::new("dom:0.2").unwrap().as_str(), "dom:0.2");
        assert!(AssetId::new("video_01").is_ok());
    }

    #[test]
    fn rejects_unsafe_ids() {
        assert!(NodeId::new("").is_err());
        assert!(NodeId::new("../escape").is_err());
        assert!(NodeId::new("with space").is_err());
        assert!(NodeId::new("a".repeat(129)).is_err());
    }

    #[test]
    fn round_trips_through_json() {
        let id = NodeId::new("node.1").unwrap();
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, "\"node.1\"");
        let back: NodeId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, id);
    }
}