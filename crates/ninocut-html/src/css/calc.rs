//! CSS `calc()`, `min()`, `max()` and `clamp()` expression parser and
//! deterministic evaluator (v1 subset).
//!
//! Supported arithmetic is `+`, `-`, `*` and `/` over numbers and
//! length-percentage values. Length operands accept `px`, `em`, `rem`,
//! `vw`, `vh` and `%`; `em`, `rem` and viewport units resolve against the
//! supplied font/viewport context, while percentages stay symbolic and are
//! resolved by layout (or by properties whose percentage base is known during
//! cascade, such as `font-size` and `line-height`).
//!
//! `min()`, `max()` and `clamp()` accept comma-separated length-percentage or
//! unitless-number arguments, nest with each other and `calc()`, and defer
//! only when the result depends on the layout base in a non-linear way.
//! Expressions that can be proven equivalent to the linear `px + percent *
//! base` form collapse to the existing `Dimension::Px`, `Dimension::Percent`
//! or `Dimension::Calc` representations.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::ValueError;
use crate::style::Dimension;

use super::syntax::{BlockKind, Component};

/// Maximum nested `calc()` / math-function / parenthesis depth accepted while evaluating.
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

/// Serializable deferred length math expression.
///
/// Values have layout length type: `px + percent * base` plus piecewise
/// `min()`, `max()`, `clamp()`, addition and scalar multiplication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MathExpr {
    /// Linear combination of absolute pixels and a percentage fraction.
    Linear {
        /// Absolute pixel component.
        px: f64,
        /// Percentage fraction component (0.5 = 50%).
        percent: f64,
    },
    /// Minimum of one or more length expressions.
    Min {
        /// Arguments in source order.
        args: Vec<MathExpr>,
    },
    /// Maximum of one or more length expressions.
    Max {
        /// Arguments in source order.
        args: Vec<MathExpr>,
    },
    /// `clamp(min, val, max)` = `max(min, min(val, max))`.
    Clamp {
        /// Lower bound.
        min: Box<MathExpr>,
        /// Preferred value.
        val: Box<MathExpr>,
        /// Upper bound.
        max: Box<MathExpr>,
    },
    /// Sum of two length expressions.
    Add {
        /// Left operand.
        left: Box<MathExpr>,
        /// Right operand.
        right: Box<MathExpr>,
    },
    /// Length expression multiplied by a scalar.
    Scale {
        /// Scaled expression.
        expr: Box<MathExpr>,
        /// Scalar multiplier.
        factor: f64,
    },
}

/// Deferred length math shared by computed dimensions.
#[derive(Debug, Clone, PartialEq)]
pub struct MathFunction {
    expr: Arc<MathExpr>,
}

impl MathFunction {
    pub(crate) fn from_expr(expr: MathExpr) -> Self {
        Self {
            expr: Arc::new(simplify(expr)),
        }
    }

    fn from_simplified(expr: MathExpr) -> Self {
        Self {
            expr: Arc::new(expr),
        }
    }

    pub(crate) fn to_expr(&self) -> MathExpr {
        (*self.expr).clone()
    }

    fn linear_coefficients(&self) -> Option<(f64, f64)> {
        match self.expr.as_ref() {
            MathExpr::Linear { px, percent } => Some((*px, *percent)),
            _ => None,
        }
    }

    /// Whether the expression depends on the layout percentage base.
    #[must_use]
    pub fn has_percentage(&self) -> bool {
        expr_has_percentage(&self.expr)
    }

    /// Resolve against a layout base size, clamping to the finite `f32` range.
    /// NaN results return `None`.
    #[must_use]
    pub fn resolve(&self, base: f32) -> Option<f32> {
        let value = self.evaluate_f64(base)?;
        if value > f64::from(f32::MAX) {
            Some(f32::MAX)
        } else if value < f64::from(f32::MIN) {
            Some(f32::MIN)
        } else {
            Some(value as f32)
        }
    }

    fn evaluate_f64(&self, base: f32) -> Option<f64> {
        let value = evaluate_expr(&self.expr, f64::from(base));
        if value.is_nan() {
            None
        } else {
            Some(value)
        }
    }

    pub(crate) fn is_definitely_negative(&self) -> bool {
        let signs = sign_info(&self.expr);
        signs.non_positive && !signs.zero
    }

    /// Canonical CSS representation for semantic export.
    #[must_use]
    pub fn to_css(&self) -> String {
        format_math_css(&self.expr)
    }
}

