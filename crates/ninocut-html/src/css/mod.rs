//! CSS parsing: stylesheets, rules, declarations, selectors, keyframes.

pub(crate) mod syntax;
pub(crate) mod calc;
pub(crate) mod cascade;
pub mod selector;
pub mod values;

use cssparser::{Delimiter, ParseError, Parser, Token};

use crate::diagnostics::{Diagnostic, DiagnosticCode, Diagnostics, Severity, SourceLocation};
use crate::error::ValueErrorKind;

use self::selector::{parse_selector_list, Selector, SelectorErrorKind};
use self::syntax::{components, serialize, split_commas, strip_important, trim};
use self::values::{is_supported_property, PropertyId};

/// One authored declaration with its normalized value text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Declaration {
    /// Lowercased property name (longhand or shorthand).
    pub property: String,
    /// Normalized value text; `!important` is removed.
    pub value: String,
    /// Whether the declaration was marked `!important`.
    pub important: bool,
    /// One-based position in the stylesheet or inline style attribute.
    pub location: SourceLocation,
}

/// One custom property declaration.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CustomPropertyDeclaration {
    /// Case-sensitive custom property name, including `--`.
    pub name: String,
    /// Normalized value text.
    pub value: String,
    /// Whether the declaration was marked `!important`.
    pub important: bool,
    /// One-based position.
    pub location: SourceLocation,
}

/// One style rule with its selectors.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rule {
    /// Parsed selectors from the comma-separated prelude.
    pub selectors: Vec<Selector>,
    /// Selector prelude as authored (normalized whitespace).
    pub selector_text: String,
    /// Normal declarations in source order.
    pub declarations: Vec<Declaration>,
    /// Custom property declarations in source order.
    pub custom_properties: Vec<CustomPropertyDeclaration>,
    /// Monotonic rule index within the compilation (renumbered across
    /// stylesheets by [`compile_with_measurer`](crate::compile_with_measurer)).
    pub source_order: u32,
    /// Position of the rule prelude.
    pub location: SourceLocation,
}

/// One keyframe declaration.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeyframeDeclaration {
    /// Supported longhand property.
    pub property: PropertyId,
    /// Authored value text, preserved for evaluation in element context.
    pub value: String,
}

impl KeyframeDeclaration {
    /// Parse this authored value using an explicit font/color context.
    pub fn parse_value(
        &self,
        context: values::ValueContext,
    ) -> Result<values::PropertyValue, crate::error::ValueError> {
        values::parse_declared_value(self.property, &self.value, context)
    }
}

/// One keyframe block (one or more offsets sharing declarations).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Keyframe {
    /// Offsets in `0..=1`.
    pub offsets: Vec<f64>,
    /// Per-keyframe timing function from `animation-timing-function`.
    pub easing: Option<crate::style::Easing>,
    /// Declarations in source order.
    pub declarations: Vec<KeyframeDeclaration>,
}

/// A parsed `@keyframes` rule.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Keyframes {
    /// Animation name.
    pub name: String,
    /// Monotonic source order used to resolve duplicate names.
    pub source_order: u32,
    /// Keyframe blocks in source order.
    pub frames: Vec<Keyframe>,
    /// Position of the at-rule.
    pub location: SourceLocation,
}

/// A parsed stylesheet.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Stylesheet {
    /// Style rules in source order.
    pub rules: Vec<Rule>,
    /// Keyframe rules in source order.
    pub keyframes: Vec<Keyframes>,
}

/// Declarations parsed from a stylesheet block or a `style` attribute.
#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedDeclarations {
    pub declarations: Vec<Declaration>,
    pub custom_properties: Vec<CustomPropertyDeclaration>,
}

#[derive(Clone, Copy)]
enum DeclarationSource<'a> {
    Stylesheet { index: usize },
    Inline { element: &'a str },
}

fn location(parser: &Parser<'_>) -> SourceLocation {
    SourceLocation::from_cssparser(parser.current_source_location())
}

fn diagnostic(
    severity: Severity,
    code: DiagnosticCode,
    message: impl Into<String>,
    source: DeclarationSource<'_>,
    selector: Option<&str>,
    location: SourceLocation,
) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(severity, code, message).with_location(location);
    if let DeclarationSource::Stylesheet { index } = source {
        diagnostic = diagnostic.with_stylesheet(index);
    }
    if let DeclarationSource::Inline { element } = source {
        diagnostic = diagnostic.with_element(element);
    }
    if let Some(selector) = selector {
        diagnostic = diagnostic.with_selector(selector);
    }
    diagnostic
}

