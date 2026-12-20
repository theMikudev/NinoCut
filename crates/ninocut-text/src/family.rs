//! Font-family list parsing and weight/style suffix aliases.
//!
//! The scene/text style stores a CSS-like family string. It may name one family
//! or a comma-separated fallback list such as `"Impact, Anton, sans-serif"`.
//! When an exact family name is absent, a trailing weight word (`Black`,
//! `Bold`, `Semi Bold`, ...) is treated as a weight alias for the base family
//! and a trailing style word (`Italic`, `Oblique`) is treated as a style
//! alias.

use crate::style::{FontStyle, FontWeight};
use crate::font::GenericFamily;

/// One cleaned entry from a comma-separated font-family list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FamilyEntry {
    /// Trimmed, unquoted family name or generic keyword.
    pub label: String,
    /// Generic family when the entry is a CSS generic keyword.
    pub generic: Option<GenericFamily>,
}

/// Split a style family string into cleaned fallback entries.
///
/// Entries are trimmed, surrounding matching single or double quotes are
/// removed, and empty entries are skipped. An empty family string (or one
/// containing only separators) resolves to `sans-serif`, matching the text
/// style default.
pub(crate) fn parse_family_list(family: &str) -> Vec<FamilyEntry> {
    let mut entries = Vec::new();
    for raw in family.split(',') {
        let label = clean_entry(raw);
        if label.is_empty() {
            continue;
        }
        let generic = GenericFamily::parse(&label);
        entries.push(FamilyEntry { label, generic });
    }
    if entries.is_empty() {
        entries.push(FamilyEntry {
            label: "sans-serif".to_string(),
            generic: Some(GenericFamily::SansSerif),
        });
    }
    entries
}

fn clean_entry(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = strip_matching_quotes(trimmed);
    unquoted.trim().to_string()
}

fn strip_matching_quotes(value: &str) -> &str {
    for quote in ['"', '\u{27}'] {
        if value.len() >= 2 && value.starts_with(quote) && value.ends_with(quote) {
            return &value[1..value.len() - 1];
        }
    }
    value
}

/// Parse a trailing weight/style suffix word from a requested family name.
///
/// Returns the base family and the implied weight. Multi-word suffixes are
/// checked before single-word suffixes, and the suffix must follow whitespace
/// so a name such as `Goldfish` is never split.
pub(crate) fn parse_weight_suffix(family: &str) -> Option<(&str, FontWeight)> {
    let trimmed = family.trim();
    let lower = trimmed.to_ascii_lowercase();
    const SUFFIXES: &[(&str, FontWeight)] = &[
        ("extra light", FontWeight::EXTRA_LIGHT),
        ("ultra light", FontWeight::EXTRA_LIGHT),
        ("semi bold", FontWeight::SEMI_BOLD),
        ("demi bold", FontWeight::SEMI_BOLD),
        ("extra bold", FontWeight::EXTRA_BOLD),
        ("ultra bold", FontWeight::EXTRA_BOLD),
        ("extra black", FontWeight(950)),
        ("ultra black", FontWeight(950)),
        ("thin", FontWeight::THIN),
        ("light", FontWeight::LIGHT),
        ("normal", FontWeight::NORMAL),
        ("regular", FontWeight::NORMAL),
        ("medium", FontWeight::MEDIUM),
        ("bold", FontWeight::BOLD),
        ("black", FontWeight::BLACK),
        ("heavy", FontWeight::BLACK),
    ];
    for (suffix, weight) in SUFFIXES {
        if lower.len() <= suffix.len() || !lower.ends_with(suffix) {
            continue;
        }
        let boundary_index = lower.len() - suffix.len() - 1;
        if !lower.as_bytes()[boundary_index].is_ascii_whitespace() {
            continue;
        }
        let base = trimmed[..boundary_index].trim_end();
        if !base.is_empty() {
            return Some((base, *weight));
        }
    }
    None
}

/// Parse a trailing `Italic` or `Oblique` suffix word from a requested
/// family name, returning the base family and implied style.
pub(crate) fn parse_style_suffix(family: &str) -> Option<(&str, FontStyle)> {
    let trimmed = family.trim();
    let lower = trimmed.to_ascii_lowercase();
    const SUFFIXES: &[(&str, FontStyle)] = &[
        ("italic", FontStyle::Italic),
        ("oblique", FontStyle::Oblique),
    ];
    for (suffix, style) in SUFFIXES {
        if lower.len() <= suffix.len() || !lower.ends_with(suffix) {
            continue;
        }
        let boundary_index = lower.len() - suffix.len() - 1;
        if !lower.as_bytes()[boundary_index].is_ascii_whitespace() {
            continue;
        }
        let base = trimmed[..boundary_index].trim_end();
        if !base.is_empty() {
            return Some((base, *style));
        }
    }
    None
}

/// Parse trailing weight and style suffix words in any order.
///
/// Returns the base family plus the parsed style and weight when at least one
/// suffix word was recognized. Exact family names are checked by the caller
/// first, so a real family containing a trailing word is never split.
pub(crate) fn parse_family_suffixes(
    family: &str,
) -> Option<(String, Option<FontStyle>, Option<FontWeight>)> {
    let mut current = family.trim();
    let mut style_suffix = None;
    let mut weight_suffix = None;
    loop {
        if style_suffix.is_none() {
            if let Some((base, style)) = parse_style_suffix(current) {
                style_suffix = Some(style);
                current = base;
                continue;
            }
        }
        if weight_suffix.is_none() {
            if let Some((base, weight)) = parse_weight_suffix(current) {
                weight_suffix = Some(weight);
                current = base;
                continue;
            }
        }
        break;
    }
    if style_suffix.is_none() && weight_suffix.is_none() {
        None
    } else {
        Some((current.to_string(), style_suffix, weight_suffix))
    }
}

