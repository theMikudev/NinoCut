//! Type checking and lowering of the effect DSL.

use super::ast::{BinaryOp, Expr, ExprKind, Shader, Stmt, UnaryOp};
use super::DslError;
use crate::metadata::EffectParam;

pub const MAX_LOCALS: usize = 128;

/// Fully type-checked shader program.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedShader {
    pub statements: Vec<TypedStmt>,
    pub locals: usize,
}

/// Type-checked statement.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedStmt {
    Let { local: usize, expr: TypedExpr },
    Assign { target: AssignTarget, expr: TypedExpr },
}

/// Assignment destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssignTarget {
    Local(usize),
    Channel(u8),
}

/// Expression type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprType {
    Float,
    Bool,
}

impl ExprType {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Float => "float",
            Self::Bool => "bool",
        }
    }
}

/// Type-checked expression.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedExpr {
    pub kind: TypedExprKind,
    pub ty: ExprType,
}

/// Expression forms with resolved variables, params, and builtins.
#[derive(Debug, Clone, PartialEq)]
pub enum TypedExprKind {
    Number(f32),
    ReadVar(VarRef),
    Param {
        offset: usize,
        default: f32,
    },
    Sample {
        channel: u8,
        dx: Box<TypedExpr>,
        dy: Box<TypedExpr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<TypedExpr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<TypedExpr>,
        right: Box<TypedExpr>,
    },
    Ternary {
        condition: Box<TypedExpr>,
        then_expr: Box<TypedExpr>,
        else_expr: Box<TypedExpr>,
    },
    Call {
        func: BuiltinFn,
        args: Vec<TypedExpr>,
    },
}

/// Built-in variable reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarRef {
    Channel(u8),
    X,
    Y,
    Width,
    Height,
    Local(usize),
}

/// Float built-in functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinFn {
    Abs,
    Min,
    Max,
    Clamp,
    Mix,
    Floor,
    Ceil,
    Round,
    Sqrt,
}

impl BuiltinFn {
    #[must_use]
    pub const fn arity(self) -> usize {
        match self {
            Self::Abs | Self::Floor | Self::Ceil | Self::Round | Self::Sqrt => 1,
            Self::Min | Self::Max => 2,
            Self::Clamp | Self::Mix => 3,
        }
    }
}

fn builtin_function(name: &str) -> Option<BuiltinFn> {
    match name {
        "abs" => Some(BuiltinFn::Abs),
        "min" => Some(BuiltinFn::Min),
        "max" => Some(BuiltinFn::Max),
        "clamp" => Some(BuiltinFn::Clamp),
        "mix" => Some(BuiltinFn::Mix),
        "floor" => Some(BuiltinFn::Floor),
        "ceil" => Some(BuiltinFn::Ceil),
        "round" => Some(BuiltinFn::Round),
        "sqrt" => Some(BuiltinFn::Sqrt),
        _ => None,
    }
}

fn builtin_var(name: &str) -> Option<VarRef> {
    match name {
        "r" => Some(VarRef::Channel(0)),
        "g" => Some(VarRef::Channel(1)),
        "b" => Some(VarRef::Channel(2)),
        "a" => Some(VarRef::Channel(3)),
        "x" => Some(VarRef::X),
        "y" => Some(VarRef::Y),
        "width" => Some(VarRef::Width),
        "height" => Some(VarRef::Height),
        _ => None,
    }
}

fn sample_channel(name: &str) -> Option<u8> {
    match name {
        "sample_r" => Some(0),
        "sample_g" => Some(1),
        "sample_b" => Some(2),
        "sample_a" => Some(3),
        _ => None,
    }
}

/// Type-checks a parsed shader against the declared parameters.
pub fn typecheck(shader: &Shader, params: &[EffectParam]) -> Result<TypedShader, DslError> {
    let mut checker = TypeChecker {
        params,
        locals: Vec::new(),
    };
    let mut statements = Vec::with_capacity(shader.statements.len());
    for statement in &shader.statements {
        statements.push(checker.check_statement(statement)?);
    }
    Ok(TypedShader {
        statements,
        locals: checker.locals.len(),
    })
}

