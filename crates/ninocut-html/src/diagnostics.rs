//! Machine-readable diagnostics with stable codes and source positions.

use serde::{Deserialize, Serialize};

/// How serious a diagnostic is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Informational note; the document compiled as intended.
    Info,
    /// The document compiled, but a construct was ignored or approximated.
    Warning,
    /// The document compiled with a fallback that is likely to change layout.
    Error,
}

/// Stable diagnostic codes. These strings are part of the machine contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCode {
    /// A CSS property outside the supported subset.
    UnsupportedProperty,
    /// A supported property with a value outside the supported subset.
    UnsupportedValue,
    /// An at-rule outside the supported subset (`@media`, `@import`, ...).
    UnsupportedAtRule,
    /// An HTML element outside the defined supported element set.
    UnsupportedElement,
    /// A selector that could not be parsed.
    InvalidSelector,
    /// A declaration that could not be parsed.
    InvalidDeclaration,
    /// A declaration whose value is invalid for the property.
    InvalidValue,
    /// A `var()` reference to a custom property that is not defined.
    UndefinedCustomProperty,
    /// Structurally malformed CSS that was recovered from.
    MalformedCss,
    /// Structurally malformed HTML that the HTML parser recovered from.
    MalformedHtml,
    /// Two elements requested the same scene id.
    DuplicateId,
    /// An explicit id was changed to satisfy the scene-id character set.
    SanitizedId,
    /// A grid placement that could not be represented and was auto-placed.
    GridPlacementFallback,
    /// A layout construct was approximated; the box tree is still usable.
    LayoutFallback,
    /// A selector or `var()` expansion exceeded a deterministic complexity
    /// budget and was skipped or fell back safely.
    ComplexityLimit,
}

impl DiagnosticCode {
    /// Stable string form used in JSON reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedProperty => "unsupported_property",
            Self::UnsupportedValue => "unsupported_value",
            Self::UnsupportedAtRule => "unsupported_at_rule",
            Self::UnsupportedElement => "unsupported_element",
            Self::InvalidSelector => "invalid_selector",
            Self::InvalidDeclaration => "invalid_declaration",
            Self::InvalidValue => "invalid_value",
            Self::UndefinedCustomProperty => "undefined_custom_property",
            Self::MalformedCss => "malformed_css",
            Self::MalformedHtml => "malformed_html",
            Self::DuplicateId => "duplicate_id",
            Self::SanitizedId => "sanitized_id",
            Self::GridPlacementFallback => "grid_placement_fallback",
            Self::LayoutFallback => "layout_fallback",
            Self::ComplexityLimit => "complexity_limit",
        }
    }
}

/// One-based source position inside a stylesheet or inline style attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLocation {
    /// One-based line number.
    pub line: u32,
    /// One-based column in UTF-16 code units, as reported by `cssparser`.
    pub column: u32,
}

impl SourceLocation {
    #[must_use]
    pub(crate) fn from_cssparser(location: cssparser::SourceLocation) -> Self {
        Self {
            line: location.line.saturating_add(1),
            column: location.column,
        }
    }
}

/// A single recoverable problem found while compiling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Severity of the problem.
    pub severity: Severity,
    /// Stable machine-readable code.
    pub code: DiagnosticCode,
    /// Human-readable explanation.
    pub message: String,
    /// Selector that triggered the diagnostic, when known.
    pub selector: Option<String>,
    /// Index into [`Compilation::stylesheets`](crate::Compilation::stylesheets).
    ///
    /// `None` for inline styles and HTML diagnostics.
    pub stylesheet: Option<usize>,
    /// One-based position inside the stylesheet or inline style attribute.
    pub location: Option<SourceLocation>,
    /// DOM path of the affected element, when known.
    pub element: Option<String>,
}

impl Diagnostic {
    pub(crate) fn new(
        severity: Severity,
        code: DiagnosticCode,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            code,
            message: message.into(),
            selector: None,
            stylesheet: None,
            location: None,
            element: None,
        }
    }

    pub(crate) fn with_selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    pub(crate) fn with_stylesheet(mut self, index: usize) -> Self {
        self.stylesheet = Some(index);
        self
    }

    pub(crate) fn with_location(mut self, location: SourceLocation) -> Self {
        self.location = Some(location);
        self
    }

    pub(crate) fn with_element(mut self, element: impl Into<String>) -> Self {
        self.element = Some(element.into());
        self
    }
}

/// Insertion-ordered diagnostic list.
///
/// The list is deterministic: diagnostics are appended in document and source
/// order, never collected from hash maps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Diagnostics(Vec<Diagnostic>);

impl Diagnostics {
    /// Append one diagnostic.
    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.0.push(diagnostic);
    }

    /// All diagnostics in insertion order.
    #[must_use]
    pub fn as_slice(&self) -> &[Diagnostic] {
        &self.0
    }

    /// Iterate over diagnostics in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &Diagnostic> {
        self.0.iter()
    }

    /// Number of diagnostics.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether no diagnostic was emitted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Diagnostics with the given code.
    pub fn with_code(&self, code: DiagnosticCode) -> impl Iterator<Item = &Diagnostic> {
        self.0.iter().filter(move |diagnostic| diagnostic.code == code)
    }

    /// Whether at least one diagnostic with the given code exists.
    #[must_use]
    pub fn contains_code(&self, code: DiagnosticCode) -> bool {
        self.0.iter().any(|diagnostic| diagnostic.code == code)
    }

    /// Whether at least one diagnostic is at or above the given severity.
    #[must_use]
    pub fn contains_severity(&self, severity: Severity) -> bool {
        self.0.iter().any(|diagnostic| diagnostic.severity >= severity)
    }
}
