//! CSS `calc()` expression parser and deterministic evaluator (v1 subset).
//!
//! Supported arithmetic is `+`, `-`, `*` and `/` over numbers and
//! length-percentage values. Length operands accept `px`, `em`, `rem`,
//! `vw`, `vh` and `%`; `em`, `rem` and viewport units resolve against the
//! supplied font/viewport context, while percentages stay symbolic and are
//! resolved by layout (or by properties whose percentage base is known during
//! cascade, such as `font-size` and `line-height`).

use crate::error::ValueError;
use crate::style::Dimension;

use super::syntax::{BlockKind, Component};

/// Maximum nested `calc()` / parenthesis depth accepted while evaluating.
pub(crate) const MAX_CALC_NESTING: usize = 64;

/// Maximum leading unary sign operators accepted on one calc factor.
pub(crate) const MAX_CALC_UNARY_DEPTH: usize = 64;

/// Context used to resolve font- and viewport-relative units in `calc()`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CalcContext {
    pub font_size: f32,
    pub root_font_size: f32,
    pub viewport_width: f32,
    pub viewport_height: f32,
}

/// Result type of a `calc()` expression.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CalcValue {
    /// Unitless number.
    Number(f64),
    /// Linear combination of absolute pixels and a percentage fraction.
    Length { px: f64, percent: f64 },
}

impl CalcValue {
    /// Convert a length result into a computed [`Dimension`].
    pub(crate) fn into_dimension(self, property: &str) -> Result<Dimension, ValueError> {
        match self {
            Self::Number(_) => Err(invalid(
                property,
                "expected a length or percentage, got a number",
            )),
            Self::Length { px, percent } => {
                let px32 = clean_f32(px);
                let percent32 = clean_f32(percent);
                if !px32.is_finite() || !percent32.is_finite() {
                    return Err(invalid(property, "result is out of range"));
                }
                if percent32 == 0.0 {
                    Ok(Dimension::Px(px32))
                } else if px32 == 0.0 {
                    Ok(Dimension::Percent(percent32))
                } else {
                    Ok(Dimension::Calc {
                        px: px32,
                        percent: percent32,
                    })
                }
            }
        }
    }

    /// Convert a number result into a finite `f32`.
    pub(crate) fn into_number(self, property: &str) -> Result<f32, ValueError> {
        match self {
            Self::Number(value) => {
                let value32 = clean_f32(value);
                if value32.is_finite() {
                    Ok(value32)
                } else {
                    Err(invalid(property, "result is out of range"))
                }
            }
            Self::Length { .. } => Err(invalid(
                property,
                "expected a number, got a length or percentage",
            )),
        }
    }

    /// Resolve a length result against a known percentage base in pixels.
    pub(crate) fn into_px(self, base: f32, property: &str) -> Result<f32, ValueError> {
        match self {
            Self::Number(_) => Err(invalid(
                property,
                "expected a length or percentage, got a number",
            )),
            Self::Length { px, percent } => {
                let value = px + percent * f64::from(base);
                let value32 = clean_f32(value);
                if value32.is_finite() {
                    Ok(value32)
                } else {
                    Err(invalid(property, "result is out of range"))
                }
            }
        }
    }
}

/// Whether a component is a `calc()` function (case-insensitive).
pub(crate) fn is_calc(component: &Component) -> bool {
    matches!(
        component,
        Component::Function(name, _) if name.eq_ignore_ascii_case("calc")
    )
}

/// Evaluate a `calc()` function component.
pub(crate) fn evaluate(
    component: &Component,
    context: CalcContext,
    property: &str,
) -> Result<CalcValue, ValueError> {
    let Component::Function(name, inner) = component else {
        return Err(invalid(property, "expected calc()"));
    };
    if !name.eq_ignore_ascii_case("calc") {
        return Err(invalid(property, "expected calc()"));
    }
    evaluate_list(inner, context, property, 1)
}

fn invalid(property: &str, detail: impl AsRef<str>) -> ValueError {
    ValueError::invalid(
        property,
        format!("calc() in {property}: {}", detail.as_ref()),
    )
}

fn unsupported(property: &str, detail: impl AsRef<str>) -> ValueError {
    ValueError::unsupported(
        property,
        format!("calc() in {property}: {}", detail.as_ref()),
    )
}

fn clean(value: f64) -> f64 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn clean_f32(value: f64) -> f32 {
    if value == 0.0 {
        0.0
    } else {
        value as f32
    }
}

fn finite(value: f64, property: &str) -> Result<f64, ValueError> {
    if value.is_finite() {
        Ok(clean(value))
    } else {
        Err(invalid(property, "result is out of range"))
    }
}