struct TypeChecker<'a> {
    params: &'a [EffectParam],
    locals: Vec<String>,
}

impl TypeChecker<'_> {
    fn local_index(&self, name: &str) -> Option<usize> {
        self.locals
            .iter()
            .position(|existing| existing == name)
    }

    fn check_statement(&mut self, statement: &Stmt) -> Result<TypedStmt, DslError> {
        match statement {
            Stmt::Let {
                name,
                name_line,
                name_column,
                expr,
                ..
            } => {
                if builtin_var(name).is_some() {
                    return Err(DslError::new(
                        format!("cannot declare local `{name}`: name is a built-in variable"),
                        *name_line,
                        *name_column,
                    ));
                }
                if self.local_index(name).is_some() {
                    return Err(DslError::new(
                        format!("local `{name}` is already declared"),
                        *name_line,
                        *name_column,
                    ));
                }
                if self.locals.len() >= MAX_LOCALS {
                    return Err(DslError::new(
                        format!(
                            "shader has more than {MAX_LOCALS} locals (limit is {MAX_LOCALS})"
                        ),
                        *name_line,
                        *name_column,
                    ));
                }
                let checked = self.check_expr(expr)?;
                if checked.ty != ExprType::Float {
                    return Err(DslError::new(
                        format!(
                            "`let {name}` initializer must be a float, found {}",
                            checked.ty.name()
                        ),
                        expr.line,
                        expr.column,
                    ));
                }
                let local = self.locals.len();
                self.locals.push(name.clone());
                Ok(TypedStmt::Let {
                    local,
                    expr: checked,
                })
            }
            Stmt::Assign {
                name,
                name_line,
                name_column,
                expr,
                ..
            } => {
                let target = if let Some(var) = builtin_var(name) {
                    match var {
                        VarRef::Channel(channel) => AssignTarget::Channel(channel),
                        VarRef::X | VarRef::Y | VarRef::Width | VarRef::Height => {
                            return Err(DslError::new(
                                format!("cannot assign to read-only built-in `{name}`"),
                                *name_line,
                                *name_column,
                            ));
                        }
                        VarRef::Local(_) => {
                            return Err(DslError::new(
                                format!("unknown variable `{name}`"),
                                *name_line,
                                *name_column,
                            ));
                        }
                    }
                } else if let Some(local) = self.local_index(name) {
                    AssignTarget::Local(local)
                } else {
                    return Err(DslError::new(
                        format!(
                            "unknown variable `{name}`; declare it with `let` before assigning"
                        ),
                        *name_line,
                        *name_column,
                    ));
                };
                let checked = self.check_expr(expr)?;
                if checked.ty != ExprType::Float {
                    return Err(DslError::new(
                        format!("assignment value must be a float, found {}", checked.ty.name()),
                        expr.line,
                        expr.column,
                    ));
                }
                Ok(TypedStmt::Assign {
                    target,
                    expr: checked,
                })
            }
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Result<TypedExpr, DslError> {
        match &expr.kind {
            ExprKind::Number(value) => Ok(TypedExpr {
                kind: TypedExprKind::Number(*value),
                ty: ExprType::Float,
            }),
            ExprKind::Var(name) => {
                if let Some(var) = builtin_var(name) {
                    return Ok(TypedExpr {
                        kind: TypedExprKind::ReadVar(var),
                        ty: ExprType::Float,
                    });
                }
                if let Some(local) = self.local_index(name) {
                    return Ok(TypedExpr {
                        kind: TypedExprKind::ReadVar(VarRef::Local(local)),
                        ty: ExprType::Float,
                    });
                }
                Err(DslError::new(
                    format!("unknown variable `{name}`"),
                    expr.line,
                    expr.column,
                ))
            }
            ExprKind::Param(name) => {
                let index = self
                    .params
                    .iter()
                    .position(|param| param.name == *name)
                    .ok_or_else(|| {
                        DslError::new(
                            format!(
                                "unknown parameter `{name}`; declare it in effect.params in marketplace.json"
                            ),
                            expr.line,
                            expr.column,
                        )
                    })?;
                let param = self.params.get(index).ok_or_else(|| {
                    DslError::new("internal parameter resolution error", expr.line, expr.column)
                })?;
                Ok(TypedExpr {
                    kind: TypedExprKind::Param {
                        offset: index.saturating_mul(4),
                        default: param.default,
                    },
                    ty: ExprType::Float,
                })
            }
            ExprKind::Call { name, args } => {
                if let Some(channel) = sample_channel(name) {
                    if args.len() != 2 {
                        return Err(DslError::new(
                            format!(
                                "`{name}` expects 2 arguments (dx, dy), found {}",
                                args.len()
                            ),
                            expr.line,
                            expr.column,
                        ));
                    }
                    let dx = self.check_float_arg(name, &args, 0)?;
                    let dy = self.check_float_arg(name, &args, 1)?;
                    return Ok(TypedExpr {
                        kind: TypedExprKind::Sample {
                            channel,
                            dx: Box::new(dx),
                            dy: Box::new(dy),
                        },
                        ty: ExprType::Float,
                    });
                }
                let Some(func) = builtin_function(name) else {
                    return Err(DslError::new(
                        format!(
                            "unknown function `{name}`; supported functions are param, sample_r, sample_g, sample_b, sample_a, abs, min, max, clamp, mix, floor, ceil, round, sqrt"
                        ),
                        expr.line,
                        expr.column,
                    ));
                };
                let expected = func.arity();
                if args.len() != expected {
                    return Err(DslError::new(
                        format!(
                            "`{name}` expects {expected} argument{}, found {}",
                            if expected == 1 { "" } else { "s" },
                            args.len()
                        ),
                        expr.line,
                        expr.column,
                    ));
                }
                let mut checked_args = Vec::with_capacity(args.len());
                for index in 0..args.len() {
                    checked_args.push(self.check_float_arg(name, args, index)?);
                }
                Ok(TypedExpr {
                    kind: TypedExprKind::Call {
                        func,
                        args: checked_args,
                    },
                    ty: ExprType::Float,
                })
            }
            ExprKind::Unary { op, operand } => match op {
                UnaryOp::Neg => {
                    let checked = self.check_expr(operand)?;
                    if checked.ty != ExprType::Float {
                        return Err(DslError::new(
                            format!(
                                "unary `-` requires a float operand, found {}",
                                checked.ty.name()
                            ),
                            operand.line,
                            operand.column,
                        ));
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::Unary {
                            op: *op,
                            operand: Box::new(checked),
                        },
                        ty: ExprType::Float,
                    })
                }
                UnaryOp::Not => {
                    let checked = self.check_expr(operand)?;
                    if checked.ty != ExprType::Bool {
                        return Err(DslError::new(
                            format!(
                                "`!` requires a bool operand, found {}",
                                checked.ty.name()
                            ),
                            operand.line,
                            operand.column,
                        ));
                    }
                    Ok(TypedExpr {
                        kind: TypedExprKind::Unary {
                            op: *op,
                            operand: Box::new(checked),
                        },
                        ty: ExprType::Bool,
                    })
                }
            },
            ExprKind::Binary { op, left, right } => {
                let left_checked = self.check_expr(left)?;
                let right_checked = self.check_expr(right)?;
                match op {
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Rem => {
                        if left_checked.ty != ExprType::Float {
                            return Err(DslError::new(
                                format!(
                                    "operator `{}` requires float operands, found {}",
                                    op.symbol(),
                                    left_checked.ty.name()
                                ),
                                left.line,
                                left.column,
                            ));
                        }
                        if right_checked.ty != ExprType::Float {
                            return Err(DslError::new(
                                format!(
                                    "operator `{}` requires float operands, found {}",
                                    op.symbol(),
                                    right_checked.ty.name()
                                ),
                                right.line,
                                right.column,
                            ));
                        }
                        Ok(TypedExpr {
                            kind: TypedExprKind::Binary {
                                op: *op,
                                left: Box::new(left_checked),
                                right: Box::new(right_checked),
                            },
                            ty: ExprType::Float,
                        })
                    }
                    BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::Eq
                    | BinaryOp::Ne => {
                        if left_checked.ty != ExprType::Float {
                            return Err(DslError::new(
                                format!(
                                    "comparison `{}` requires float operands, found {}",
                                    op.symbol(),
                                    left_checked.ty.name()
                                ),
                                left.line,
                                left.column,
                            ));
                        }
                        if right_checked.ty != ExprType::Float {
                            return Err(DslError::new(
                                format!(
                                    "comparison `{}` requires float operands, found {}",
                                    op.symbol(),
                                    right_checked.ty.name()
                                ),
                                right.line,
                                right.column,
                            ));
                        }
                        Ok(TypedExpr {
                            kind: TypedExprKind::Binary {
                                op: *op,
                                left: Box::new(left_checked),
                                right: Box::new(right_checked),
                            },
                            ty: ExprType::Bool,
                        })
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        if left_checked.ty != ExprType::Bool {
                            return Err(DslError::new(
                                format!(
                                    "`{}` requires bool operands, found {}",
                                    op.symbol(),
                                    left_checked.ty.name()
                                ),
                                left.line,
                                left.column,
                            ));
                        }
                        if right_checked.ty != ExprType::Bool {
                            return Err(DslError::new(
                                format!(
                                    "`{}` requires bool operands, found {}",
                                    op.symbol(),
                                    right_checked.ty.name()
                                ),
                                right.line,
                                right.column,
                            ));
                        }
                        Ok(TypedExpr {
                            kind: TypedExprKind::Binary {
                                op: *op,
                                left: Box::new(left_checked),
                                right: Box::new(right_checked),
                            },
                            ty: ExprType::Bool,
                        })
                    }
                }
            }
            ExprKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => {
                let condition_checked = self.check_expr(condition)?;
                if condition_checked.ty != ExprType::Bool {
                    return Err(DslError::new(
                        format!(
                            "ternary condition must be a bool, found {}",
                            condition_checked.ty.name()
                        ),
                        condition.line,
                        condition.column,
                    ));
                }
                let then_checked = self.check_expr(then_expr)?;
                if then_checked.ty != ExprType::Float {
                    return Err(DslError::new(
                        format!(
                            "ternary branches must be floats, found {}",
                            then_checked.ty.name()
                        ),
                        then_expr.line,
                        then_expr.column,
                    ));
                }
                let else_checked = self.check_expr(else_expr)?;
                if else_checked.ty != ExprType::Float {
                    return Err(DslError::new(
                        format!(
                            "ternary branches must be floats, found {}",
                            else_checked.ty.name()
                        ),
                        else_expr.line,
                        else_expr.column,
                    ));
                }
                Ok(TypedExpr {
                    kind: TypedExprKind::Ternary {
                        condition: Box::new(condition_checked),
                        then_expr: Box::new(then_checked),
                        else_expr: Box::new(else_checked),
                    },
                    ty: ExprType::Float,
                })
            }
        }
    }

    fn check_float_arg(
        &mut self,
        function: &str,
        args: &[Expr],
        index: usize,
    ) -> Result<TypedExpr, DslError> {
        let Some(arg) = args.get(index) else {
            return Err(DslError::new(
                format!("internal argument resolution error for `{function}`"),
                1,
                1,
            ));
        };
        let checked = self.check_expr(arg)?;
        if checked.ty != ExprType::Float {
            return Err(DslError::new(
                format!(
                    "`{function}` argument {} must be a float, found {}",
                    index.saturating_add(1),
                    checked.ty.name()
                ),
                arg.line,
                arg.column,
            ));
        }
        Ok(checked)
    }
}

