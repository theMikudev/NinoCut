//! Token components shared by selectors and property values.
//!
//! `cssparser` provides a conforming tokenizer. This module converts its flat
//! token stream into an owned component tree so selector and value parsers do
//! not carry parser lifetimes.

use cssparser::{ParseError, Parser, Token};

/// A CSS token or nested block.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Component {
    Ident(String),
    AtKeyword(String),
    Hash(String, bool),
    String(String),
    Url(String),
    Delim(char),
    /// Numeric token: numeric value and the exact integer value when the
    /// source token is a CSS integer (no decimal point, exponent, or
    /// out-of-range value).
    Number(f32, Option<i32>),
    Percentage(f32),
    Dimension(f32, String),
    Whitespace,
    Comment,
    Colon,
    Semicolon,
    Comma,
    IncludeMatch,
    DashMatch,
    PrefixMatch,
    SuffixMatch,
    SubstringMatch,
    Function(String, Vec<Component>),
    Block(BlockKind, Vec<Component>),
    Invalid,
}

/// Delimiter of a nested block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockKind {
    Parenthesis,
    SquareBracket,
    CurlyBracket,
}

/// Maximum nested CSS functions/blocks accepted while building the component
/// tree. Kept below cssparser's 75-block guard and above the calc nesting limit
/// (64) so calc() diagnostics stay tied to calc evaluation while parser
/// recursion stays explicitly bounded.
pub(crate) const MAX_COMPONENT_NESTING: usize = 72;

/// Typed failure while parsing a CSS component list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComponentError {
    /// A function or block exceeded MAX_COMPONENT_NESTING.
    NestingTooDeep,
}

impl std::fmt::Display for ComponentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NestingTooDeep => write!(
                formatter,
                "CSS nesting exceeds {MAX_COMPONENT_NESTING} levels"
            ),
        }
    }
}

impl std::error::Error for ComponentError {}

/// Parse a CSS value or selector into components with a bounded nesting depth.
pub(crate) fn components(input: &str) -> Result<Vec<Component>, ComponentError> {
    let mut parser = Parser::new(input);
    parse_component_list(&mut parser, 0)
}

fn css_integer_literal(raw: &str) -> Option<i32> {
    let bytes = raw.as_bytes();
    let (negative, digits) = match bytes.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, bytes),
    };
    if digits.is_empty() || !digits.iter().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    let mut magnitude = 0_i64;
    for digit in digits {
        magnitude = magnitude
            .checked_mul(10)?
            .checked_add(i64::from(digit - b'0'))?;
    }
    let value = if negative { -magnitude } else { magnitude };
    i32::try_from(value).ok()
}

fn parse_component_list(
    parser: &mut Parser<'_>,
    depth: usize,
) -> Result<Vec<Component>, ComponentError> {
    let mut out = Vec::new();
    loop {
        let start = parser.position();
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        let component = match token {
            Token::Ident(value) => Component::Ident(value.to_string()),
            Token::AtKeyword(value) => Component::AtKeyword(value.to_string()),
            Token::Hash(value) => Component::Hash(value.to_string(), false),
            Token::IDHash(value) => Component::Hash(value.to_string(), true),
            Token::QuotedString(value) => Component::String(value.to_string()),
            Token::UnquotedUrl(value) => Component::Url(value.to_string()),
            Token::BadUrl(_) | Token::BadString(_) => Component::Invalid,
            Token::Delim(character) => Component::Delim(character),
            Token::Number { value, .. } => {
                // cssparser clamps out-of-range integer tokens to `i32::MAX`
                // or `i32::MIN`; recover the exact i32 value from the raw
                // token so `z-index` can reject values outside the range.
                let raw = parser.slice_from(start);
                Component::Number(value, css_integer_literal(raw))
            }
            Token::Percentage { unit_value, .. } => Component::Percentage(unit_value),
            Token::Dimension { value, unit, .. } => {
                Component::Dimension(value, unit.to_string())
            }
            Token::WhiteSpace(_) => Component::Whitespace,
            Token::Comment(_) => Component::Comment,
            Token::Colon => Component::Colon,
            Token::Semicolon => Component::Semicolon,
            Token::Comma => Component::Comma,
            Token::IncludeMatch => Component::IncludeMatch,
            Token::DashMatch => Component::DashMatch,
            Token::PrefixMatch => Component::PrefixMatch,
            Token::SuffixMatch => Component::SuffixMatch,
            Token::SubstringMatch => Component::SubstringMatch,
            Token::CDO | Token::CDC => Component::Invalid,
            Token::Function(name) => {
                let name = name.to_string();
                match parse_nested_list(parser, depth)? {
                    Some(inner) => Component::Function(name, inner),
                    None => Component::Invalid,
                }
            }
            Token::ParenthesisBlock => match parse_nested_list(parser, depth)? {
                Some(inner) => Component::Block(BlockKind::Parenthesis, inner),
                None => Component::Invalid,
            },
            Token::SquareBracketBlock => match parse_nested_list(parser, depth)? {
                Some(inner) => Component::Block(BlockKind::SquareBracket, inner),
                None => Component::Invalid,
            },
            Token::CurlyBracketBlock => match parse_nested_list(parser, depth)? {
                Some(inner) => Component::Block(BlockKind::CurlyBracket, inner),
                None => Component::Invalid,
            },
            Token::CloseParenthesis
            | Token::CloseSquareBracket
            | Token::CloseCurlyBracket => Component::Invalid,
        };
        out.push(component);
    }
    Ok(out)
}