fn evaluate_list(
    components: &[Component],
    context: CalcContext,
    property: &str,
    depth: usize,
) -> Result<CalcValue, ValueError> {
    if depth > MAX_CALC_NESTING {
        return Err(invalid(
            property,
            format!("nesting exceeds {MAX_CALC_NESTING} levels"),
        ));
    }
    let mut parser = Parser {
        components,
        position: 0,
        context,
        property,
        depth,
        unary_depth: 0,
    };
    parser.skip_whitespace();
    if parser.peek().is_none() {
        return Err(invalid(property, "empty expression"));
    }
    let value = parser.parse_expression()?;
    parser.skip_whitespace();
    if parser.peek().is_some() {
        return Err(invalid(
            property,
            "unexpected trailing token; binary + and - require whitespace on both sides",
        ));
    }
    Ok(value)
}

struct Parser<'a> {
    components: &'a [Component],
    position: usize,
    context: CalcContext,
    property: &'a str,
    depth: usize,
    unary_depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Component> {
        self.components.get(self.position)
    }

    fn skip_whitespace(&mut self) -> bool {
        let start = self.position;
        while matches!(
            self.components.get(self.position),
            Some(Component::Whitespace | Component::Comment)
        ) {
            self.position += 1;
        }
        self.position != start
    }

    fn parse_expression(&mut self) -> Result<CalcValue, ValueError> {
        let mut left = self.parse_product()?;
        loop {
            let saved = self.position;
            let had_before = self.skip_whitespace();
            let Some(Component::Delim(operator @ ('+' | '-'))) = self.peek() else {
                self.position = saved;
                break;
            };
            let operator = *operator;
            if !had_before {
                return Err(invalid(
                    self.property,
                    format!("operator '{operator}' requires whitespace before and after"),
                ));
            }
            self.position += 1;
            if !self.skip_whitespace() {
                return Err(invalid(
                    self.property,
                    format!("operator '{operator}' requires whitespace before and after"),
                ));
            }
            let right = self.parse_product()?;
            left = add_or_subtract(left, right, operator, self.property)?;
        }
        Ok(left)
    }

    fn parse_product(&mut self) -> Result<CalcValue, ValueError> {
        let mut left = self.parse_factor()?;
        loop {
            let saved = self.position;
            self.skip_whitespace();
            let Some(Component::Delim(operator @ ('*' | '/'))) = self.peek() else {
                self.position = saved;
                break;
            };
            let operator = *operator;
            self.position += 1;
            let right = self.parse_factor()?;
            left = if operator == '*' {
                multiply(left, right, self.property)?
            } else {
                divide(left, right, self.property)?
            };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<CalcValue, ValueError> {
        self.skip_whitespace();
        let sign = match self.peek() {
            Some(Component::Delim('+')) => Some('+'),
            Some(Component::Delim('-')) => Some('-'),
            _ => None,
        };
        if let Some(sign) = sign {
            if self.unary_depth >= MAX_CALC_UNARY_DEPTH {
                return Err(invalid(
                    self.property,
                    format!("unary nesting exceeds {MAX_CALC_UNARY_DEPTH} levels"),
                ));
            }
            self.position += 1;
            self.unary_depth += 1;
            let value = self.parse_factor();
            self.unary_depth -= 1;
            let value = value?;
            return if sign == '-' {
                negate(value, self.property)
            } else {
                Ok(value)
            };
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<CalcValue, ValueError> {
        let components = self.components;
        let Some(component) = components.get(self.position) else {
            return Err(invalid(self.property, "unexpected end of expression"));
        };
        match component {
            Component::Number(value) => {
                let value = f64::from(*value);
                if !value.is_finite() {
                    return Err(invalid(self.property, "non-finite number"));
                }
                self.position += 1;
                Ok(CalcValue::Number(clean(value)))
            }
            Component::Percentage(fraction) => {
                let value = f64::from(*fraction);
                if !value.is_finite() {
                    return Err(invalid(self.property, "non-finite percentage"));
                }
                self.position += 1;
                Ok(CalcValue::Length {
                    px: 0.0,
                    percent: clean(value),
                })
            }
            Component::Dimension(value, unit) => {
                let number = f64::from(*value);
                if !number.is_finite() {
                    return Err(invalid(self.property, "non-finite dimension"));
                }
                let unit = unit.to_ascii_lowercase();
                let context = self.context;
                let px = match unit.as_str() {
                    "px" => number,
                    "em" => finite(number * f64::from(context.font_size), self.property)?,
                    "rem" => finite(number * f64::from(context.root_font_size), self.property)?,
                    "vw" => finite(
                        number * f64::from(context.viewport_width) / 100.0,
                        self.property,
                    )?,
                    "vh" => finite(
                        number * f64::from(context.viewport_height) / 100.0,
                        self.property,
                    )?,
                    other => {
                        return Err(unsupported(
                            self.property,
                            format!(
                                "unit '{other}' is not supported; supported units are px, %, em, rem, vw, vh"
                            ),
                        ));
                    }
                };
                self.position += 1;
                Ok(CalcValue::Length {
                    px: clean(px),
                    percent: 0.0,
                })
            }
            Component::Function(name, inner) => {
                if !name.eq_ignore_ascii_case("calc") {
                    return Err(unsupported(
                        self.property,
                        format!(
                            "function '{}' is not supported inside calc(); only nested calc() and parentheses are supported",
                            name.to_ascii_lowercase()
                        ),
                    ));
                }
                if self.depth + 1 > MAX_CALC_NESTING {
                    return Err(invalid(
                        self.property,
                        format!("nesting exceeds {MAX_CALC_NESTING} levels"),
                    ));
                }
                self.position += 1;
                evaluate_list(inner, self.context, self.property, self.depth + 1)
            }
            Component::Block(BlockKind::Parenthesis, inner) => {
                if self.depth + 1 > MAX_CALC_NESTING {
                    return Err(invalid(
                        self.property,
                        format!("nesting exceeds {MAX_CALC_NESTING} levels"),
                    ));
                }
                self.position += 1;
                evaluate_list(inner, self.context, self.property, self.depth + 1)
            }
            Component::Block(_, _) => Err(invalid(
                self.property,
                "only parentheses are supported inside calc()",
            )),
            Component::Comma => Err(invalid(self.property, "commas are not supported in calc()")),
            Component::Ident(value) => Err(invalid(
                self.property,
                format!("unexpected identifier '{value}'"),
            )),
            Component::Invalid => Err(invalid(self.property, "malformed token")),
            _ => Err(invalid(
                self.property,
                "expected a number, dimension, percentage, or parenthesized expression",
            )),
        }
    }
}

fn add_or_subtract(
    left: CalcValue,
    right: CalcValue,
    operator: char,
    property: &str,
) -> Result<CalcValue, ValueError> {
    match (left, right) {
        (CalcValue::Number(a), CalcValue::Number(b)) => {
            let value = if operator == '+' { a + b } else { a - b };
            Ok(CalcValue::Number(finite(value, property)?))
        }
        (
            CalcValue::Length {
                px: left_px,
                percent: left_percent,
            },
            CalcValue::Length {
                px: right_px,
                percent: right_percent,
            },
        ) => {
            let (px, percent) = if operator == '+' {
                (left_px + right_px, left_percent + right_percent)
            } else {
                (left_px - right_px, left_percent - right_percent)
            };
            Ok(CalcValue::Length {
                px: finite(px, property)?,
                percent: finite(percent, property)?,
            })
        }
        _ => Err(invalid(
            property,
            format!("cannot apply '{operator}' to a number and a length or percentage"),
        )),
    }
}

fn multiply(left: CalcValue, right: CalcValue, property: &str) -> Result<CalcValue, ValueError> {
    match (left, right) {
        (CalcValue::Number(a), CalcValue::Number(b)) => {
            Ok(CalcValue::Number(finite(a * b, property)?))
        }
        (
            CalcValue::Number(factor),
            CalcValue::Length { px, percent },
        )
        | (
            CalcValue::Length { px, percent },
            CalcValue::Number(factor),
        ) => Ok(CalcValue::Length {
            px: finite(px * factor, property)?,
            percent: finite(percent * factor, property)?,
        }),
        _ => Err(invalid(
            property,
            "multiplication requires a number and a length/percentage (or two numbers)",
        )),
    }
}

fn divide(left: CalcValue, right: CalcValue, property: &str) -> Result<CalcValue, ValueError> {
    match (left, right) {
        (CalcValue::Number(a), CalcValue::Number(b)) => {
            if b == 0.0 {
                return Err(invalid(property, "division by zero"));
            }
            Ok(CalcValue::Number(finite(a / b, property)?))
        }
        (
            CalcValue::Length { px, percent },
            CalcValue::Number(divisor),
        ) => {
            if divisor == 0.0 {
                return Err(invalid(property, "division by zero"));
            }
            Ok(CalcValue::Length {
                px: finite(px / divisor, property)?,
                percent: finite(percent / divisor, property)?,
            })
        }
        _ => Err(invalid(
            property,
            "division requires a unitless number divisor",
        )),
    }
}

fn negate(value: CalcValue, property: &str) -> Result<CalcValue, ValueError> {
    match value {
        CalcValue::Number(number) => Ok(CalcValue::Number(clean(-number))),
        CalcValue::Length { px, percent } => Ok(CalcValue::Length {
            px: finite(-px, property)?,
            percent: finite(-percent, property)?,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        evaluate, is_calc, CalcContext, CalcValue, MAX_CALC_NESTING, MAX_CALC_UNARY_DEPTH,
    };
    use super::super::syntax::{components, trim};
    use crate::error::ValueErrorKind;
    use crate::style::Dimension;

    fn context() -> CalcContext {
        CalcContext {
            font_size: 10.0,
            root_font_size: 20.0,
            viewport_width: 200.0,
            viewport_height: 100.0,
        }
    }

    fn eval(expression: &str) -> Result<CalcValue, crate::error::ValueError> {
        let parsed = components(expression).expect("parse calc components");
        let trimmed = trim(&parsed);
        assert_eq!(trimmed.len(), 1, "expected one component for {expression}");
        assert!(is_calc(&trimmed[0]), "expected calc() for {expression}");
        evaluate(&trimmed[0], context(), "width")
    }

    fn dimension(expression: &str) -> Result<Dimension, crate::error::ValueError> {
        eval(expression)?.into_dimension("width")
    }

    fn assert_px(expression: &str, expected: f32) {
        match dimension(expression) {
            Ok(Dimension::Px(actual)) => {
                assert!(
                    (actual - expected).abs() < 0.001,
                    "{expression}: expected {expected}, got {actual}"
                );
            }
            other => panic!("{expression}: expected px {expected}, got {other:?}"),
        }
    }

    fn assert_calc(expression: &str, expected_px: f32, expected_percent: f32) {
        match dimension(expression) {
            Ok(Dimension::Calc { px, percent }) => {
                assert!(
                    (px - expected_px).abs() < 0.001 && (percent - expected_percent).abs() < 0.001,
                    "{expression}: expected calc({expected_px}, {expected_percent}), got calc({px}, {percent})"
                );
            }
            other => panic!(
                "{expression}: expected calc({expected_px}, {expected_percent}), got {other:?}"
            ),
        }
    }

    #[test]
    fn respects_precedence_and_parentheses() {
        assert_px("calc(2px + 3px * 4)", 14.0);
        assert_px("calc((2px + 3px) * 4)", 20.0);
        assert_px("calc(10px - 2px - 3px)", 5.0);
        assert_px("calc(20px / 2 / 5)", 2.0);
        assert_px("calc((10px + 2px) / (2 + 4))", 2.0);
        assert_px("calc(1px + 2px * 3 / 2)", 4.0);
    }

    #[test]
    fn supports_nested_calc_and_unary_signs() {
        assert_px("calc(calc(2px + 3px) * -2)", -10.0);
        assert_px("calc(-(10px + 2px))", -12.0);
        assert_px("calc(-1 * (2px + 3px))", -5.0);
        assert_px("calc(+ 5px)", 5.0);
        assert_px("CALC(1px + 1px)", 2.0);
        assert_px("cAlC(2 * (1px + 1px))", 4.0);
    }

    #[test]
    fn resolves_font_root_and_viewport_units() {
        // em=10, rem=20, vw=2 (200/100), vh=1 (100/100), px=1 => 10+40+20+5+1
        assert_px("calc(1em + 2rem + 10vw + 5vh + 1px)", 76.0);
        assert_px("calc(1EM + 2REM + 10VW + 5VH + 1PX)", 76.0);
    }

    #[test]
    fn parses_decimal_and_exponent_numbers() {
        assert_px("calc(.5px + 1e1px + 2.5e-1px)", 10.75);
        assert_px("calc(2.5 * 2px)", 5.0);
        match dimension("calc(1e2% / 2)") {
            Ok(Dimension::Percent(percent)) => assert!((percent - 0.5).abs() < 0.0001),
            other => panic!("expected 50%, got {other:?}"),
        }
    }

    #[test]
    fn combines_lengths_percentages_and_scalars() {
        assert_calc("calc(50% - 20px)", -20.0, 0.5);
        assert_calc("calc(2 * (25% + 5px))", 10.0, 0.5);
        assert_calc("calc((10px + 20px) / 2 + 10%)", 15.0, 0.1);
        match dimension("calc(10% + 20%)") {
            Ok(Dimension::Percent(percent)) => assert!((percent - 0.3).abs() < 0.0001),
            other => panic!("expected 30%, got {other:?}"),
        }
        match dimension("calc(100% / 4)") {
            Ok(Dimension::Percent(percent)) => assert!((percent - 0.25).abs() < 0.0001),
            other => panic!("expected 25%, got {other:?}"),
        }
        assert_px("calc(10px / 2)", 5.0);
    }

    #[test]
    fn evaluates_number_calculations() {
        match eval("calc(1 + 0.5 * 2)") {
            Ok(CalcValue::Number(value)) => assert!((value - 2.0).abs() < 1e-9),
            other => panic!("expected number 2, got {other:?}"),
        }
        match eval("calc((1 + 2) / 4)") {
            Ok(CalcValue::Number(value)) => assert!((value - 0.75).abs() < 1e-9),
            other => panic!("expected number 0.75, got {other:?}"),
        }
    }

    #[test]
    fn rejects_division_by_zero_and_invalid_division() {
        for expression in [
            "calc(10px / 0)",
            "calc(10px / (2 - 2))",
            "calc(1 / 0)",
        ] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}");
            assert!(error.message.contains("division by zero"), "{error}");
            assert!(error.message.contains("width"), "{error}");
        }
        for expression in ["calc(10px / 2px)", "calc(10 / 2px)"] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}");
            assert!(
                error.message.contains("unitless number divisor"),
                "{error}"
            );
        }
    }

    #[test]
    fn rejects_malformed_and_typed_mismatch_expressions() {
        for expression in [
            "calc()",
            "calc(10px +)",
            "calc(10px + * 2px)",
            "calc(10px /)",
            "calc((10px + 2px) 3px)",
            "calc(1px, 2px)",
            "calc(1 + 2px)",
            "calc(10px * 2px)",
            "calc(10px * 50%)",
            "calc(NaN)",
            "calc(infinity)",
            "calc(10px -5px)",
        ] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}: {error}");
            assert!(error.message.contains("calc() in width"), "{error}");
        }
        let error = dimension("calc(1 / 2)").expect_err("number is not a length");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("expected a length or percentage"));
        let error = eval("calc(10px+2px)").expect_err("whitespace required around +");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("calc() in width"), "{error}");
    }

    #[test]
    fn rejects_unsupported_units_and_functions() {
        for expression in ["calc(10ch)", "calc(10vmin)", "calc(10cm)"] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Unsupported, "{expression}");
            assert!(error.message.contains("unit"), "{error}");
        }
        for expression in [
            "calc(min(10px, 20px))",
            "calc(max(10px, 20px))",
            "calc(clamp(1px, 2px, 3px))",
            "calc(env(safe-area-inset-top))",
            "calc(attr(data-x px))",
            "calc(var(--x))",
        ] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Unsupported, "{expression}");
            assert!(error.message.contains("function"), "{error}");
        }
    }

    #[test]
    fn rejects_non_finite_and_overflowing_results() {
        for expression in ["calc(1e38px * 1e38)", "calc(3e38px + 3e38px)", "calc(1e38px * 10)"] {
            let error = dimension(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}: {error}");
            assert!(error.message.contains("out of range"), "{error}");
        }
        for expression in ["calc(1e38px / 1e-30)"] {
            let error = dimension(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}: {error}");
            assert!(error.message.contains("out of range"), "{error}");
        }
        // Negative numeric results are representable; property validation
        // rejects them for non-negative properties later.
        assert_px("calc(-10px)", -10.0);
    }

    #[test]
    fn rejects_excessive_nesting_without_panicking() {
        let mut expression = "1px".to_owned();
        for _ in 0..=MAX_CALC_NESTING {
            expression = format!("calc({expression})");
        }
        let error = eval(&expression).expect_err("too deeply nested");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("nesting exceeds"), "{error}");
    }

    #[test]
    fn rejects_excessive_parenthesis_nesting_without_panicking() {
        let mut expression = "1px".to_owned();
        for _ in 0..=MAX_CALC_NESTING {
            expression = format!("({expression})");
        }
        let expression = format!("calc({expression})");
        let error = eval(&expression).expect_err("too deeply nested parentheses");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("nesting exceeds"), "{error}");
    }

    #[test]
    fn rejects_excessive_unary_nesting_without_panicking() {
        let expression = format!(
            "calc({}1px)",
            "- ".repeat(MAX_CALC_UNARY_DEPTH + 4)
        );
        let error = eval(&expression).expect_err("too deeply nested unary signs");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("nesting exceeds"), "{error}");
        // Within the budget the sign chain still evaluates.
        let expression = format!(
            "calc({}10px)",
            "- ".repeat(MAX_CALC_UNARY_DEPTH)
        );
        assert_px(&expression, 10.0);
    }
}