/// Result type of a `calc()` expression.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CalcValue {
    /// Unitless number.
    Number(f64),
    /// Linear combination of absolute pixels and a percentage fraction.
    Length { px: f64, percent: f64 },
    /// Deferred length math that depends on the layout base.
    Deferred(MathFunction),
}

impl CalcValue {
    /// Convert a length result into a computed [`Dimension`].
    pub(crate) fn into_dimension(self, property: &str) -> Result<Dimension, ValueError> {
        match self {
            Self::Number(_) => Err(invalid(
                property,
                "expected a length or percentage, got a number",
            )),
            Self::Length { px, percent } => dimension_from_linear(px, percent, property),
            Self::Deferred(function) => {
                if let Some((px, percent)) = function.linear_coefficients() {
                    return dimension_from_linear(px, percent, property);
                }
                Ok(Dimension::Math(function))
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
            Self::Length { .. } | Self::Deferred(_) => Err(invalid(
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
            Self::Deferred(function) => {
                let value = function
                    .evaluate_f64(base)
                    .ok_or_else(|| invalid(property, "result is out of range"))?;
                let value32 = clean_f32(value);
                if value32.is_finite() {
                    Ok(value32)
                } else {
                    Err(invalid(property, "result is out of range"))
                }
            }
        }
    }

    pub(crate) fn has_percentage(&self) -> bool {
        match self {
            Self::Number(_) => false,
            Self::Length { percent, .. } => *percent != 0.0,
            Self::Deferred(function) => function.has_percentage(),
        }
    }

    fn into_math_expr(self) -> Option<MathExpr> {
        match self {
            Self::Length { px, percent } => Some(linear(px, percent)),
            Self::Deferred(function) => Some(function.to_expr()),
            Self::Number(_) => None,
        }
    }
}

fn dimension_from_linear(px: f64, percent: f64, property: &str) -> Result<Dimension, ValueError> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MathKind {
    Calc,
    Min,
    Max,
    Clamp,
}

impl MathKind {
    fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("calc") {
            Some(Self::Calc)
        } else if name.eq_ignore_ascii_case("min") {
            Some(Self::Min)
        } else if name.eq_ignore_ascii_case("max") {
            Some(Self::Max)
        } else if name.eq_ignore_ascii_case("clamp") {
            Some(Self::Clamp)
        } else {
            None
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Calc => "calc",
            Self::Min => "min",
            Self::Max => "max",
            Self::Clamp => "clamp",
        }
    }
}

/// Whether a component is a `calc()`, `min()`, `max()` or `clamp()`
/// function (case-insensitive).
pub(crate) fn is_math_function(component: &Component) -> bool {
    matches!(
        component,
        Component::Function(name, _) if MathKind::from_name(name).is_some()
    )
}

/// Evaluate a `calc()`, `min()`, `max()` or `clamp()` function component.
pub(crate) fn evaluate(
    component: &Component,
    context: CalcContext,
    property: &str,
) -> Result<CalcValue, ValueError> {
    let Component::Function(name, inner) = component else {
        return Err(invalid(
            property,
            "expected calc(), min(), max(), or clamp()",
        ));
    };
    let Some(kind) = MathKind::from_name(name) else {
        return Err(invalid(
            property,
            "expected calc(), min(), max(), or clamp()",
        ));
    };
    match kind {
        MathKind::Calc => evaluate_list(inner, context, property, 1),
        other => evaluate_math_function(other, inner, context, property, 1),
    }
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

fn linear(px: f64, percent: f64) -> MathExpr {
    MathExpr::Linear {
        px: clean(px),
        percent: clean(percent),
    }
}

fn as_linear(expr: &MathExpr) -> Option<(f64, f64)> {
    match expr {
        MathExpr::Linear { px, percent } => Some((*px, *percent)),
        _ => None,
    }
}

fn math_calc_value(expr: MathExpr, property: &str) -> Result<CalcValue, ValueError> {
    let expr = simplify(expr);
    validate_math_expr(&expr, property)?;
    match expr {
        MathExpr::Linear { px, percent } => Ok(CalcValue::Length {
            px: clean(px),
            percent: clean(percent),
        }),
        other => Ok(CalcValue::Deferred(MathFunction::from_simplified(other))),
    }
}

fn validate_math_expr(expr: &MathExpr, property: &str) -> Result<(), ValueError> {
    match expr {
        MathExpr::Linear { px, percent } => {
            if !clean_f32(*px).is_finite() || !clean_f32(*percent).is_finite() {
                return Err(invalid(property, "result is out of range"));
            }
            Ok(())
        }
        MathExpr::Min { args } | MathExpr::Max { args } => {
            for arg in args {
                validate_math_expr(arg, property)?;
            }
            Ok(())
        }
        MathExpr::Clamp { min, val, max } => {
            validate_math_expr(min, property)?;
            validate_math_expr(val, property)?;
            validate_math_expr(max, property)
        }
        MathExpr::Add { left, right } => {
            validate_math_expr(left, property)?;
            validate_math_expr(right, property)
        }
        MathExpr::Scale { expr, factor } => {
            if !clean_f32(*factor).is_finite() {
                return Err(invalid(property, "result is out of range"));
            }
            validate_math_expr(expr, property)
        }
    }
}

fn split_arguments(inner: &[Component]) -> Vec<&[Component]> {
    let mut args = Vec::new();
    let mut start = 0;
    for (index, component) in inner.iter().enumerate() {
        if matches!(component, Component::Comma) {
            args.push(&inner[start..index]);
            start = index + 1;
        }
    }
    args.push(&inner[start..]);
    args
}

fn evaluate_math_function(
    kind: MathKind,
    inner: &[Component],
    context: CalcContext,
    property: &str,
    depth: usize,
) -> Result<CalcValue, ValueError> {
    let name = kind.name();
    let args = split_arguments(inner);
    match kind {
        MathKind::Calc => {
            return Err(invalid(
                property,
                "expected calc(), min(), max(), or clamp()",
            ));
        }
        MathKind::Min | MathKind::Max => {
            if args.len() == 1 && super::syntax::trim(args[0]).is_empty() {
                return Err(invalid(
                    property,
                    format!("{name}() requires at least one argument"),
                ));
            }
        }
        MathKind::Clamp => {
            if args.len() != 3 {
                return Err(invalid(property, "clamp() requires exactly 3 arguments"));
            }
        }
    }
    for arg in &args {
        if super::syntax::trim(arg).is_empty() {
            return Err(invalid(property, format!("empty argument in {name}()")));
        }
    }

    let mut values = Vec::with_capacity(args.len());
    for arg in args {
        values.push(evaluate_list(arg, context, property, depth)?);
    }
    let mut has_number = false;
    let mut has_length = false;
    for value in &values {
        match value {
            CalcValue::Number(_) => has_number = true,
            CalcValue::Length { .. } | CalcValue::Deferred(_) => has_length = true,
        }
    }
    if has_number && has_length {
        return Err(invalid(
            property,
            format!("cannot mix numbers and lengths in {name}()"),
        ));
    }
    if has_number {
        let mut numbers = Vec::with_capacity(values.len());
        for value in values {
            match value {
                CalcValue::Number(number) => numbers.push(number),
                _ => {
                    return Err(invalid(
                        property,
                        format!("cannot mix numbers and lengths in {name}()"),
                    ))
                }
            }
        }
        let result = match kind {
            MathKind::Min => {
                let mut best = f64::INFINITY;
                for number in numbers {
                    if number < best {
                        best = number;
                    }
                }
                best
            }
            MathKind::Max => {
                let mut best = f64::NEG_INFINITY;
                for number in numbers {
                    if number > best {
                        best = number;
                    }
                }
                best
            }
            MathKind::Clamp => {
                let mut iter = numbers.into_iter();
                match (iter.next(), iter.next(), iter.next()) {
                    (Some(min), Some(val), Some(max)) => {
                        let upper = if val < max { val } else { max };
                        if min > upper {
                            min
                        } else {
                            upper
                        }
                    }
                    _ => {
                        return Err(invalid(property, "clamp() requires exactly 3 arguments"));
                    }
                }
            }
            MathKind::Calc => {
                return Err(invalid(
                    property,
                    "expected calc(), min(), max(), or clamp()",
                ));
            }
        };
        return Ok(CalcValue::Number(finite(result, property)?));
    }

    let mut exprs = Vec::with_capacity(values.len());
    for value in values {
        let Some(expr) = value.into_math_expr() else {
            return Err(invalid(
                property,
                format!("cannot mix numbers and lengths in {name}()"),
            ));
        };
        exprs.push(expr);
    }
    let expr = match kind {
        MathKind::Min => MathExpr::Min { args: exprs },
        MathKind::Max => MathExpr::Max { args: exprs },
        MathKind::Clamp => {
            let mut iter = exprs.into_iter();
            match (iter.next(), iter.next(), iter.next()) {
                (Some(min), Some(val), Some(max)) => MathExpr::Clamp {
                    min: Box::new(min),
                    val: Box::new(val),
                    max: Box::new(max),
                },
                _ => return Err(invalid(property, "clamp() requires exactly 3 arguments")),
            }
        }
        MathKind::Calc => {
            return Err(invalid(
                property,
                "expected calc(), min(), max(), or clamp()",
            ));
        }
    };
    math_calc_value(expr, property)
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
            Component::Number(value, _) => {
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
                let Some(kind) = MathKind::from_name(name) else {
                    return Err(unsupported(
                        self.property,
                        format!(
                            "function '{}' is not supported inside calc(); only nested calc(), min(), max(), clamp(), and parentheses are supported",
                            name.to_ascii_lowercase()
                        ),
                    ));
                };
                if self.depth + 1 > MAX_CALC_NESTING {
                    return Err(invalid(
                        self.property,
                        format!("nesting exceeds {MAX_CALC_NESTING} levels"),
                    ));
                }
                self.position += 1;
                match kind {
                    MathKind::Calc => {
                        evaluate_list(inner, self.context, self.property, self.depth + 1)
                    }
                    other => evaluate_math_function(
                        other,
                        inner,
                        self.context,
                        self.property,
                        self.depth + 1,
                    ),
                }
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
        (left, right) => {
            let Some(left_expr) = left.into_math_expr() else {
                return Err(invalid(
                    property,
                    format!("cannot apply '{operator}' to a number and a length or percentage"),
                ));
            };
            let Some(right_expr) = right.into_math_expr() else {
                return Err(invalid(
                    property,
                    format!("cannot apply '{operator}' to a number and a length or percentage"),
                ));
            };
            let expr = if operator == '+' {
                add_simplified(left_expr, right_expr)
            } else {
                add_simplified(left_expr, scale_simplified(right_expr, -1.0))
            };
            math_calc_value(expr, property)
        }
    }
}

fn multiply(left: CalcValue, right: CalcValue, property: &str) -> Result<CalcValue, ValueError> {
    match (left, right) {
        (CalcValue::Number(a), CalcValue::Number(b)) => {
            Ok(CalcValue::Number(finite(a * b, property)?))
        }
        (CalcValue::Number(factor), CalcValue::Length { px, percent })
        | (CalcValue::Length { px, percent }, CalcValue::Number(factor)) => {
            Ok(CalcValue::Length {
                px: finite(px * factor, property)?,
                percent: finite(percent * factor, property)?,
            })
        }
        (CalcValue::Number(factor), CalcValue::Deferred(function))
        | (CalcValue::Deferred(function), CalcValue::Number(factor)) => {
            let expr = scale_simplified(function.to_expr(), factor);
            math_calc_value(expr, property)
        }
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
        (CalcValue::Length { px, percent }, CalcValue::Number(divisor)) => {
            if divisor == 0.0 {
                return Err(invalid(property, "division by zero"));
            }
            Ok(CalcValue::Length {
                px: finite(px / divisor, property)?,
                percent: finite(percent / divisor, property)?,
            })
        }
        (CalcValue::Deferred(function), CalcValue::Number(divisor)) => {
            if divisor == 0.0 {
                return Err(invalid(property, "division by zero"));
            }
            let expr = scale_simplified(function.to_expr(), 1.0 / divisor);
            math_calc_value(expr, property)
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
        CalcValue::Deferred(function) => {
            let expr = scale_simplified(function.to_expr(), -1.0);
            math_calc_value(expr, property)
        }
    }
}

fn is_zero_linear(expr: &MathExpr) -> bool {
    matches!(expr, MathExpr::Linear { px, percent } if *px == 0.0 && *percent == 0.0)
}

fn add_simplified(left: MathExpr, right: MathExpr) -> MathExpr {
    if is_zero_linear(&left) {
        return right;
    }
    if is_zero_linear(&right) {
        return left;
    }
    if let (Some((lp, lc)), Some((rp, rc))) = (as_linear(&left), as_linear(&right)) {
        return linear(lp + rp, lc + rc);
    }
    MathExpr::Add {
        left: Box::new(left),
        right: Box::new(right),
    }
}

fn scale_simplified(expr: MathExpr, factor: f64) -> MathExpr {
    let factor = clean(factor);
    if factor == 1.0 {
        return expr;
    }
    if factor == 0.0 {
        return linear(0.0, 0.0);
    }
    if let Some((px, percent)) = as_linear(&expr) {
        return linear(px * factor, percent * factor);
    }
    if let MathExpr::Scale {
        expr: inner,
        factor: inner_factor,
    } = expr
    {
        return scale_simplified(*inner, inner_factor * factor);
    }
    MathExpr::Scale {
        expr: Box::new(expr),
        factor,
    }
}

fn simplify(expr: MathExpr) -> MathExpr {
    match expr {
        MathExpr::Linear { px, percent } => linear(px, percent),
        MathExpr::Min { args } => simplify_extreme(true, args),
        MathExpr::Max { args } => simplify_extreme(false, args),
        MathExpr::Clamp { min, val, max } => simplify_clamp(*min, *val, *max),
        MathExpr::Add { left, right } => {
            let left = simplify(*left);
            let right = simplify(*right);
            add_simplified(left, right)
        }
        MathExpr::Scale { expr, factor } => {
            let inner = simplify(*expr);
            scale_simplified(inner, factor)
        }
    }
}

fn simplify_extreme(is_min: bool, args: Vec<MathExpr>) -> MathExpr {
    let mut flattened = Vec::new();
    for arg in args {
        match simplify(arg) {
            MathExpr::Min { args: inner } if is_min => flattened.extend(inner),
            MathExpr::Max { args: inner } if !is_min => flattened.extend(inner),
            other => flattened.push(other),
        }
    }
    let mut result: Vec<MathExpr> = Vec::new();
    for arg in flattened {
        if let Some((px, percent)) = as_linear(&arg) {
            let mut redundant = false;
            let mut index = 0;
            while index < result.len() {
                if let Some((existing_px, existing_percent)) = as_linear(&result[index]) {
                    let existing_dominates = if is_min {
                        existing_px <= px && existing_percent <= percent
                    } else {
                        existing_px >= px && existing_percent >= percent
                    };
                    let new_dominates = if is_min {
                        px <= existing_px && percent <= existing_percent
                    } else {
                        px >= existing_px && percent >= existing_percent
                    };
                    if existing_dominates {
                        redundant = true;
                        break;
                    }
                    if new_dominates {
                        result.remove(index);
                        continue;
                    }
                }
                index += 1;
            }
            if !redundant {
                result.push(linear(px, percent));
            }
        } else if !result.iter().any(|existing| existing == &arg) {
            result.push(arg);
        }
    }
    match result.len() {
        0 => linear(0.0, 0.0),
        1 => match result.into_iter().next() {
            Some(expr) => expr,
            None => linear(0.0, 0.0),
        },
        _ => {
            if is_min {
                MathExpr::Min { args: result }
            } else {
                MathExpr::Max { args: result }
            }
        }
    }
}

fn simplify_clamp(min: MathExpr, val: MathExpr, max: MathExpr) -> MathExpr {
    let lo = simplify(min);
    let value = simplify(val);
    let hi = simplify(max);
    if lo == value || lo == hi {
        return lo;
    }
    if value == hi {
        return simplify_extreme(false, vec![lo, hi]);
    }
    if let (Some((lp, lc)), Some((vp, vc)), Some((hp, hc))) =
        (as_linear(&lo), as_linear(&value), as_linear(&hi))
    {
        if lp >= hp && lc >= hc {
            return lo;
        }
        if vp <= lp && vc <= lc {
            return lo;
        }
        if vp >= hp && vc >= hc {
            return simplify_extreme(false, vec![lo, hi]);
        }
        if lp <= vp && lc <= vc && vp <= hp && vc <= hc {
            return value;
        }
    }
    MathExpr::Clamp {
        min: Box::new(lo),
        val: Box::new(value),
        max: Box::new(hi),
    }
}

fn evaluate_expr(expr: &MathExpr, base: f64) -> f64 {
    match expr {
        MathExpr::Linear { px, percent } => {
            if *percent == 0.0 {
                *px
            } else {
                px + base * percent
            }
        }
        MathExpr::Min { args } => {
            let mut best = f64::INFINITY;
            for arg in args {
                let value = evaluate_expr(arg, base);
                if value.is_nan() {
                    return f64::NAN;
                }
                if value < best {
                    best = value;
                }
            }
            best
        }
        MathExpr::Max { args } => {
            let mut best = f64::NEG_INFINITY;
            for arg in args {
                let value = evaluate_expr(arg, base);
                if value.is_nan() {
                    return f64::NAN;
                }
                if value > best {
                    best = value;
                }
            }
            best
        }
        MathExpr::Clamp { min, val, max } => {
            let lo = evaluate_expr(min, base);
            let value = evaluate_expr(val, base);
            let hi = evaluate_expr(max, base);
            if lo.is_nan() || value.is_nan() || hi.is_nan() {
                return f64::NAN;
            }
            let upper = if value < hi { value } else { hi };
            if lo > upper {
                lo
            } else {
                upper
            }
        }
        MathExpr::Add { left, right } => evaluate_expr(left, base) + evaluate_expr(right, base),
        MathExpr::Scale { expr, factor } => evaluate_expr(expr, base) * factor,
    }
}

fn expr_has_percentage(expr: &MathExpr) -> bool {
    match expr {
        MathExpr::Linear { percent, .. } => *percent != 0.0,
        MathExpr::Min { args } | MathExpr::Max { args } => args.iter().any(expr_has_percentage),
        MathExpr::Clamp { min, val, max } => {
            expr_has_percentage(min) || expr_has_percentage(val) || expr_has_percentage(max)
        }
        MathExpr::Add { left, right } => expr_has_percentage(left) || expr_has_percentage(right),
        MathExpr::Scale { expr, .. } => expr_has_percentage(expr),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SignInfo {
    non_negative: bool,
    non_positive: bool,
    zero: bool,
}

impl SignInfo {
    const fn unknown() -> Self {
        Self {
            non_negative: false,
            non_positive: false,
            zero: false,
        }
    }
}

fn sign_min(infos: &[SignInfo]) -> SignInfo {
    if infos.is_empty() {
        return SignInfo::unknown();
    }
    let non_positive = infos.iter().any(|info| info.non_positive);
    let non_negative = infos.iter().all(|info| info.non_negative);
    let zero = non_negative && infos.iter().any(|info| info.zero);
    SignInfo {
        non_negative,
        non_positive,
        zero,
    }
}

fn sign_max(infos: &[SignInfo]) -> SignInfo {
    if infos.is_empty() {
        return SignInfo::unknown();
    }
    let non_negative = infos.iter().any(|info| info.non_negative);
    let non_positive = infos.iter().all(|info| info.non_positive);
    let zero = non_positive && infos.iter().any(|info| info.zero);
    SignInfo {
        non_negative,
        non_positive,
        zero,
    }
}

fn sign_info(expr: &MathExpr) -> SignInfo {
    match expr {
        MathExpr::Linear { px, percent } => SignInfo {
            non_negative: *px >= 0.0 && *percent >= 0.0,
            non_positive: *px <= 0.0 && *percent <= 0.0,
            zero: *px == 0.0 && *percent == 0.0,
        },
        MathExpr::Min { args } => {
            let infos: Vec<SignInfo> = args.iter().map(sign_info).collect();
            sign_min(&infos)
        }
        MathExpr::Max { args } => {
            let infos: Vec<SignInfo> = args.iter().map(sign_info).collect();
            sign_max(&infos)
        }
        MathExpr::Clamp { min, val, max } => {
            let lo = sign_info(min);
            let value = sign_info(val);
            let hi = sign_info(max);
            let inner = sign_min(&[value, hi]);
            sign_max(&[lo, inner])
        }
        MathExpr::Add { left, right } => {
            let left_info = sign_info(left);
            let right_info = sign_info(right);
            SignInfo {
                non_negative: left_info.non_negative && right_info.non_negative,
                non_positive: left_info.non_positive && right_info.non_positive,
                zero: left_info.zero && right_info.zero,
            }
        }
        MathExpr::Scale { expr, factor } => {
            let info = sign_info(expr);
            if *factor == 0.0 {
                SignInfo {
                    non_negative: true,
                    non_positive: true,
                    zero: true,
                }
            } else if *factor > 0.0 {
                info
            } else if *factor < 0.0 {
                SignInfo {
                    non_negative: info.non_positive,
                    non_positive: info.non_negative,
                    zero: info.zero,
                }
            } else {
                SignInfo::unknown()
            }
        }
    }
}

fn css_number(value: f32) -> String {
    if !value.is_finite() || value == 0.0 {
        "0".to_owned()
    } else {
        format!("{value}")
    }
}

fn css_px(value: f64) -> String {
    format!("{}px", css_number(value as f32))
}

fn css_percent(percent: f64) -> String {
    format!("{}%", css_number((percent as f32) * 100.0))
}

fn format_linear_sum(px: f64, percent: f64) -> String {
    if percent == 0.0 {
        return css_px(px);
    }
    if px == 0.0 {
        return css_percent(percent);
    }
    if percent < 0.0 {
        format!("{} - {}", css_px(px), css_percent(-percent))
    } else {
        format!("{} + {}", css_px(px), css_percent(percent))
    }
}

fn format_term(expr: &MathExpr) -> String {
    match expr {
        MathExpr::Min { .. } | MathExpr::Max { .. } | MathExpr::Clamp { .. } => {
            format_function(expr)
        }
        MathExpr::Linear { px, percent } => {
            if *px == 0.0 || *percent == 0.0 {
                format_linear_sum(*px, *percent)
            } else {
                format!("({})", format_linear_sum(*px, *percent))
            }
        }
        MathExpr::Add { .. } | MathExpr::Scale { .. } => {
            format!("({})", format_sum(expr))
        }
    }
}

fn format_sum(expr: &MathExpr) -> String {
    match expr {
        MathExpr::Linear { px, percent } => format_linear_sum(*px, *percent),
        MathExpr::Min { .. } | MathExpr::Max { .. } | MathExpr::Clamp { .. } => {
            format_function(expr)
        }
        MathExpr::Add { left, right } => {
            format!("{} + {}", format_term(left), format_term(right))
        }
        MathExpr::Scale { expr, factor } => {
            format!("{} * {}", css_number(*factor as f32), format_term(expr))
        }
    }
}

fn format_function(expr: &MathExpr) -> String {
    match expr {
        MathExpr::Min { args } => {
            let args: Vec<String> = args.iter().map(format_sum).collect();
            format!("min({})", args.join(", "))
        }
        MathExpr::Max { args } => {
            let args: Vec<String> = args.iter().map(format_sum).collect();
            format!("max({})", args.join(", "))
        }
        MathExpr::Clamp { min, val, max } => format!(
            "clamp({}, {}, {})",
            format_sum(min),
            format_sum(val),
            format_sum(max)
        ),
        _ => format_sum(expr),
    }
}

fn format_math_css(expr: &MathExpr) -> String {
    match expr {
        MathExpr::Min { .. } | MathExpr::Max { .. } | MathExpr::Clamp { .. } => {
            format_function(expr)
        }
        MathExpr::Linear { px, percent } => {
            if *px == 0.0 || *percent == 0.0 {
                format_linear_sum(*px, *percent)
            } else {
                format!("calc({})", format_linear_sum(*px, *percent))
            }
        }
        MathExpr::Add { .. } | MathExpr::Scale { .. } => {
            format!("calc({})", format_sum(expr))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        evaluate, is_math_function, CalcContext, CalcValue, MAX_CALC_NESTING,
        MAX_CALC_UNARY_DEPTH,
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
        assert!(
            is_math_function(&trimmed[0]),
            "expected math function for {expression}"
        );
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
                    (px - expected_px).abs() < 0.001
                        && (percent - expected_percent).abs() < 0.001,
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
        assert_px("calc(min(1, 2) * 10px)", 10.0);
        assert_px("calc(max(1, 2) * 10px)", 20.0);
        assert_px("calc(clamp(1, 5, 3) * 10px)", 30.0);
    }

    #[test]
    fn evaluates_min_max_and_clamp_against_layout_base() {
        let min = dimension("min(50%, 200px)").expect("min");
        assert_eq!(min.resolve(100.0), Some(50.0));
        assert_eq!(min.resolve(500.0), Some(200.0));
        let max = dimension("max(50%, 200px)").expect("max");
        assert_eq!(max.resolve(100.0), Some(200.0));
        assert_eq!(max.resolve(500.0), Some(250.0));
        let clamp = dimension("clamp(10px, 50%, 100px)").expect("clamp");
        assert_eq!(clamp.resolve(0.0), Some(10.0));
        assert_eq!(clamp.resolve(100.0), Some(50.0));
        assert_eq!(clamp.resolve(500.0), Some(100.0));
        let nested = dimension("min(max(10px, 20%), 50%)").expect("nested");
        assert_eq!(nested.resolve(100.0), Some(20.0));
        assert_eq!(nested.resolve(1000.0), Some(200.0));
        let added = dimension("calc(min(50%, 200px) + 10px)").expect("added");
        assert_eq!(added.resolve(100.0), Some(60.0));
        assert_eq!(added.resolve(500.0), Some(210.0));
        let scaled = dimension("calc(2 * min(50%, 200px))").expect("scaled");
        assert_eq!(scaled.resolve(100.0), Some(100.0));
        assert_eq!(scaled.resolve(500.0), Some(400.0));
        let negated = dimension("calc(-(min(50%, 200px)))").expect("negated");
        assert_eq!(negated.resolve(100.0), Some(-50.0));
    }

    #[test]
    fn collapses_exact_math_to_existing_dimensions() {
        assert_px("min(10px, 20px)", 10.0);
        assert_px("max(10px, 20px)", 20.0);
        assert_px("clamp(10px, 20px, 30px)", 20.0);
        assert_px("clamp(10px, 5px, 30px)", 10.0);
        assert_px("clamp(30px, 50px, 10px)", 30.0);
        assert_calc("min(10px + 5%, 20px + 5%)", 10.0, 0.05);
        assert_calc("max(10px + 5%, 20px + 5%)", 20.0, 0.05);
        assert_calc("min(10px + 5%, 10px + 5%)", 10.0, 0.05);
        match dimension("max(10%, 20%)") {
            Ok(Dimension::Percent(fraction)) => assert!((fraction - 0.2).abs() < 0.0001),
            other => panic!("expected 20%, got {other:?}"),
        }
    }

    #[test]
    fn formats_canonical_math_css() {
        assert_eq!(
            dimension("min(50%, 200px)").expect("min").math_css(),
            Some("min(50%, 200px)".to_owned())
        );
        assert_eq!(
            dimension("clamp(10px, 50%, 100px)")
                .expect("clamp")
                .math_css(),
            Some("clamp(10px, 50%, 100px)".to_owned())
        );
    }

    #[test]
    fn rejects_mixed_number_and_length_math_arguments() {
        for expression in [
            "min(1px, 2)",
            "max(1, 2px)",
            "clamp(1px, 2, 3px)",
            "calc(min(50%, 2px) + 1)",
        ] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}: {error}");
            assert!(error.message.contains("calc() in width"), "{error}");
        }
    }

    #[test]
    fn rejects_invalid_math_arity_and_arguments() {
        for expression in [
            "min()",
            "max()",
            "min(1px, )",
            "min(1px,, 2px)",
            "clamp()",
            "clamp(1px)",
            "clamp(1px, 2px)",
            "clamp(1px, 2px, 3px, 4px)",
            "clamp(1px, 2px, )",
        ] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{expression}: {error}");
            assert!(error.message.contains("calc() in width"), "{error}");
        }
    }

    #[test]
    fn rejects_division_by_zero_and_invalid_division() {
        for expression in [
            "calc(10px / 0)",
            "calc(10px / (2 - 2))",
            "calc(1 / 0)",
            "calc(min(50%, 200px) / 0)",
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
        assert!(error
            .message
            .contains("expected a length or percentage"));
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
            "calc(env(safe-area-inset-top))",
            "calc(attr(data-x px))",
            "calc(var(--x))",
            "min(1px, env(safe-area-inset-top))",
            "max(1px, var(--x))",
            "clamp(1px, 2px, attr(data-x px))",
        ] {
            let error = eval(expression).expect_err(expression);
            assert_eq!(error.kind, ValueErrorKind::Unsupported, "{expression}");
            assert!(error.message.contains("function"), "{error}");
        }
    }

    #[test]
    fn classifies_math_signs_for_non_negative_properties() {
        assert!(!dimension("min(50%, 200px)")
            .expect("min")
            .is_definitely_negative());
        assert!(!dimension("max(50%, 200px)")
            .expect("max")
            .is_definitely_negative());
        assert!(dimension("min(-10px, 5%)")
            .expect("neg min")
            .is_definitely_negative());
        assert!(dimension("max(-10px, -5%)")
            .expect("neg max")
            .is_definitely_negative());
        assert!(!dimension("max(-10px, 5%)")
            .expect("mixed max")
            .is_definitely_negative());
        assert!(dimension("clamp(-30px, -20px, -10px)")
            .expect("neg clamp")
            .is_definitely_negative());
        assert!(!dimension("clamp(-10px, 5%, 20px)")
            .expect("mixed clamp")
            .is_definitely_negative());
        assert!(!dimension("clamp(10px, -5%, 20px)")
            .expect("bounded clamp")
            .is_definitely_negative());
    }

    #[test]
    fn rejects_non_finite_and_overflowing_results() {
        for expression in [
            "calc(1e38px * 1e38)",
            "calc(3e38px + 3e38px)",
            "calc(1e38px * 10)",
            "min(1e38px * 10, 50%)",
        ] {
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

        let mut expression = "1px".to_owned();
        for _ in 0..=MAX_CALC_NESTING {
            expression = format!("min({expression}, 2px)");
        }
        let error = eval(&expression).expect_err("too deeply nested math");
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
        let expression = format!("calc({}10px)", "- ".repeat(MAX_CALC_UNARY_DEPTH));
        assert_px(&expression, 10.0);
    }
}