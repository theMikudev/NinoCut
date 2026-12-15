//! Minimal hexadecimal helpers for checksums, public keys, and signatures.
//!
//! Kept in-crate so the plugin crate has no extra dependency for encoding.

/// Encodes bytes as lowercase hexadecimal.
pub(crate) fn encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(DIGITS[(byte >> 4) as usize] as char);
        encoded.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    encoded
}

/// Decodes a 32-byte value (an Ed25519 public key) from hex.
pub(crate) fn decode_public_key(value: &str) -> Option<[u8; 32]> {
    decode_fixed::<32>(value)
}

/// Decodes a 64-byte value (an Ed25519 signature) from hex.
pub(crate) fn decode_signature(value: &str) -> Option<[u8; 64]> {
    decode_fixed::<64>(value)
}

fn decode_fixed<const N: usize>(value: &str) -> Option<[u8; N]> {
    let bytes = value.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let mut decoded = [0u8; N];
    for (index, pair) in bytes.chunks_exact(2).enumerate() {
        let high = nibble(pair[0])?;
        let low = nibble(pair[1])?;
        decoded[index] = (high << 4) | low;
    }
    Some(decoded)
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Returns true when `value` is a 64-character hexadecimal string.
pub(crate) fn is_blake3_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::{decode_public_key, decode_signature, encode, is_blake3_hex};

    #[test]
    fn round_trips_bytes() {
        let bytes = [0u8, 1, 15, 16, 127, 128, 255];
        assert_eq!(encode(&bytes), "00010f107f80ff");
        assert_eq!(encode(&[]), "");
    }

    #[test]
    fn decodes_fixed_width_values_and_rejects_others() {
        let public_key = "11".repeat(32);
        assert_eq!(decode_public_key(&public_key), Some([0x11; 32]));
        assert_eq!(decode_public_key(&"11".repeat(31)), None);
        assert_eq!(decode_public_key(&"zz".repeat(32)), None);
        assert_eq!(decode_signature(&"AB".repeat(64)), Some([0xab; 64]));
    }

    #[test]
    fn validates_blake3_hex() {
        assert!(is_blake3_hex(&"a".repeat(64)));
        assert!(!is_blake3_hex(&"a".repeat(63)));
        assert!(!is_blake3_hex(&"g".repeat(64)));
    }
}