fn parse_nested_list(
    parser: &mut Parser<'_>,
    depth: usize,
) -> Result<Option<Vec<Component>>, ComponentError> {
    if depth >= MAX_COMPONENT_NESTING {
        return Err(ComponentError::NestingTooDeep);
    }
    let mut inner_result = None;
    let parsed = parser.parse_nested_block(|inner| {
        inner_result = Some(parse_component_list(inner, depth + 1));
        Ok::<_, ParseError<()>>(())
    });
    match parsed {
        Ok(()) => match inner_result {
            Some(Ok(inner)) => Ok(Some(inner)),
            Some(Err(error)) => Err(error),
            None => Ok(None),
        },
        Err(_) => match inner_result {
            Some(Err(error)) => Err(error),
            _ => Ok(None),
        },
    }
}

/// Remove comments and collapse whitespace runs.
pub(crate) fn normalize_whitespace(components: &[Component]) -> Vec<Component> {
    let mut out = Vec::with_capacity(components.len());
    for component in components {
        match component {
            Component::Comment => {}
            Component::Whitespace => {
                if !matches!(out.last(), Some(Component::Whitespace)) {
                    out.push(Component::Whitespace);
                }
            }
            other => out.push(other.clone()),
        }
    }
    out
}

/// Trim leading and trailing whitespace components.
pub(crate) fn trim(components: &[Component]) -> &[Component] {
    let mut start = 0;
    let mut end = components.len();
    while start < end && matches!(components.get(start), Some(Component::Whitespace | Component::Comment)) {
        start += 1;
    }
    while end > start
        && matches!(
            components.get(end.saturating_sub(1)),
            Some(Component::Whitespace | Component::Comment)
        )
    {
        end -= 1;
    }
    components.get(start..end).unwrap_or(&[])
}

/// Serialize components back to normalized CSS text.
pub(crate) fn serialize(components: &[Component]) -> String {
    let mut out = String::new();
    for component in components {
        match component {
            Component::Ident(value) => out.push_str(value),
            Component::AtKeyword(value) => {
                out.push('@');
                out.push_str(value);
            }
            Component::Hash(value, _) => {
                out.push('#');
                out.push_str(value);
            }
            Component::String(value) => {
                out.push('"');
                for character in value.chars() {
                    match character {
                        '"' => out.push_str("\\\""),
                        '\\' => out.push_str("\\\\"),
                        '\n' => out.push_str("\\a "),
                        other => out.push(other),
                    }
                }
                out.push('"');
            }
            Component::Url(value) => {
                out.push_str("url(");
                out.push_str(value);
                out.push(')');
            }
            Component::Delim(character) => out.push(*character),
            Component::Number(value, exact_integer) => {
                let text = format_number(*value);
                out.push_str(&text);
                // Preserve the distinction between CSS integer literals and
                // decimal/exponent numbers across declaration normalization so
                // downstream parsers can still reject non-integer syntax.
                if exact_integer.is_none() && !text.contains('.') {
                    out.push_str(".0");
                }
            }
            Component::Percentage(fraction) => {
                out.push_str(&format_number(fraction * 100.0));
                out.push('%');
            }
            Component::Dimension(value, unit) => {
                out.push_str(&format_number(*value));
                out.push_str(unit);
            }
            Component::Whitespace => out.push(' '),
            Component::Comment => {}
            Component::Colon => out.push(':'),
            Component::Semicolon => out.push(';'),
            Component::Comma => out.push(','),
            Component::IncludeMatch => out.push_str("~="),
            Component::DashMatch => out.push_str("|="),
            Component::PrefixMatch => out.push_str("^="),
            Component::SuffixMatch => out.push_str("$="),
            Component::SubstringMatch => out.push_str("*="),
            Component::Function(name, inner) => {
                out.push_str(name);
                out.push('(');
                out.push_str(&serialize(inner));
                out.push(')');
            }
            Component::Block(kind, inner) => {
                let (open, close) = match kind {
                    BlockKind::Parenthesis => ('(', ')'),
                    BlockKind::SquareBracket => ('[', ']'),
                    BlockKind::CurlyBracket => ('{', '}'),
                };
                out.push(open);
                out.push_str(&serialize(inner));
                out.push(close);
            }
            Component::Invalid => out.push_str("/* invalid */"),
        }
    }
    out
}

