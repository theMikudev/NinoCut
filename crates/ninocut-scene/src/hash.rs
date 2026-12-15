//! BLAKE3 content hashes for scene cache keys and snapshots.

use std::fmt;

use serde::de::{Error as DeError, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A 32-byte BLAKE3 digest over the canonical scene JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    #[must_use]
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut output = String::with_capacity(64);
        for byte in self.0 {
            output.push(HEX[usize::from(byte >> 4)] as char);
            output.push(HEX[usize::from(byte & 0x0f)] as char);
        }
        output
    }

    pub fn parse_hex(value: &str) -> Result<Self, ContentHashError> {
        if value.len() != 64 {
            return Err(ContentHashError::new(
                "content hash must contain exactly 64 hexadecimal characters",
            ));
        }
        let bytes = value.as_bytes();
        let mut digest = [0_u8; 32];
        for (index, slot) in digest.iter_mut().enumerate() {
            let high = hex_nibble(bytes[index * 2]).ok_or_else(|| {
                ContentHashError::new("content hash contains a non-hexadecimal character")
            })?;
            let low = hex_nibble(bytes[index * 2 + 1]).ok_or_else(|| {
                ContentHashError::new("content hash contains a non-hexadecimal character")
            })?;
            *slot = (high << 4) | low;
        }
        Ok(Self(digest))
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

impl Serialize for ContentHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ContentHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct HashVisitor;

        impl Visitor<'_> for HashVisitor {
            type Value = ContentHash;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a 64-character hexadecimal BLAKE3 digest")
            }

            fn visit_str<E: DeError>(self, value: &str) -> Result<Self::Value, E> {
                ContentHash::parse_hex(value).map_err(E::custom)
            }
        }

        deserializer.deserialize_str(HashVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentHashError {
    message: String,
}

impl ContentHashError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ContentHashError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ContentHashError {}

#[cfg(test)]
mod tests {
    use super::ContentHash;

    #[test]
    fn hashes_are_deterministic_and_hex_round_trip() {
        let first = ContentHash::of(b"ninocut");
        let second = ContentHash::of(b"ninocut");
        assert_eq!(first, second);
        assert_eq!(first.to_hex().len(), 64);
        assert_eq!(ContentHash::parse_hex(&first.to_hex()).unwrap(), first);
        assert_ne!(first, ContentHash::of(b"ninoCut"));
    }

    #[test]
    fn malformed_hex_is_rejected() {
        assert!(ContentHash::parse_hex("abc").is_err());
        assert!(ContentHash::parse_hex(&"z".repeat(64)).is_err());
    }

    #[test]
    fn serde_uses_a_hex_string() {
        let hash = ContentHash::of(b"scene");
        let json = serde_json::to_string(&hash).unwrap();
        assert_eq!(json, format!("\"{}\"", hash.to_hex()));
        let back: ContentHash = serde_json::from_str(&json).unwrap();
        assert_eq!(back, hash);
    }
}