fn skip_to_semicolon(parser: &mut Parser<'_>) {
    let _ = parser.parse_until_after(Delimiter::Semicolon, |inner| {
        while inner.next_including_whitespace_and_comments().is_ok() {}
        Ok::<_, ParseError<()>>(())
    });
}

fn collect_prelude(parser: &mut Parser<'_>, start: cssparser::SourcePosition) -> Option<String> {
    let result = parser.parse_until_before(
        Delimiter::CurlyBracketBlock | Delimiter::Semicolon,
        |inner| {
            while inner.next_including_whitespace_and_comments().is_ok() {}
            let end = inner.position();
            Ok::<_, ParseError<()>>(inner.slice(start..end).to_string())
        },
    );
    result.ok()
}

/// Parse declarations from a parser that is exhausted at the end of a block.
fn parse_declarations(
    parser: &mut Parser<'_>,
    source: DeclarationSource<'_>,
    selector: Option<&str>,
    diagnostics: &mut Diagnostics,
) -> ParsedDeclarations {
    let mut parsed = ParsedDeclarations::default();
    loop {
        parser.skip_whitespace();
        if parser.is_exhausted() {
            break;
        }
        let declaration_location = location(parser);
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) | Token::Semicolon => continue,
            Token::Ident(name) => {
                let name_lower = name.to_ascii_lowercase();
                let is_custom = name_lower.starts_with("--");
                parser.skip_whitespace();
                let colon = match parser.next_including_whitespace_and_comments() {
                    Ok(token) => token.clone(),
                    Err(_) => {
                        diagnostics.push(diagnostic(
                            Severity::Warning,
                            DiagnosticCode::InvalidDeclaration,
                            format!("declaration \"{name_lower}\" is missing a value"),
                            source,
                            selector,
                            declaration_location,
                        ));
                        break;
                    }
                };
                if !matches!(colon, Token::Colon) {
                    diagnostics.push(diagnostic(
                        Severity::Warning,
                        DiagnosticCode::InvalidDeclaration,
                        format!("declaration \"{name_lower}\" is missing `:`"),
                        source,
                        selector,
                        declaration_location,
                    ));
                    skip_to_semicolon(parser);
                    continue;
                }
                let value_start = parser.position();
                let value_result = parser.parse_until_before(Delimiter::Semicolon, |inner| {
                    while inner.next_including_whitespace_and_comments().is_ok() {}
                    let end = inner.position();
                    Ok::<_, ParseError<()>>(inner.slice(value_start..end).to_string())
                });
                let value = match value_result {
                    Ok(value) => value,
                    Err(_) => {
                        diagnostics.push(diagnostic(
                            Severity::Warning,
                            DiagnosticCode::InvalidDeclaration,
                            format!("could not read the value of \"{name_lower}\""),
                            source,
                            selector,
                            declaration_location,
                        ));
                        skip_to_semicolon(parser);
                        continue;
                    }
                };
                let value_components = match components(&value) {
                    Ok(components) => components,
                    Err(error) => {
                        diagnostics.push(diagnostic(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            format!("declaration \"{name_lower}\": {error}"),
                            source,
                            selector,
                            declaration_location,
                        ));
                        continue;
                    }
                };
                let (value_components, important) = strip_important(value_components);
                if trim(&value_components).is_empty() && name_lower != "place-content" {
                    diagnostics.push(diagnostic(
                        Severity::Warning,
                        DiagnosticCode::InvalidValue,
                        format!("declaration \"{name_lower}\" has an empty value"),
                        source,
                        selector,
                        declaration_location,
                    ));
                    continue;
                }
                let normalized = serialize(trim(&value_components));
                if is_custom {
                    parsed.custom_properties.push(CustomPropertyDeclaration {
                        name: name.to_string(),
                        value: normalized,
                        important,
                        location: declaration_location,
                    });
                    continue;
                }
                if !is_supported_property(&name_lower) {
                    diagnostics.push(diagnostic(
                        Severity::Warning,
                        DiagnosticCode::UnsupportedProperty,
                        format!(
                            "property \"{name_lower}\" is outside the supported CSS subset"
                        ),
                        source,
                        selector,
                        declaration_location,
                    ));
                    continue;
                }
                parsed.declarations.push(Declaration {
                    property: name_lower,
                    value: normalized,
                    important,
                    location: declaration_location,
                });
            }
            _ => {
                diagnostics.push(diagnostic(
                    Severity::Warning,
                    DiagnosticCode::InvalidDeclaration,
                    "expected a property name",
                    source,
                    selector,
                    declaration_location,
                ));
                skip_to_semicolon(parser);
            }
        }
    }
    parsed
}

