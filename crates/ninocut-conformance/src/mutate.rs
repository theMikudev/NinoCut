//! Deterministic, bounded byte mutations for importer fuzz tests.
//!
//! This is deliberately small: a splitmix64 generator and five mutation
//! operators. It is not a coverage-guided fuzzer and makes no claim beyond
//! "malformed inputs do not panic"; the seed and iteration count fully
//! determine every produced input.

/// Number of random mutations each importer fuzz test performs.
pub const FUZZ_MUTATIONS: usize = 500;

/// Splitmix64 generator. Deterministic for a given seed on every target.
#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    /// Create a generator. The seed is mixed before the first output so small
    /// seeds still spread out.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// Next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    /// Uniform-ish index below `upper`; returns `0` for an empty range.
    pub fn below(&mut self, upper: usize) -> usize {
        if upper == 0 {
            return 0;
        }
        let range = u64::try_from(upper).unwrap_or(u64::MAX);
        usize::try_from(self.next_u64() % range).unwrap_or(0)
    }

    /// Random byte.
    pub fn next_u8(&mut self) -> u8 {
        (self.next_u64() & 0xff) as u8
    }
}

/// ASCII bytes likely to stress parsers when substituted into JSON, markup, or
/// CSS. Includes delimiters, quotes, digits, and a few whitespace bytes.
const ASCII_MUTATION_BYTES: &[u8] = b"{}[]\":,;-+0123456789.eE/\\<>!=&%#@ \t\n\rabcxyz_";

fn table_byte(rng: &mut DeterministicRng) -> u8 {
    let index = rng.below(ASCII_MUTATION_BYTES.len());
    ASCII_MUTATION_BYTES[index]
}

/// Apply one seeded mutation to arbitrary bytes (binary-safe).
///
/// Operators are bit flip, byte replacement, truncation, insertion, and
/// deletion. Empty seeds produce a single replacement byte.
#[must_use]
pub fn mutate_bytes(seed: &[u8], rng: &mut DeterministicRng) -> Vec<u8> {
    let mut bytes = seed.to_vec();
    if bytes.is_empty() {
        bytes.push(table_byte(rng));
        return bytes;
    }

    match rng.below(5) {
        0 => {
            let index = rng.below(bytes.len());
            bytes[index] ^= 1 << rng.below(8);
        }
        1 => {
            let index = rng.below(bytes.len());
            bytes[index] = rng.next_u8();
        }
        2 => {
            let length = rng.below(bytes.len());
            bytes.truncate(length);
        }
        3 => {
            let index = rng.below(bytes.len() + 1);
            bytes.insert(index, table_byte(rng));
        }
        _ => {
            let index = rng.below(bytes.len());
            let _ = bytes.remove(index);
        }
    }
    bytes
}

/// Apply one seeded ASCII mutation to text.
///
/// The seed is expected to be ASCII (all conformance seeds are). The result is
/// converted lossily so a non-ASCII seed can never panic; callers that need
/// exact UTF-8 should keep seeds ASCII.
#[must_use]
pub fn mutate_ascii(seed: &str, rng: &mut DeterministicRng) -> String {
    let mut bytes = seed.as_bytes().to_vec();
    if bytes.is_empty() {
        bytes.push(b'{');
    } else {
        match rng.below(5) {
            0 => {
                let index = rng.below(bytes.len());
                bytes[index] ^= 1 << rng.below(7);
            }
            1 => {
                let index = rng.below(bytes.len());
                bytes[index] = table_byte(rng);
            }
            2 => {
                let length = rng.below(bytes.len());
                bytes.truncate(length);
            }
            3 => {
                let index = rng.below(bytes.len() + 1);
                bytes.insert(index, table_byte(rng));
            }
            _ => {
                let index = rng.below(bytes.len());
                let _ = bytes.remove(index);
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}