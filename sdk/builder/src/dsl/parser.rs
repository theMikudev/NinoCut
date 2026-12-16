//! Recursive-descent parser for the effect DSL.

use super::ast::{BinaryOp, Expr, ExprKind, Shader, Stmt, UnaryOp};
use super::lexer::{tokenize, Token, TokenKind};
use super::DslError;

pub const MAX_STATEMENTS: usize = 1024;
pub const MAX_EXPRESSION_DEPTH: usize = 64;

/// Parses and validates shader syntax. Semantic checks happen in `typecheck`.
pub fn parse_shader(source: &str) -> Result<Shader, DslError> {
    let tokens = tokenize(source)?;
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    depth: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            index: 0,
            depth: 0,
        }
    }

    fn current_kind(&self) -> TokenKind {
        self.tokens
            .get(self.index)
            .map(|token| token.kind.clone())
            .unwrap_or(TokenKind::Eof)
    }

    fn current_position(&self) -> (usize, usize) {
        self.tokens
            .get(self.index)
            .map(|token| (token.line, token.column))
            .unwrap_or((1, 1))
    }

    fn bump(&mut self) -> Token {
        let token = self
            .tokens
            .get(self.index)
            .cloned()
            .unwrap_or(Token {
                kind: TokenKind::Eof,
                line: 1,
                column: 1,
            });
        if self.index.saturating_add(1) < self.tokens.len() {
            self.index = self.index.saturating_add(1);
        }
        token
    }

    fn expect(&mut self, expected: TokenKind, description: &str) -> Result<Token, DslError> {
        let current = self.tokens.get(self.index).cloned();
        let matches_expected = current
            .as_ref()
            .is_some_and(|token| token.kind == expected);
        if matches_expected {
            Ok(self.bump())
        } else {
            let found = current
                .map(|token| token.kind.describe())
                .unwrap_or_else(|| "end of file".to_string());
            let (line, column) = self.current_position();
            Err(DslError::new(
                format!("expected {description}, found {found}"),
                line,
                column,
            ))
        }
    }

    fn expect_identifier(
        &mut self,
        description: &str,
    ) -> Result<(String, usize, usize), DslError> {
        let (line, column) = self.current_position();
        match self.current_kind() {
            TokenKind::Ident(name) => {
                self.bump();
                Ok((name, line, column))
            }
            other => Err(DslError::new(
                format!("expected {description}, found {}", other.describe()),
                line,
                column,
            )),
        }
    }

    fn parse_program(&mut self) -> Result<Shader, DslError> {
        if !matches!(self.current_kind(), TokenKind::Shader) {
            let (line, column) = self.current_position();
            let found = self.current_kind().describe();
            return Err(DslError::new(
                format!("expected `shader {{ ... }}`, found {found}"),
                line,
                column,
            ));
        }
        self.bump();
        self.expect(TokenKind::LBrace, "`{` after `shader`")?;

        let mut statements = Vec::new();
        loop {
            match self.current_kind() {
                TokenKind::RBrace => {
                    self.bump();
                    break;
                }
                TokenKind::Eof => {
                    let (line, column) = self.current_position();
                    return Err(DslError::new(
                        "unexpected end of file; expected `}` to close `shader`",
                        line,
                        column,
                    ));
                }
                _ => {
                    if statements.len() >= MAX_STATEMENTS {
                        let (line, column) = self.current_position();
                        return Err(DslError::new(
                            format!(
                                "shader has more than {MAX_STATEMENTS} statements (limit is {MAX_STATEMENTS})"
                            ),
                            line,
                            column,
                        ));
                    }
                    statements.push(self.parse_statement()?);
                }
            }
        }

        match self.current_kind() {
            TokenKind::Eof => Ok(Shader { statements }),
            TokenKind::Shader => {
                let (line, column) = self.current_position();
                Err(DslError::new(
                    "only one `shader { ... }` block is allowed",
                    line,
                    column,
                ))
            }
            other => {
                let (line, column) = self.current_position();
                Err(DslError::new(
                    format!("unexpected {} after `shader` block", other.describe()),
                    line,
                    column,
                ))
            }
        }
    }

    fn parse_statement(&mut self) -> Result<Stmt, DslError> {
        let (line, column) = self.current_position();
        match self.current_kind() {
            TokenKind::Let => {
                self.bump();
                let (name, name_line, name_column) =
                    self.expect_identifier("variable name after `let`")?;
                self.expect(TokenKind::Equal, "`=` after variable name")?;
                let expr = self.parse_expr()?;
                self.expect(TokenKind::Semicolon, "`;` after `let` statement")?;
                Ok(Stmt::Let {
                    name,
                    name_line,
                    name_column,
                    expr,
                    line,
                    column,
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                self.expect(TokenKind::Equal, "`=` after assignment target")?;
                let expr = self.parse_expr()?;
                self.expect(TokenKind::Semicolon, "`;` after assignment")?;
                Ok(Stmt::Assign {
                    name,
                    name_line: line,
                    name_column: column,
                    expr,
                    line,
                    column,
                })
            }
            other => Err(DslError::new(
                format!(
                    "expected statement (`let name = ...;` or `name = ...;`), found {}",
                    other.describe()
                ),
                line,
                column,
            )),
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, DslError> {
        let (line, column) = self.current_position();
        if self.depth >= MAX_EXPRESSION_DEPTH {
            return Err(DslError::new(
                format!("expression nesting exceeds limit of {MAX_EXPRESSION_DEPTH}"),
                line,
                column,
            ));
        }
        self.depth = self.depth.saturating_add(1);
        let result = self.parse_ternary();
        self.depth = self.depth.saturating_sub(1);
        result
    }

    fn parse_ternary(&mut self) -> Result<Expr, DslError> {
        let condition = self.parse_or()?;
        if matches!(self.current_kind(), TokenKind::Question) {
            let (line, column) = self.current_position();
            self.bump();
            let then_expr = self.parse_expr()?;
            self.expect(TokenKind::Colon, "`:` in ternary expression")?;
            let else_expr = self.parse_expr()?;
            Ok(Expr {
                kind: ExprKind::Ternary {
                    condition: Box::new(condition),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                },
                line,
                column,
            })
        } else {
            Ok(condition)
        }
    }

    fn parse_or(&mut self) -> Result<Expr, DslError> {
        let mut left = self.parse_and()?;
        loop {
            let (line, column) = self.current_position();
            let op = match self.current_kind() {
                TokenKind::OrOr => BinaryOp::Or,
                _ => break,
            };
            self.bump();
            let right = self.parse_and()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line,
                column,
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, DslError> {
        let mut left = self.parse_equality()?;
        loop {
            let (line, column) = self.current_position();
            let op = match self.current_kind() {
                TokenKind::AndAnd => BinaryOp::And,
                _ => break,
            };
            self.bump();
            let right = self.parse_equality()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line,
                column,
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, DslError> {
        let mut left = self.parse_relational()?;
        loop {
            let (line, column) = self.current_position();
            let op = match self.current_kind() {
                TokenKind::EqualEq => BinaryOp::Eq,
                TokenKind::BangEq => BinaryOp::Ne,
                _ => break,
            };
            self.bump();
            let right = self.parse_relational()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line,
                column,
            };
        }
        Ok(left)
    }

    fn parse_relational(&mut self) -> Result<Expr, DslError> {
        let mut left = self.parse_additive()?;
        loop {
            let (line, column) = self.current_position();
            let op = match self.current_kind() {
                TokenKind::Less => BinaryOp::Lt,
                TokenKind::LessEq => BinaryOp::Le,
                TokenKind::Greater => BinaryOp::Gt,
                TokenKind::GreaterEq => BinaryOp::Ge,
                _ => break,
            };
            self.bump();
            let right = self.parse_additive()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line,
                column,
            };
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, DslError> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let (line, column) = self.current_position();
            let op = match self.current_kind() {
                TokenKind::Plus => BinaryOp::Add,
                TokenKind::Minus => BinaryOp::Sub,
                _ => break,
            };
            self.bump();
            let right = self.parse_multiplicative()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line,
                column,
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, DslError> {
        let mut left = self.parse_unary()?;
        loop {
            let (line, column) = self.current_position();
            let op = match self.current_kind() {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Rem,
                _ => break,
            };
            self.bump();
            let right = self.parse_unary()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                line,
                column,
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, DslError> {
        let (line, column) = self.current_position();
        let op = match self.current_kind() {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Bang => UnaryOp::Not,
            _ => return self.parse_primary(),
        };
        if self.depth >= MAX_EXPRESSION_DEPTH {
            return Err(DslError::new(
                format!("expression nesting exceeds limit of {MAX_EXPRESSION_DEPTH}"),
                line,
                column,
            ));
        }
        self.depth = self.depth.saturating_add(1);
        self.bump();
        let operand_result = self.parse_unary();
        self.depth = self.depth.saturating_sub(1);
        let operand = operand_result?;
        Ok(Expr {
            kind: ExprKind::Unary {
                op,
                operand: Box::new(operand),
            },
            line,
            column,
        })
    }

    fn parse_primary(&mut self) -> Result<Expr, DslError> {
        let (line, column) = self.current_position();
        match self.current_kind() {
            TokenKind::Number(value) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Number(value),
                    line,
                    column,
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                if matches!(self.current_kind(), TokenKind::LParen) {
                    self.bump();
                    if name == "param" {
                        let (arg_line, arg_column) = self.current_position();
                        let param_name = match self.current_kind() {
                            TokenKind::String(value) => {
                                self.bump();
                                value
                            }
                            other => {
                                return Err(DslError::new(
                                    format!(
                                        "`param` expects a string literal parameter name, e.g. param(\"brightness\"), found {}",
                                        other.describe()
                                    ),
                                    arg_line,
                                    arg_column,
                                ));
                            }
                        };
                        self.expect(
                            TokenKind::RParen,
                            "`)` after `param(\"name\")`",
                        )?;
                        Ok(Expr {
                            kind: ExprKind::Param(param_name),
                            line,
                            column,
                        })
                    } else {
                        let mut args = Vec::new();
                        if matches!(self.current_kind(), TokenKind::RParen) {
                            self.bump();
                        } else {
                            loop {
                                args.push(self.parse_expr()?);
                                if matches!(self.current_kind(), TokenKind::Comma) {
                                    self.bump();
                                    continue;
                                }
                                self.expect(
                                    TokenKind::RParen,
                                    "`)` after function arguments",
                                )?;
                                break;
                            }
                        }
                        Ok(Expr {
                            kind: ExprKind::Call { name, args },
                            line,
                            column,
                        })
                    }
                } else {
                    Ok(Expr {
                        kind: ExprKind::Var(name),
                        line,
                        column,
                    })
                }
            }
            TokenKind::LParen => {
                self.bump();
                let expr = self.parse_expr()?;
                self.expect(TokenKind::RParen, "`)` to close parenthesized expression")?;
                Ok(expr)
            }
            TokenKind::String(_) => Err(DslError::new(
                "string literal is only allowed as the argument of `param(\"name\")`",
                line,
                column,
            )),
            other => Err(DslError::new(
                format!("expected expression, found {}", other.describe()),
                line,
                column,
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_shader, MAX_STATEMENTS};
    use crate::dsl::ast::{ExprKind, Stmt};

    #[test]
    fn parses_shader_and_precedence() {
        let shader = parse_shader(
            "shader {\n  let x = 1.0 + 2.0 * 3.0;\n  r = x > 2.0 ? x : -x;\n}",
        )
        .unwrap();
        assert_eq!(shader.statements.len(), 2);
        match &shader.statements[0] {
            Stmt::Let { name, expr, .. } => {
                assert_eq!(name, "x");
                match &expr.kind {
                    ExprKind::Binary { op, right, .. } => {
                        assert_eq!(op.symbol(), "+");
                        assert!(matches!(
                            right.kind,
                            ExprKind::Binary { op, .. } if op.symbol() == "*"
                        ));
                    }
                    other => panic!("unexpected expression: {other:?}"),
                }
            }
            other => panic!("unexpected statement: {other:?}"),
        }
        match &shader.statements[1] {
            Stmt::Assign { name, expr, .. } => {
                assert_eq!(name, "r");
                assert!(matches!(expr.kind, ExprKind::Ternary { .. }));
            }
            other => panic!("unexpected statement: {other:?}"),
        }
    }

    #[test]
    fn parses_param_sample_and_calls() {
        let shader = parse_shader(
            "shader { let gain = param(\"brightness\"); r = clamp(sample_r(0.5, -1.0), 0.0, 1.0); }",
        )
        .unwrap();
        assert_eq!(shader.statements.len(), 2);
    }

    #[test]
    fn reports_syntax_errors_with_positions() {
        let error = parse_shader("shader {\n  let x = 1\n}").unwrap_err();
        assert_eq!(error.line, 3);
        assert_eq!(error.column, 1);
        assert!(error.message.contains("expected `;`"));

        let error = parse_shader("shader { r = 1; } shader { r = 2; }").unwrap_err();
        assert!(error.message.contains("only one `shader"));
        assert_eq!(error.line, 1);
        assert_eq!(error.column, 19);

        let error = parse_shader("fn { }").unwrap_err();
        assert!(error.message.contains("expected `shader"));
        assert_eq!(error.line, 1);
        assert_eq!(error.column, 1);

        let error = parse_shader("shader { r = param(1); }").unwrap_err();
        assert!(error.message.contains("string literal"));
        assert_eq!(error.column, 20);

        let error = parse_shader("shader { r = 1 ? 2 : ; }").unwrap_err();
        assert!(error.message.contains("expected expression"));
    }

    #[test]
    fn enforces_statement_limit() {
        let statements = "r = 1.0; ".repeat(MAX_STATEMENTS + 1);
        let source = format!("shader {{ {statements} }}");
        let error = parse_shader(&source).unwrap_err();
        assert!(error.message.contains("1024"));
    }

    #[test]
    fn enforces_expression_depth() {
        let source = format!("shader {{ r = {}1.0; }}", "(".repeat(300));
        let error = parse_shader(&source).unwrap_err();
        assert!(error.message.contains("nesting"));
    }
}