fn parse_keyframe_offsets(components: &[syntax::Component], name: &str, diagnostics: &mut Diagnostics, sheet: usize, location: SourceLocation) -> Option<Vec<f64>> {
    let mut offsets = Vec::new();
    for group in split_commas(components) {
        let group = trim(&group);
        match group {
            [syntax::Component::Ident(value)] if value.eq_ignore_ascii_case("from") => {
                offsets.push(0.0)
            }
            [syntax::Component::Ident(value)] if value.eq_ignore_ascii_case("to") => {
                offsets.push(1.0)
            }
            [syntax::Component::Percentage(fraction)] => {
                let fraction = f64::from(*fraction);
                if !(0.0..=1.0).contains(&fraction) {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::InvalidValue,
                            format!(
                                "@keyframes {name}: offset {:.1}% is outside 0%..100%",
                                fraction * 100.0
                            ),
                        )
                        .with_stylesheet(sheet)
                        .with_location(location),
                    );
                    continue;
                }
                offsets.push(fraction);
            }
            _ => {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::InvalidValue,
                        format!("@keyframes {name}: invalid keyframe selector"),
                    )
                    .with_stylesheet(sheet)
                    .with_location(location),
                );
            }
        }
    }
    if offsets.is_empty() {
        None
    } else {
        offsets.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        offsets.dedup_by(|a, b| (*a - *b).abs() < f64::EPSILON);
        Some(offsets)
    }
}

fn parse_keyframes_block(
    parser: &mut Parser<'_>,
    name: &str,
    sheet: usize,
    order: u32,
    rule_location: SourceLocation,
    diagnostics: &mut Diagnostics,
) -> Keyframes {
    let mut frames = Vec::new();
    loop {
        parser.skip_whitespace();
        if parser.is_exhausted() {
            break;
        }
        let selector_location = location(parser);
        let start = parser.position();
        let Some(prelude) = collect_prelude(parser, start) else {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    DiagnosticCode::MalformedCss,
                    format!("@keyframes {name}: could not read a keyframe selector"),
                )
                .with_stylesheet(sheet)
                .with_location(selector_location),
            );
            break;
        };
        let next = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::MalformedCss,
                        format!("@keyframes {name}: keyframe selector without a block"),
                    )
                    .with_stylesheet(sheet)
                    .with_location(selector_location),
                );
                break;
            }
        };
        let offsets = match components(&prelude) {
            Ok(prelude_components) => {
                parse_keyframe_offsets(&prelude_components, name, diagnostics, sheet, selector_location)
            }
            Err(error) => {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::MalformedCss,
                        format!("@keyframes {name}: {error}"),
                    )
                    .with_stylesheet(sheet)
                    .with_location(selector_location),
                );
                None
            }
        };
        let Some(offsets) = offsets else {
            if matches!(next, Token::CurlyBracketBlock) {
                let _ = parser.parse_nested_block(|inner| {
                    while inner.next_including_whitespace_and_comments().is_ok() {}
                    Ok::<_, ParseError<()>>(())
                });
            }
            continue;
        };
        if !matches!(next, Token::CurlyBracketBlock) {
            diagnostics.push(
                Diagnostic::new(
                    Severity::Warning,
                    DiagnosticCode::MalformedCss,
                    format!("@keyframes {name}: keyframe selector without a block"),
                )
                .with_stylesheet(sheet)
                .with_location(selector_location),
            );
            continue;
        }
        let parsed = match parser.parse_nested_block(|inner| {
            Ok::<_, ParseError<()>>(parse_declarations(
                inner,
                DeclarationSource::Stylesheet { index: sheet },
                Some(name),
                diagnostics,
            ))
        }) {
            Ok(parsed) => parsed,
            Err(_) => ParsedDeclarations::default(),
        };
        let mut declarations = Vec::new();
        let mut easing = None;
        for declaration in parsed.declarations {
            if declaration.property == "animation-timing-function" {
                let parser_input = match components(&declaration.value) {
                    Ok(components) => components,
                    Err(error) => {
                        diagnostics.push(
                            Diagnostic::new(
                                Severity::Warning,
                                DiagnosticCode::MalformedCss,
                                format!("animation-timing-function: {error}"),
                            )
                            .with_stylesheet(sheet)
                            .with_selector(name)
                            .with_location(declaration.location),
                        );
                        continue;
                    }
                };
                match values::parse_property(
                    PropertyId::AnimationTimingFunction,
                    &parser_input,
                    values::ResolveContext {
                        font_size: 16.0,
                        parent_font_size: 16.0,
                        root_font_size: 16.0,
                        current_color: ninocut_core::Color::BLACK,
                        viewport_width: 800.0,
                        viewport_height: 600.0,
                    },
                ) {
                    Ok(values::PropertyValue::EasingList(mut list)) => {
                        easing = list.pop();
                    }
                    Ok(_) => {}
                    Err(error) => {
                        diagnostics.push(
                            Diagnostic::new(
                                Severity::Warning,
                                DiagnosticCode::InvalidValue,
                                error.message,
                            )
                            .with_stylesheet(sheet)
                            .with_selector(name)
                            .with_location(declaration.location),
                        );
                    }
                }
                continue;
            }
            let Some(property) = PropertyId::from_name(&declaration.property) else {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::UnsupportedProperty,
                        format!(
                            "property \"{}\" is not supported inside @keyframes; only longhands are allowed",
                            declaration.property
                        ),
                    )
                    .with_stylesheet(sheet)
                    .with_selector(name)
                    .with_location(declaration.location),
                );
                continue;
            };
            declarations.push(KeyframeDeclaration {
                property,
                value: declaration.value,
            });
        }
        frames.push(Keyframe {
            offsets,
            easing,
            declarations,
        });
    }
    Keyframes {
        name: name.to_owned(),
        source_order: order,
        frames,
        location: rule_location,
    }
}