/// Format an f32 without a redundant trailing `.0`.
pub(crate) fn format_number(value: f32) -> String {
    if value.fract() == 0.0 && value.abs() < 1.0e9 {
        format!("{}", value as i64)
    } else {
        let mut text = format!("{value:.6}");
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
}

/// Split components on top-level commas.
pub(crate) fn split_commas(components: &[Component]) -> Vec<Vec<Component>> {
    let mut groups = Vec::new();
    let mut current = Vec::new();
    for component in components {
        if matches!(component, Component::Comma) {
            groups.push(std::mem::take(&mut current));
        } else {
            current.push(component.clone());
        }
    }
    groups.push(current);
    groups
}

/// Split components on top-level whitespace, dropping empty groups.
pub(crate) fn split_whitespace(components: &[Component]) -> Vec<Vec<Component>> {
    let mut groups = Vec::new();
    let mut current = Vec::new();
    for component in components {
        if matches!(component, Component::Whitespace | Component::Comment) {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
        } else {
            current.push(component.clone());
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// Detect and strip a trailing `!important`.
pub(crate) fn strip_important(components: Vec<Component>) -> (Vec<Component>, bool) {
    let mut trimmed = components;
    while matches!(
        trimmed.last(),
        Some(Component::Whitespace | Component::Comment)
    ) {
        trimmed.pop();
    }
    if !matches!(trimmed.last(), Some(Component::Ident(value)) if value.eq_ignore_ascii_case("important")) {
        return (trimmed, false);
    }
    let mut cursor = trimmed.len().saturating_sub(1);
    while cursor > 0
        && matches!(
            trimmed.get(cursor.saturating_sub(1)),
            Some(Component::Whitespace | Component::Comment)
        )
    {
        cursor -= 1;
    }
    if cursor == 0 || !matches!(trimmed.get(cursor.saturating_sub(1)), Some(Component::Delim('!'))) {
        return (trimmed, false);
    }
    let mut cut = cursor.saturating_sub(1);
    while cut > 0
        && matches!(
            trimmed.get(cut.saturating_sub(1)),
            Some(Component::Whitespace | Component::Comment)
        )
    {
        cut -= 1;
    }
    trimmed.truncate(cut);
    (trimmed, true)
}

/// Parse an integer from a single component.
pub(crate) fn integer(component: &Component) -> Option<i32> {
    match component {
        Component::Number(value, _) if value.fract() == 0.0 && value.abs() <= i32::MAX as f32 => {
            Some(*value as i32)
        }
        _ => None,
    }
}

/// Parse a strict CSS integer token (rejects floats such as `1.0` and
/// out-of-range values).
pub(crate) fn strict_integer(component: &Component) -> Option<i32> {
    match component {
        Component::Number(_, Some(value)) => Some(*value),
        _ => None,
    }
}

/// Parse a finite number from a single component.
pub(crate) fn number(component: &Component) -> Option<f32> {
    match component {
        Component::Number(value, _) if value.is_finite() => Some(*value),
        _ => None,
    }
}

/// Case-insensitive identifier check.
pub(crate) fn is_ident(component: &Component, expected: &str) -> bool {
    matches!(component, Component::Ident(value) if value.eq_ignore_ascii_case(expected))
}

#[cfg(test)]
mod tests {
    use super::{
        components, serialize, split_commas, strip_important, ComponentError,
        MAX_COMPONENT_NESTING,
    };

    #[test]
    fn round_trips_components() {
        let parsed = components("rgb(10, 20, 30) 12px \"text\" #fff").unwrap();
        let text = serialize(&parsed);
        assert!(text.contains("rgb(10, 20, 30)"), "{text}");
        assert!(text.contains("12px"));
        assert!(text.contains("#fff"));
    }

    #[test]
    fn detects_important() {
        let (without, important) = strip_important(components("red !important").unwrap());
        assert!(important);
        assert_eq!(serialize(&without), "red");
    }

    #[test]
    fn splits_comma_lists() {
        let groups = split_commas(&components("a, b(1,2), c").unwrap());
        assert_eq!(groups.len(), 3);
    }

    #[test]
    fn accepts_nested_blocks_within_budget() {
        let depth = 32;
        let nested = format!("{}1px{}", "(".repeat(depth), ")".repeat(depth));
        let parsed = components(&nested).expect("within nesting budget");
        assert_eq!(parsed.len(), 1);
        assert!(serialize(&parsed).contains("1px"));
    }

    #[test]
    fn rejects_excessive_component_nesting_without_panicking() {
        let depth = MAX_COMPONENT_NESTING + 4;
        for (open, close) in [("(", ")"), ("[", "]")] {
            let nested = format!("{}1px{}", open.repeat(depth), close.repeat(depth));
            let error = components(&nested).expect_err("nesting limit");
            assert_eq!(error, ComponentError::NestingTooDeep);
            assert!(error.to_string().contains("nesting exceeds"), "{error}");
        }
        // Deeply nested curly-brace CSS blocks are rejected on the same budget.
        let blocks = format!("{}red{}", "{".repeat(depth), "}".repeat(depth));
        assert_eq!(
            components(&blocks).expect_err("curly nesting limit"),
            ComponentError::NestingTooDeep
        );
    }
}