/// Effective weight selection: an explicit non-default style weight wins over
/// a weight-suffix alias; the default weight 400 yields to the suffix.
pub(crate) fn effective_weight(explicit: FontWeight, suffix: Option<FontWeight>) -> FontWeight {
    if explicit != FontWeight::NORMAL {
        explicit
    } else {
        suffix.unwrap_or(explicit)
    }
}

/// Effective style selection: an explicit non-default style wins over a
/// style-suffix alias; the default normal style yields to the suffix.
pub(crate) fn effective_style(explicit: FontStyle, suffix: Option<FontStyle>) -> FontStyle {
    if explicit != FontStyle::Normal {
        explicit
    } else {
        suffix.unwrap_or(explicit)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        effective_style, effective_weight, parse_family_list, parse_family_suffixes,
        parse_style_suffix, parse_weight_suffix,
    };
    use crate::font::GenericFamily;
    use crate::style::{FontStyle, FontWeight};

    #[test]
    fn family_lists_trim_unquote_skip_empty_and_default() {
        let entries = parse_family_list(" \"Impact\" , 'Anton' , , sans-serif ");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].label, "Impact");
        assert_eq!(entries[0].generic, None);
        assert_eq!(entries[1].label, "Anton");
        assert_eq!(entries[2].label, "sans-serif");
        assert_eq!(entries[2].generic, Some(GenericFamily::SansSerif));

        let empty = parse_family_list("  ,  ");
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].label, "sans-serif");
        assert_eq!(empty[0].generic, Some(GenericFamily::SansSerif));
    }

    #[test]
    fn weight_suffix_aliases_are_parsed_predictably() {
        assert_eq!(
            parse_weight_suffix("Orbitron Black"),
            Some(("Orbitron", FontWeight::BLACK))
        );
        assert_eq!(
            parse_weight_suffix("Barlow Condensed Bold"),
            Some(("Barlow Condensed", FontWeight::BOLD))
        );
        assert_eq!(
            parse_weight_suffix("Noto Sans Semi Bold"),
            Some(("Noto Sans", FontWeight::SEMI_BOLD))
        );
        assert_eq!(
            parse_weight_suffix("Family Extra Light"),
            Some(("Family", FontWeight::EXTRA_LIGHT))
        );
        assert_eq!(
            parse_weight_suffix("Family Heavy"),
            Some(("Family", FontWeight::BLACK))
        );
        assert_eq!(
            parse_weight_suffix("Family Extra Black"),
            Some(("Family", FontWeight(950)))
        );
        assert_eq!(parse_weight_suffix("Goldfish"), None);
        assert_eq!(parse_weight_suffix("Black"), None);
        assert_eq!(parse_weight_suffix("Family Bold Italic"), None);
    }

    #[test]
    fn style_and_combined_suffix_aliases_are_parsed_predictably() {
        assert_eq!(
            parse_style_suffix("Times New Roman Italic"),
            Some(("Times New Roman", FontStyle::Italic))
        );
        assert_eq!(
            parse_style_suffix("Georgia Oblique"),
            Some(("Georgia", FontStyle::Oblique))
        );
        assert_eq!(parse_style_suffix("Italic"), None);
        assert_eq!(parse_style_suffix("GoldfishItalic"), None);
        assert_eq!(
            parse_family_suffixes("Times New Roman Italic"),
            Some(("Times New Roman".to_string(), Some(FontStyle::Italic), None))
        );
        assert_eq!(
            parse_family_suffixes("Times New Roman Bold Italic"),
            Some((
                "Times New Roman".to_string(),
                Some(FontStyle::Italic),
                Some(FontWeight::BOLD)
            ))
        );
        assert_eq!(
            parse_family_suffixes("Times New Roman Italic Bold"),
            Some((
                "Times New Roman".to_string(),
                Some(FontStyle::Italic),
                Some(FontWeight::BOLD)
            ))
        );
        assert_eq!(
            parse_family_suffixes("Orbitron Black"),
            Some(("Orbitron".to_string(), None, Some(FontWeight::BLACK)))
        );
        assert_eq!(parse_family_suffixes("Goldfish"), None);
    }

    #[test]
    fn explicit_style_wins_over_suffix_unless_default() {
        assert_eq!(
            effective_style(FontStyle::Oblique, Some(FontStyle::Italic)),
            FontStyle::Oblique
        );
        assert_eq!(
            effective_style(FontStyle::Normal, Some(FontStyle::Italic)),
            FontStyle::Italic
        );
        assert_eq!(
            effective_style(FontStyle::Normal, None),
            FontStyle::Normal
        );
    }

    #[test]
    fn explicit_style_weight_wins_over_suffix_unless_default() {
        assert_eq!(
            effective_weight(FontWeight::BOLD, Some(FontWeight::BLACK)),
            FontWeight::BOLD
        );
        assert_eq!(
            effective_weight(FontWeight::NORMAL, Some(FontWeight::BLACK)),
            FontWeight::BLACK
        );
        assert_eq!(
            effective_weight(FontWeight::NORMAL, None),
            FontWeight::NORMAL
        );
    }
}