/// Parse a stylesheet, recovering from malformed input.
pub(crate) fn parse_stylesheet(
    css: &str,
    sheet_index: usize,
    diagnostics: &mut Diagnostics,
) -> Stylesheet {
    let mut stylesheet = Stylesheet::default();
    let mut parser = Parser::new(css);
    let mut rule_index = 0u32;
    loop {
        parser.skip_whitespace();
        if parser.is_exhausted() {
            break;
        }
        let rule_location = location(&parser);
        let start = parser.position();
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) | Token::CDO | Token::CDC => continue,
            Token::AtKeyword(name) => {
                let name = name.to_string();
                let at_rule_prelude_start = parser.position();
                let Some(prelude) = collect_prelude(&mut parser, at_rule_prelude_start) else {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            format!("could not read the prelude of @{name}"),
                        )
                        .with_stylesheet(sheet_index)
                        .with_location(rule_location),
                    );
                    continue;
                };
                let next = match parser.next_including_whitespace_and_comments() {
                    Ok(token) => token.clone(),
                    Err(_) => {
                        diagnostics.push(
                            Diagnostic::new(
                                Severity::Warning,
                                DiagnosticCode::MalformedCss,
                                format!("@{name} is missing its block or semicolon"),
                            )
                            .with_stylesheet(sheet_index)
                            .with_location(rule_location),
                        );
                        break;
                    }
                };
                if name.eq_ignore_ascii_case("keyframes") {
                    let prelude_components = match components(&prelude) {
                        Ok(components) => components,
                        Err(error) => {
                            diagnostics.push(
                                Diagnostic::new(
                                    Severity::Warning,
                                    DiagnosticCode::MalformedCss,
                                    format!("@keyframes name: {error}"),
                                )
                                .with_stylesheet(sheet_index)
                                .with_location(rule_location),
                            );
                            if matches!(next, Token::CurlyBracketBlock) {
                                let _ = parser.parse_nested_block(|inner| {
                                    while inner.next_including_whitespace_and_comments().is_ok() {}
                                    Ok::<_, ParseError<()>>(())
                                });
                            }
                            rule_index = rule_index.saturating_add(1);
                            continue;
                        }
                    };
                    let animation_name = trim(&prelude_components);
                    let animation_name = match animation_name {
                        [syntax::Component::Ident(value)] => value.clone(),
                        [syntax::Component::String(value)] => value.clone(),
                        _ => {
                            diagnostics.push(
                                Diagnostic::new(
                                    Severity::Warning,
                                    DiagnosticCode::InvalidValue,
                                    "@keyframes needs a single name",
                                )
                                .with_stylesheet(sheet_index)
                                .with_location(rule_location),
                            );
                            if matches!(next, Token::CurlyBracketBlock) {
                                let _ = parser.parse_nested_block(|inner| {
                                    while inner.next_including_whitespace_and_comments().is_ok() {}
                                    Ok::<_, ParseError<()>>(())
                                });
                            }
                            rule_index = rule_index.saturating_add(1);
                            continue;
                        }
                    };
                    if !matches!(next, Token::CurlyBracketBlock) {
                        diagnostics.push(
                            Diagnostic::new(
                                Severity::Warning,
                                DiagnosticCode::MalformedCss,
                                format!("@keyframes {animation_name} is missing a block"),
                            )
                            .with_stylesheet(sheet_index)
                            .with_location(rule_location),
                        );
                        continue;
                    }
                    let keyframes = parser
                        .parse_nested_block(|inner| {
                            Ok::<_, ParseError<()>>(parse_keyframes_block(
                                inner,
                                &animation_name,
                                sheet_index,
                                rule_index,
                                rule_location,
                                diagnostics,
                            ))
                        })
                        .unwrap_or_else(|_| Keyframes {
                            name: animation_name,
                            source_order: rule_index,
                            frames: Vec::new(),
                            location: rule_location,
                        });
                    stylesheet.keyframes.push(keyframes);
                    rule_index = rule_index.saturating_add(1);
                    continue;
                }
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::UnsupportedAtRule,
                        format!("@{name} is outside the supported CSS subset"),
                    )
                    .with_stylesheet(sheet_index)
                    .with_location(rule_location),
                );
                if matches!(next, Token::CurlyBracketBlock) {
                    let _ = parser.parse_nested_block(|inner| {
                        while inner.next_including_whitespace_and_comments().is_ok() {}
                        Ok::<_, ParseError<()>>(())
                    });
                }
                rule_index = rule_index.saturating_add(1);
            }
            Token::CloseCurlyBracket
            | Token::CloseParenthesis
            | Token::CloseSquareBracket => {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::MalformedCss,
                        "unmatched closing token at the top level",
                    )
                    .with_stylesheet(sheet_index)
                    .with_location(rule_location),
                );
            }
            Token::CurlyBracketBlock => {
                diagnostics.push(
                    Diagnostic::new(
                        Severity::Warning,
                        DiagnosticCode::MalformedCss,
                        "unexpected block without a selector",
                    )
                    .with_stylesheet(sheet_index)
                    .with_location(rule_location),
                );
                let _ = parser.parse_nested_block(|inner| {
                    while inner.next_including_whitespace_and_comments().is_ok() {}
                    Ok::<_, ParseError<()>>(())
                });
                rule_index = rule_index.saturating_add(1);
            }
            _ => {
                let Some(prelude) = collect_prelude(&mut parser, start) else {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            "could not read a selector",
                        )
                        .with_stylesheet(sheet_index)
                        .with_location(rule_location),
                    );
                    break;
                };
                let next = match parser.next_including_whitespace_and_comments() {
                    Ok(token) => token.clone(),
                    Err(_) => {
                        diagnostics.push(
                            Diagnostic::new(
                                Severity::Warning,
                                DiagnosticCode::MalformedCss,
                                "rule is missing a declaration block",
                            )
                            .with_stylesheet(sheet_index)
                            .with_selector(prelude.trim().to_owned())
                            .with_location(rule_location),
                        );
                        break;
                    }
                };
                if !matches!(next, Token::CurlyBracketBlock) {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            "rule is missing a declaration block",
                        )
                        .with_stylesheet(sheet_index)
                        .with_selector(prelude.trim().to_owned())
                        .with_location(rule_location),
                    );
                    continue;
                }
                let selector_text = prelude.trim().to_owned();
                let (selectors, errors) = parse_selector_list(&selector_text);
                for error in errors {
                    let code = match error.kind {
                        SelectorErrorKind::Invalid => DiagnosticCode::InvalidSelector,
                        SelectorErrorKind::Complexity => DiagnosticCode::ComplexityLimit,
                    };
                    diagnostics.push(
                        Diagnostic::new(Severity::Warning, code, error.message)
                            .with_stylesheet(sheet_index)
                            .with_selector(selector_text.clone())
                            .with_location(rule_location),
                    );
                }
                let parsed = match parser.parse_nested_block(|inner| {
                    Ok::<_, ParseError<()>>(parse_declarations(
                        inner,
                        DeclarationSource::Stylesheet { index: sheet_index },
                        Some(&selector_text),
                        diagnostics,
                    ))
                }) {
                    Ok(parsed) => parsed,
                    Err(_) => ParsedDeclarations::default(),
                };
                if selectors.is_empty() {
                    rule_index = rule_index.saturating_add(1);
                    continue;
                }
                stylesheet.rules.push(Rule {
                    selectors,
                    selector_text,
                    declarations: parsed.declarations,
                    custom_properties: parsed.custom_properties,
                    source_order: rule_index,
                    location: rule_location,
                });
                rule_index = rule_index.saturating_add(1);
            }
        }
    }
    stylesheet
}