#[cfg(test)]
mod tests {
    use super::{typecheck, MAX_LOCALS};
    use crate::dsl::parser::parse_shader;
    use crate::metadata::EffectParam;

    fn params() -> Vec<EffectParam> {
        vec![EffectParam {
            name: "brightness".to_string(),
            default: 0.0,
            min: Some(-1.0),
            max: Some(1.0),
            description: String::new(),
            kind: crate::metadata::ParamKind::Float,
            default_value: crate::metadata::ParamValue::Float(0.0),
            label: String::new(),
            group: String::new(),
            unit: String::new(),
            ui: String::new(),
            animatable: true,
            options: Vec::new(),
        }]
    }

    fn check(source: &str) -> Result<super::TypedShader, crate::dsl::DslError> {
        let shader = parse_shader(source)?;
        typecheck(&shader, &params())
    }

    #[test]
    fn accepts_well_typed_shader() {
        let typed = check(
            "shader { let gain = param(\"brightness\"); r = clamp((r - 0.5) * 2.0 + gain, 0.0, 1.0); g = x > y ? sample_g(1.0, 0.0) : mix(g, gain, 0.5); a = width > 0.0 && !(height < 1.0) ? 1.0 : 0.0; }",
        )
        .unwrap();
        assert_eq!(typed.locals, 1);
        assert_eq!(typed.statements.len(), 4);
    }

