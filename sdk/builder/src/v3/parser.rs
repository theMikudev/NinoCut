//! Recursive-descent parser for the v3 effect DSL.

use super::ast::{
    AssignOp, AssignTarget, AudioDecl, BinaryOp, Block, BufferDecl, Expr, ExprKind, FunctionDecl,
    OutputDecl, PassDecl, PassFormat, Program, StateDecl, Stmt, UnaryOp,
};
use super::lexer::{tokenize, Token, TokenKind};
use crate::dsl::DslError;

pub const MAX_STATEMENTS: usize = 8192;
pub const MAX_EXPRESSION_DEPTH: usize = 64;
pub const MAX_BLOCK_DEPTH: usize = 64;

/// Parses a complete v3 program. Semantic checks happen in `typecheck`.
pub fn parse_program(source: &str) -> Result<Program, DslError> {
    let tokens = tokenize(source)?;
    let mut parser = Parser::new(tokens);
    parser.parse_program()
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    depth: usize,
    block_depth: usize,
    statement_count: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            index: 0,
            depth: 0,
            block_depth: 0,
            statement_count: 0,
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
        let token = self.tokens.get(self.index).cloned().unwrap_or(Token {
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

    fn expect_identifier(&mut self, description: &str) -> Result<(String, usize, usize), DslError> {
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

    fn parse_program(&mut self) -> Result<Program, DslError> {
        let mut output = None;
        let mut states = Vec::new();
        let mut buffers = Vec::new();
        let mut functions = Vec::new();
        let mut passes = Vec::new();
        let mut audio = None;

        loop {
            match self.current_kind() {
                TokenKind::Eof => break,
                TokenKind::Output => {
                    let (line, column) = self.current_position();
                    self.bump();
                    let declaration = if matches!(self.current_kind(), TokenKind::LBrace) {
                        self.parse_output_block(line, column)?
                    } else {
                        let format = self.parse_format("output format")?;
                        self.expect(TokenKind::Semicolon, "`;` after `output` declaration")?;
                        OutputDecl {
                            format,
                            width: None,
                            height: None,
                            offset_x: None,
                            offset_y: None,
                            line,
                            column,
                        }
                    };
                    if output.is_some() {
                        return Err(DslError::new(
                            "only one `output` declaration is allowed",
                            line,
                            column,
                        ));
                    }
                    output = Some(declaration);
                }
                TokenKind::State => {
                    let (line, column) = self.current_position();
                    self.bump();
                    let (name, name_line, name_column) =
                        self.expect_identifier("state name after `state`")?;
                    self.expect(TokenKind::LBracket, "`[` after state name")?;
                    let number_token = self.bump();
                    let (size_line, size_column) = (number_token.line, number_token.column);
                    let size = match number_token.kind {
                        TokenKind::Number(value)
                            if value.is_finite()
                                && value.fract() == 0.0
                                && value >= 1.0
                                && value <= 4096.0 =>
                        {
                            value as usize
                        }
                        TokenKind::Number(_) => {
                            return Err(DslError::new(
                                "state size must be an integer literal in 1..=4096",
                                size_line,
                                size_column,
                            ));
                        }
                        other => {
                            return Err(DslError::new(
                                format!(
                                    "state size must be an integer literal in 1..=4096, found {}",
                                    other.describe()
                                ),
                                size_line,
                                size_column,
                            ));
                        }
                    };
                    self.expect(TokenKind::RBracket, "`]` after state size")?;
                    self.expect(TokenKind::Semicolon, "`;` after `state` declaration")?;
                    let _ = (name_line, name_column);
                    states.push(StateDecl {
                        name,
                        size,
                        line,
                        column,
                    });
                }
                TokenKind::Buffer => {
                    let (line, column) = self.current_position();
                    self.bump();
                    let (name, name_line, name_column) =
                        self.expect_identifier("buffer name after `buffer`")?;
                    self.expect(TokenKind::LBracket, "`[` after buffer name")?;
                    let number_token = self.bump();
                    let (size_line, size_column) = (number_token.line, number_token.column);
                    let size = match number_token.kind {
                        TokenKind::Number(value)
                            if value.is_finite()
                                && value.fract() == 0.0
                                && value >= 1.0
                                && value <= 4096.0 =>
                        {
                            value as usize
                        }
                        TokenKind::Number(_) => {
                            return Err(DslError::new(
                                "buffer size must be an integer literal in 1..=4096",
                                size_line,
                                size_column,
                            ));
                        }
                        other => {
                            return Err(DslError::new(
                                format!(
                                    "buffer size must be an integer literal in 1..=4096, found {}",
                                    other.describe()
                                ),
                                size_line,
                                size_column,
                            ));
                        }
                    };
                    self.expect(TokenKind::RBracket, "`]` after buffer size")?;
                    self.expect(TokenKind::Semicolon, "`;` after `buffer` declaration")?;
                    let _ = (name_line, name_column);
                    buffers.push(BufferDecl {
                        name,
                        size,
                        line,
                        column,
                    });
                }
                TokenKind::Fn => {
                    let (line, column) = self.current_position();
                    self.bump();
                    let (name, _, _) = self.expect_identifier("function name after `fn`")?;
                    self.expect(TokenKind::LParen, "`(` after function name")?;
                    let mut params = Vec::new();
                    if matches!(self.current_kind(), TokenKind::RParen) {
                        self.bump();
                    } else {
                        loop {
                            let (param, _, _) =
                                self.expect_identifier("parameter name in function declaration")?;
                            params.push(param);
                            if matches!(self.current_kind(), TokenKind::Comma) {
                                self.bump();
                                continue;
                            }
                            self.expect(TokenKind::RParen, "`)` after function parameters")?;
                            break;
                        }
                    }
                    self.expect(TokenKind::Equal, "`=` in function declaration")?;
                    let body = self.parse_expr()?;
                    self.expect(TokenKind::Semicolon, "`;` after function declaration")?;
                    functions.push(FunctionDecl {
                        name,
                        params,
                        body,
                        line,
                        column,
                    });
                }
                TokenKind::Pass => {
                    let (line, column) = self.current_position();
                    self.bump();
                    let (name, _, _) = self.expect_identifier("pass name after `pass`")?;
                    let format = if matches!(self.current_kind(), TokenKind::Colon) {
                        self.bump();
                        Some(self.parse_format("pass format")?)
                    } else {
                        None
                    };
                    let block = self.parse_block()?;
                    passes.push(PassDecl {
                        name: Some(name),
                        format,
                        statements: block.statements,
                        line,
                        column,
                    });
                }
                TokenKind::Shader => {
                    let (line, column) = self.current_position();
                    self.bump();
                    let block = self.parse_block()?;
                    passes.push(PassDecl {
                        name: None,
                        format: None,
                        statements: block.statements,
                        line,
                        column,
                    });
                }
                TokenKind::Audio => {
                    let (line, column) = self.current_position();
                    self.bump();
                    if audio.is_some() {
                        return Err(DslError::new(
                            "only one `audio` block is allowed",
                            line,
                            column,
                        ));
                    }
                    let block = self.parse_block()?;
                    audio = Some(AudioDecl {
                        statements: block.statements,
                        line,
                        column,
                    });
                }
                other => {
                    let (line, column) = self.current_position();
                    return Err(DslError::new(
                        format!(
                            "expected top-level declaration (`output`, `state`, `buffer`, `fn`, `pass`, `shader`, `audio`), found {}",
                            other.describe()
                        ),
                        line,
                        column,
                    ));
                }
            }
        }

        Ok(Program {
            output,
            states,
            buffers,
            functions,
            passes,
            audio,
        })
    }

    fn parse_output_block(
        &mut self,
        line: usize,
        column: usize,
    ) -> Result<OutputDecl, DslError> {
        self.expect(TokenKind::LBrace, "`{` to start `output` block")?;
        let mut format: Option<PassFormat> = None;
        let mut width: Option<Expr> = None;
        let mut height: Option<Expr> = None;
        let mut offset_x: Option<Expr> = None;
        let mut offset_y: Option<Expr> = None;
        loop {
            match self.current_kind() {
                TokenKind::RBrace => {
                    self.bump();
                    break;
                }
                TokenKind::Eof => {
                    let (eof_line, eof_column) = self.current_position();
                    return Err(DslError::new(
                        "unexpected end of file; expected `}` to close `output` block",
                        eof_line,
                        eof_column,
                    ));
                }
                TokenKind::Ident(name) => {
                    let (field_line, field_column) = self.current_position();
                    self.bump();
                    self.expect(TokenKind::Equal, "`=` after output field name")?;
                    match name.as_str() {
                        "format" => {
                            if format.is_some() {
                                return Err(DslError::new(
                                    "duplicate `format` field in `output` block",
                                    field_line,
                                    field_column,
                                ));
                            }
                            format = Some(self.parse_format("output format")?);
                        }
                        "width" => {
                            if width.is_some() {
                                return Err(DslError::new(
                                    "duplicate `width` field in `output` block",
                                    field_line,
                                    field_column,
                                ));
                            }
                            width = Some(self.parse_expr()?);
                        }
                        "height" => {
                            if height.is_some() {
                                return Err(DslError::new(
                                    "duplicate `height` field in `output` block",
                                    field_line,
                                    field_column,
                                ));
                            }
                            height = Some(self.parse_expr()?);
                        }
                        "offset_x" => {
                            if offset_x.is_some() {
                                return Err(DslError::new(
                                    "duplicate `offset_x` field in `output` block",
                                    field_line,
                                    field_column,
                                ));
                            }
                            offset_x = Some(self.parse_expr()?);
                        }
                        "offset_y" => {
                            if offset_y.is_some() {
                                return Err(DslError::new(
                                    "duplicate `offset_y` field in `output` block",
                                    field_line,
                                    field_column,
                                ));
                            }
                            offset_y = Some(self.parse_expr()?);
                        }
                        other => {
                            return Err(DslError::new(
                                format!(
                                    "unknown `output` block field `{other}`; expected `format`, `width`, `height`, `offset_x`, or `offset_y`"
                                ),
                                field_line,
                                field_column,
                            ));
                        }
                    }
                    self.expect(TokenKind::Semicolon, "`;` after output field")?;
                }
                other => {
                    let (field_line, field_column) = self.current_position();
                    return Err(DslError::new(
                        format!(
                            "expected output field (`format`, `width`, `height`, `offset_x`, `offset_y`) or `}}`, found {}",
                            other.describe()
                        ),
                        field_line,
                        field_column,
                    ));
                }
            }
        }
        Ok(OutputDecl {
            format: format.unwrap_or(PassFormat::Rgba8),
            width,
            height,
            offset_x,
            offset_y,
            line,
            column,
        })
    }

    fn parse_format(&mut self, description: &str) -> Result<PassFormat, DslError> {
        let (line, column) = self.current_position();
        match self.current_kind() {
            TokenKind::Ident(name) if name == "rgba8" => {
                self.bump();
                Ok(PassFormat::Rgba8)
            }
            TokenKind::Ident(name) if name == "rgba32f" => {
                self.bump();
                Ok(PassFormat::Rgba32f)
            }
            other => Err(DslError::new(
                format!(
                    "expected {description} (`rgba8` or `rgba32f`), found {}",
                    other.describe()
                ),
                line,
                column,
            )),
        }
    }

    fn parse_block(&mut self) -> Result<Block, DslError> {
        let (line, column) = self.current_position();
        self.expect(TokenKind::LBrace, "`{` to start block")?;
        if self.block_depth >= MAX_BLOCK_DEPTH {
            return Err(DslError::new(
                format!("block nesting exceeds limit of {MAX_BLOCK_DEPTH}"),
                line,
                column,
            ));
        }
        self.block_depth = self.block_depth.saturating_add(1);
        let mut statements = Vec::new();
        let result = loop {
            match self.current_kind() {
                TokenKind::RBrace => {
                    self.bump();
                    break Ok(Block {
                        statements,
                        line,
                        column,
                    });
                }
                TokenKind::Eof => {
                    let (eof_line, eof_column) = self.current_position();
                    break Err(DslError::new(
                        "unexpected end of file; expected `}` to close block",
                        eof_line,
                        eof_column,
                    ));
                }
                _ => match self.parse_statement() {
                    Ok(statement) => statements.push(statement),
                    Err(error) => break Err(error),
                },
            }
        };
        self.block_depth = self.block_depth.saturating_sub(1);
        result
    }

    fn count_statement(&mut self, line: usize, column: usize) -> Result<(), DslError> {
        if self.statement_count >= MAX_STATEMENTS {
            return Err(DslError::new(
                format!("program has more than {MAX_STATEMENTS} statements"),
                line,
                column,
            ));
        }
        self.statement_count = self.statement_count.saturating_add(1);
        Ok(())
    }

    fn parse_statement(&mut self) -> Result<Stmt, DslError> {
        let (line, column) = self.current_position();
        self.count_statement(line, column)?;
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
            TokenKind::If => {
                self.bump();
                self.expect(TokenKind::LParen, "`(` after `if`")?;
                let cond = self.parse_expr()?;
                self.expect(TokenKind::RParen, "`)` after `if` condition")?;
                let then_block = self.parse_block()?;
                let else_block = if matches!(self.current_kind(), TokenKind::Else) {
                    self.bump();
                    if matches!(self.current_kind(), TokenKind::If) {
                        let nested = self.parse_statement()?;
                        let nested_line = line;
                        let nested_column = column;
                        Some(Block {
                            statements: vec![nested],
                            line: nested_line,
                            column: nested_column,
                        })
                    } else {
                        Some(self.parse_block()?)
                    }
                } else {
                    None
                };
                Ok(Stmt::If {
                    cond,
                    then_block,
                    else_block,
                    line,
                    column,
                })
            }
            TokenKind::While => {
                self.bump();
                self.expect(TokenKind::LParen, "`(` after `while`")?;
                let cond = self.parse_expr()?;
                self.expect(TokenKind::RParen, "`)` after `while` condition")?;
                let body = self.parse_block()?;
                Ok(Stmt::While {
                    cond,
                    body,
                    line,
                    column,
                })
            }
            TokenKind::For => {
                self.bump();
                self.expect(TokenKind::LParen, "`(` after `for`")?;
                self.expect(TokenKind::Let, "`let` at start of `for` initializer")?;
                let (name, name_line, name_column) =
                    self.expect_identifier("loop variable name in `for` initializer")?;
                self.expect(TokenKind::Equal, "`=` after loop variable name")?;
                let init_expr = self.parse_expr()?;
                self.expect(TokenKind::Semicolon, "`;` after `for` initializer")?;
                let init = Stmt::Let {
                    name,
                    name_line,
                    name_column,
                    expr: init_expr,
                    line,
                    column,
                };
                let cond = self.parse_expr()?;
                self.expect(TokenKind::Semicolon, "`;` after `for` condition")?;
                let (step_target, step_target_line, step_target_column) =
                    self.expect_identifier("loop variable in `for` step")?;
                let step_op = match self.current_kind() {
                    TokenKind::Equal => AssignOp::Set,
                    TokenKind::PlusEq => AssignOp::Add,
                    TokenKind::MinusEq => AssignOp::Sub,
                    TokenKind::StarEq => AssignOp::Mul,
                    TokenKind::SlashEq => AssignOp::Div,
                    other => {
                        let (op_line, op_column) = self.current_position();
                        return Err(DslError::new(
                            format!(
                                "expected assignment operator (`=`, `+=`, `-=`, `*=`, `/=`) in `for` step, found {}",
                                other.describe()
                            ),
                            op_line,
                            op_column,
                        ));
                    }
                };
                self.bump();
                let step_expr = self.parse_expr()?;
                self.expect(TokenKind::RParen, "`)` after `for` header")?;
                let body = self.parse_block()?;
                Ok(Stmt::For {
                    init: Box::new(init),
                    cond,
                    step_target,
                    step_target_line,
                    step_target_column,
                    step_op,
                    step_expr,
                    body,
                    line,
                    column,
                })
            }
            TokenKind::Ident(_) => {
                let (name, target_line, target_column) =
                    self.expect_identifier("assignment target")?;
                let target = if matches!(self.current_kind(), TokenKind::LBracket) {
                    self.bump();
                    let index = self.parse_expr()?;
                    self.expect(TokenKind::RBracket, "`]` after buffer index")?;
                    AssignTarget::BufferIndex {
                        name,
                        line: target_line,
                        column: target_column,
                        index: Box::new(index),
                    }
                } else {
                    AssignTarget::Name {
                        name,
                        line: target_line,
                        column: target_column,
                    }
                };
                let op = match self.current_kind() {
                    TokenKind::Equal => AssignOp::Set,
                    TokenKind::PlusEq => AssignOp::Add,
                    TokenKind::MinusEq => AssignOp::Sub,
                    TokenKind::StarEq => AssignOp::Mul,
                    TokenKind::SlashEq => AssignOp::Div,
                    other => {
                        let (op_line, op_column) = self.current_position();
                        return Err(DslError::new(
                            format!(
                                "expected assignment operator (`=`, `+=`, `-=`, `*=`, `/=`), found {}",
                                other.describe()
                            ),
                            op_line,
                            op_column,
                        ));
                    }
                };
                self.bump();
                let expr = self.parse_expr()?;
                self.expect(TokenKind::Semicolon, "`;` after assignment")?;
                Ok(Stmt::Assign {
                    target,
                    op,
                    expr,
                    line,
                    column,
                })
            }
            other => Err(DslError::new(
                format!(
                    "expected statement (`let`, assignment, `if`, `for`, or `while`), found {}",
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
            if !matches!(self.current_kind(), TokenKind::OrOr) {
                break;
            }
            self.bump();
            let right = self.parse_and()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::Or,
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
            if !matches!(self.current_kind(), TokenKind::AndAnd) {
                break;
            }
            self.bump();
            let right = self.parse_equality()?;
            left = Expr {
                kind: ExprKind::Binary {
                    op: BinaryOp::And,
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
            TokenKind::String(value) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::String(value),
                    line,
                    column,
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                if matches!(self.current_kind(), TokenKind::LParen) {
                    self.bump();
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
                            self.expect(TokenKind::RParen, "`)` after function arguments")?;
                            break;
                        }
                    }
                    Ok(Expr {
                        kind: ExprKind::Call { name, args },
                        line,
                        column,
                    })
                } else if matches!(self.current_kind(), TokenKind::LBracket) {
                    self.bump();
                    let index = self.parse_expr()?;
                    self.expect(TokenKind::RBracket, "`]` after buffer index")?;
                    Ok(Expr {
                        kind: ExprKind::BufferIndex {
                            name,
                            index: Box::new(index),
                        },
                        line,
                        column,
                    })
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
            other => Err(DslError::new(
                format!("expected expression, found {}", other.describe()),
                line,
                column,
            )),
        }
    }
}