/// Parse a `style` attribute.
pub(crate) fn parse_inline_style(
    text: &str,
    element: &str,
    diagnostics: &mut Diagnostics,
) -> ParsedDeclarations {
    let mut parser = Parser::new(text);
    parse_declarations(
        &mut parser,
        DeclarationSource::Inline { element },
        None,
        diagnostics,
    )
}

/// Reason string for a value error.
pub(crate) fn describe_value_error(error: &crate::error::ValueError) -> (&str, DiagnosticCode) {
    match error.kind {
        ValueErrorKind::Invalid => (error.message.as_str(), DiagnosticCode::InvalidValue),
        ValueErrorKind::Unsupported => (error.message.as_str(), DiagnosticCode::UnsupportedValue),
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_inline_style, parse_stylesheet, syntax};
    use crate::diagnostics::Diagnostics;

    #[test]
    fn parses_rules_and_keyframes() {
        let mut diagnostics = Diagnostics::default();
        let sheet = parse_stylesheet(
            ".a, #b { color: red; margin: 1px 2px !important } @keyframes spin { from { opacity: 0 } 50% { opacity: 1 } to { opacity: 0 } }",
            0,
            &mut diagnostics,
        );
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].selectors.len(), 2);
        assert!(sheet.rules[0].declarations.iter().any(|d| d.important));
        assert_eq!(sheet.keyframes.len(), 1);
        assert_eq!(sheet.keyframes[0].frames.len(), 3);
        assert!(diagnostics.is_empty(), "{:?}", diagnostics.as_slice());
    }

    #[test]
    fn parses_inline_style() {
        let mut diagnostics = Diagnostics::default();
        let parsed = parse_inline_style("color: blue; --x: 3px; nope: 1", "body", &mut diagnostics);
        assert_eq!(parsed.declarations.len(), 1);
        assert_eq!(parsed.custom_properties.len(), 1);
        assert_eq!(diagnostics.len(), 1);
    }

    #[test]
    fn recovers_from_malformed_css() {
        let mut diagnostics = Diagnostics::default();
        let sheet = parse_stylesheet(".a { color: red; broken } }} .b { width: 10px", 0, &mut diagnostics);
        assert!(!diagnostics.is_empty());
        assert_eq!(sheet.rules.len(), 2);
    }

    #[test]
    fn deeply_nested_css_reports_diagnostics_without_crashing() {
        use crate::diagnostics::DiagnosticCode;
        let depth = syntax::MAX_COMPONENT_NESTING + 8;
        let deep_value = format!("{}1px{}", "(".repeat(depth), ")".repeat(depth));
        let mut diagnostics = Diagnostics::default();
        let sheet = parse_stylesheet(
            &format!(".a {{ width: {deep_value}; color: red }}"),
            0,
            &mut diagnostics,
        );
        assert!(!diagnostics.is_empty());
        assert!(diagnostics
            .as_slice()
            .iter()
            .any(|entry| entry.code == DiagnosticCode::MalformedCss));
        assert_eq!(sheet.rules.len(), 1);
        assert!(sheet.rules[0]
            .declarations
            .iter()
            .any(|declaration| declaration.property == "color"));

        let mut inline_diagnostics = Diagnostics::default();
        let parsed = parse_inline_style(
            &format!("width: {deep_value}; opacity: 0.5"),
            "body",
            &mut inline_diagnostics,
        );
        assert!(!inline_diagnostics.is_empty());
        assert!(inline_diagnostics
            .as_slice()
            .iter()
            .any(|entry| entry.code == DiagnosticCode::MalformedCss));
        assert_eq!(parsed.declarations.len(), 1);
        assert_eq!(parsed.declarations[0].property, "opacity");
    }
}