    #[test]
    fn rejects_type_errors() {
        let cases = [
            ("shader { r = foo; }", "unknown variable"),
            ("shader { foo = 1.0; }", "unknown variable"),
            ("shader { x = 1.0; }", "read-only"),
            ("shader { width = 1.0; }", "read-only"),
            ("shader { let r = 1.0; }", "built-in"),
            ("shader { let q = 1.0; let q = 2.0; }", "already declared"),
            ("shader { let a = 1.0; }", "built-in"),
            ("shader { r = 1.0; q = 2.0; }", "unknown variable"),
            ("shader { r = param(\"missing\"); }", "unknown parameter"),
            ("shader { r = sin(1.0); }", "unknown function"),
            ("shader { r = min(1.0); }", "expects 2 arguments"),
            ("shader { r = clamp(1.0, 2.0); }", "expects 3 arguments"),
            ("shader { r = abs(1.0 < 2.0); }", "must be a float"),
            ("shader { r = 1.0 < 2.0; }", "assignment value must be a float"),
            ("shader { let flag = 1.0 < 2.0; }", "initializer must be a float"),
            ("shader { r = 1.0 ? 2.0 : 3.0; }", "condition must be a bool"),
            ("shader { r = 1.0 < 2.0 ? 1.0 < 2.0 : 3.0; }", "branches must be floats"),
            ("shader { r = (1.0 < 2.0) < 3.0 ? 1.0 : 0.0; }", "comparison"),
            ("shader { r = (1.0 && 2.0) ? 1.0 : 0.0; }", "requires bool"),
            ("shader { r = !1.0 ? 1.0 : 0.0; }", "bool operand"),
            ("shader { r = -! (1.0 < 2.0) ? 1.0 : 0.0; }", "float operand"),
            ("shader { r = (1.0 < 2.0) + 1.0; }", "float operands"),
            ("shader { let q = 1.0; q = 1.0 < 2.0; }", "assignment value must be a float"),
            ("shader { r = sample_r(1.0); }", "expects 2 arguments"),
            ("shader { r = stats_r(1.0, 2.0); }", "unknown function"),
        ];
        for (source, expected) in cases {
            let error = check(source).unwrap_err();
            assert!(
                error.message.contains(expected),
                "source: {source}\nerror: {} (expected substring: {expected})",
                error.message
            );
        }
    }

    #[test]
    fn enforces_local_limit() {
        let mut body = String::new();
        for index in 0..=MAX_LOCALS {
            body.push_str(&format!("let v{index} = 1.0; "));
        }
        let source = format!("shader {{ {body} r = 1.0; }}");
        let error = check(&source).unwrap_err();
        assert!(error.message.contains("128"));
    }

    #[test]
    fn rejects_use_before_declaration() {
        let error = check("shader { r = q; let q = 2.0; }").unwrap_err();
        assert!(error.message.contains("unknown variable"));
        let error = check("shader { let q = q; }").unwrap_err();
        assert!(error.message.contains("unknown variable"));
    }
}
