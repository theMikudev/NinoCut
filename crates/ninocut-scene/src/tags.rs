//! Deterministic semantic node tags.
//!
//! Tags are static, agent-readable labels such as `hero`, `primary`, or
//! dotted relationship labels such as `camera.primary` and
//! `audio.voiceover`. The canonical stored form is lowercase ASCII:
//! dot-separated non-empty segments containing `a-z`, `0-9`, `_`, and `-`.
//! Each tag is 1..=64 characters and a node may carry at most 32 unique tags.
//! Scene documents store canonical tags; the CLI trims surrounding whitespace
//! and lowercases input before validation.

/// Maximum number of semantic tags stored on one scene node.
pub const MAX_TAGS_PER_NODE: usize = 32;

/// Maximum length of one canonical semantic tag in characters.
pub const MAX_TAG_LENGTH: usize = 64;

/// Validates one canonical semantic node tag.
///
/// Returns a deterministic reason without the node id; callers attach the
/// node/field path (for example `tags[2]`).
pub fn validate_tag(tag: &str) -> Result<(), String> {
    if tag.is_empty() {
        return Err("tag must not be empty".to_owned());
    }
    let length = tag.chars().count();
    if length > MAX_TAG_LENGTH {
        return Err(format!(
            "tag is {length} characters long; the maximum is {MAX_TAG_LENGTH}"
        ));
    }
    if let Some(character) = tag
        .chars()
        .find(|character| !matches!(character, 'a'..='z' | '0'..='9' | '_' | '-' | '.'))
    {
        return Err(format!(
            "tag `{tag}` contains unsupported character {character:?}; use lowercase ASCII letters, digits, '_', '-', and '.' separators"
        ));
    }
    if tag.starts_with('.') || tag.ends_with('.') || tag.contains("..") {
        return Err(format!(
            "tag `{tag}` must contain non-empty dot-separated segments (no leading, trailing, or consecutive '.')"
        ));
    }
    Ok(())
}

/// Normalizes CLI tag input to the canonical stored form and validates it.
///
/// Surrounding whitespace is trimmed and ASCII letters are lowercased. The
/// resulting canonical tag is validated with [`validate_tag`]. Scene JSON and
/// schemas require already-canonical tags and do not normalize.
pub fn normalize_tag(input: &str) -> Result<String, String> {
    let normalized = input.trim().to_ascii_lowercase();
    validate_tag(&normalized)?;
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::{normalize_tag, validate_tag, MAX_TAG_LENGTH, MAX_TAGS_PER_NODE};

    #[test]
    fn valid_flat_and_dotted_relationship_tags_validate() {
        for tag in [
            "hero",
            "title",
            "primary",
            "camera.primary",
            "audio.voiceover",
            "hero-product_2",
            "a.b.c",
            "0",
            "-",
            "_",
        ] {
            validate_tag(tag).unwrap_or_else(|reason| panic!("{tag}: {reason}"));
        }
        assert_eq!(MAX_TAGS_PER_NODE, 32);
        assert_eq!(MAX_TAG_LENGTH, 64);
    }

    #[test]
    fn invalid_tags_report_deterministic_reasons() {
        assert!(validate_tag("").unwrap_err().contains("empty"));
        assert!(validate_tag("Hero").unwrap_err().contains("unsupported character"));
        assert!(validate_tag("hero product").unwrap_err().contains("unsupported character"));
        assert!(validate_tag("héro").unwrap_err().contains("unsupported character"));
        assert!(validate_tag(".hero").unwrap_err().contains("segments"));
        assert!(validate_tag("hero.").unwrap_err().contains("segments"));
        assert!(validate_tag("hero..primary").unwrap_err().contains("segments"));
        let long = "a".repeat(MAX_TAG_LENGTH + 1);
        assert!(validate_tag(&long).unwrap_err().contains("65 characters"));
        let exact = "a".repeat(MAX_TAG_LENGTH);
        validate_tag(&exact).expect("64-character tag is allowed");
    }

    #[test]
    fn cli_normalization_trims_and_lowercases_to_canonical_form() {
        assert_eq!(normalize_tag("  Hero.Product  ").unwrap(), "hero.product");
        assert_eq!(normalize_tag("Audio_Voiceover").unwrap(), "audio_voiceover");
        assert!(normalize_tag("   ").unwrap_err().contains("empty"));
        assert!(normalize_tag("hero product").is_err());
        assert!(normalize_tag("hero.").is_err());
    }
}
