//! Tokenizer for the v3 effect DSL with one-based line and column tracking.

use crate::dsl::DslError;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Number(f32),
    String(String),
    Output,
    State,
    Buffer,
    Fn,
    Pass,
    Audio,
    Shader,
    Let,
    If,
    Else,
    For,
    While,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Comma,
    Semicolon,
    Question,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    EqualEq,
    BangEq,
    Equal,
    AndAnd,
    OrOr,
    Bang,
    Eof,
}

impl TokenKind {
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Ident(name) => format!("identifier `{name}`"),
            Self::Number(_) => "number".to_string(),
            Self::String(_) => "string literal".to_string(),
            Self::Output => "`output`".to_string(),
            Self::State => "`state`".to_string(),
            Self::Buffer => "`buffer`".to_string(),
            Self::Fn => "`fn`".to_string(),
            Self::Pass => "`pass`".to_string(),
            Self::Audio => "`audio`".to_string(),
            Self::Shader => "`shader`".to_string(),
            Self::Let => "`let`".to_string(),
            Self::If => "`if`".to_string(),
            Self::Else => "`else`".to_string(),
            Self::For => "`for`".to_string(),
            Self::While => "`while`".to_string(),
            Self::LBrace => "`{`".to_string(),
            Self::RBrace => "`}`".to_string(),
            Self::LBracket => "`[`".to_string(),
            Self::RBracket => "`]`".to_string(),
            Self::LParen => "`(`".to_string(),
            Self::RParen => "`)`".to_string(),
            Self::Comma => "`,`".to_string(),
            Self::Semicolon => "`;`".to_string(),
            Self::Question => "`?`".to_string(),
            Self::Colon => "`:`".to_string(),
            Self::Plus => "`+`".to_string(),
            Self::Minus => "`-`".to_string(),
            Self::Star => "`*`".to_string(),
            Self::Slash => "`/`".to_string(),
            Self::Percent => "`%`".to_string(),
            Self::PlusEq => "`+=`".to_string(),
            Self::MinusEq => "`-=`".to_string(),
            Self::StarEq => "`*=`".to_string(),
            Self::SlashEq => "`/=`".to_string(),
            Self::Less => "`<`".to_string(),
            Self::LessEq => "`<=`".to_string(),
            Self::Greater => "`>`".to_string(),
            Self::GreaterEq => "`>=`".to_string(),
            Self::EqualEq => "`==`".to_string(),
            Self::BangEq => "`!=`".to_string(),
            Self::Equal => "`=`".to_string(),
            Self::AndAnd => "`&&`".to_string(),
            Self::OrOr => "`||`".to_string(),
            Self::Bang => "`!`".to_string(),
            Self::Eof => "end of file".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub column: usize,
}

/// Tokenizes a complete DSL v3 source string.
pub fn tokenize(source: &str) -> Result<Vec<Token>, DslError> {
    let mut lexer = Lexer::new(source);
    let mut tokens = Vec::new();
    loop {
        let token = lexer.next_token()?;
        let done = matches!(token.kind, TokenKind::Eof);
        tokens.push(token);
        if done {
            break;
        }
    }
    Ok(tokens)
}

struct Lexer {
    chars: Vec<char>,
    index: usize,
    line: usize,
    column: usize,
}

impl Lexer {
    fn new(source: &str) -> Self {
        Self {
            chars: source.chars().collect(),
            index: 0,
            line: 1,
            column: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.index).copied()
    }

    fn peek_n(&self, offset: usize) -> Option<char> {
        self.chars.get(self.index.saturating_add(offset)).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let character = self.chars.get(self.index).copied()?;
        self.index = self.index.saturating_add(1);
        if character == '\n' {
            self.line = self.line.saturating_add(1);
            self.column = 1;
        } else {
            self.column = self.column.saturating_add(1);
        }
        Some(character)
    }

    fn skip_trivia(&mut self) -> Result<(), DslError> {
        loop {
            match self.peek() {
                Some(character) if character.is_whitespace() => {
                    self.advance();
                }
                Some('/') if self.peek_n(1) == Some('/') => {
                    self.advance();
                    self.advance();
                    while let Some(character) = self.peek() {
                        if character == '\n' {
                            break;
                        }
                        self.advance();
                    }
                }
                Some('/') if self.peek_n(1) == Some('*') => {
                    let start_line = self.line;
                    let start_column = self.column;
                    self.advance();
                    self.advance();
                    let mut closed = false;
                    while let Some(character) = self.peek() {
                        if character == '*' && self.peek_n(1) == Some('/') {
                            self.advance();
                            self.advance();
                            closed = true;
                            break;
                        }
                        self.advance();
                    }
                    if !closed {
                        return Err(DslError::new(
                            "unterminated block comment",
                            start_line,
                            start_column,
                        ));
                    }
                }
                _ => break,
            }
        }
        Ok(())
    }

    fn next_token(&mut self) -> Result<Token, DslError> {
        self.skip_trivia()?;
        let line = self.line;
        let column = self.column;
        let Some(character) = self.peek() else {
            return Ok(Token {
                kind: TokenKind::Eof,
                line,
                column,
            });
        };

        if character.is_ascii_alphabetic() || character == '_' {
            return Ok(self.lex_identifier(line, column));
        }
        if character.is_ascii_digit()
            || (character == '.' && matches!(self.peek_n(1), Some(next) if next.is_ascii_digit()))
        {
            return Ok(self.lex_number(line, column)?);
        }
        if character == '"' {
            return self.lex_string(line, column);
        }

        let two = self.peek_n(1);
        let kind = match character {
            '{' => {
                self.advance();
                TokenKind::LBrace
            }
            '}' => {
                self.advance();
                TokenKind::RBrace
            }
            '[' => {
                self.advance();
                TokenKind::LBracket
            }
            ']' => {
                self.advance();
                TokenKind::RBracket
            }
            '(' => {
                self.advance();
                TokenKind::LParen
            }
            ')' => {
                self.advance();
                TokenKind::RParen
            }
            ',' => {
                self.advance();
                TokenKind::Comma
            }
            ';' => {
                self.advance();
                TokenKind::Semicolon
            }
            '?' => {
                self.advance();
                TokenKind::Question
            }
            ':' => {
                self.advance();
                TokenKind::Colon
            }
            '+' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::PlusEq
                } else {
                    TokenKind::Plus
                }
            }
            '-' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::MinusEq
                } else {
                    TokenKind::Minus
                }
            }
            '*' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::StarEq
                } else {
                    TokenKind::Star
                }
            }
            '/' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::SlashEq
                } else {
                    TokenKind::Slash
                }
            }
            '%' => {
                self.advance();
                TokenKind::Percent
            }
            '=' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::EqualEq
                } else {
                    TokenKind::Equal
                }
            }
            '!' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::BangEq
                } else {
                    TokenKind::Bang
                }
            }
            '<' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::LessEq
                } else {
                    TokenKind::Less
                }
            }
            '>' => {
                self.advance();
                if self.peek() == Some('=') {
                    self.advance();
                    TokenKind::GreaterEq
                } else {
                    TokenKind::Greater
                }
            }
            '&' => {
                if two == Some('&') {
                    self.advance();
                    self.advance();
                    TokenKind::AndAnd
                } else {
                    return Err(DslError::new(
                        "unexpected character `&`; did you mean `&&`?",
                        line,
                        column,
                    ));
                }
            }
            '|' => {
                if two == Some('|') {
                    self.advance();
                    self.advance();
                    TokenKind::OrOr
                } else {
                    return Err(DslError::new(
                        "unexpected character `|`; did you mean `||`?",
                        line,
                        column,
                    ));
                }
            }
            other => {
                return Err(DslError::new(
                    format!("unexpected character `{other}`"),
                    line,
                    column,
                ));
            }
        };
        Ok(Token { kind, line, column })
    }

    fn lex_identifier(&mut self, line: usize, column: usize) -> Token {
        let mut text = String::new();
        while let Some(character) = self.peek() {
            if character.is_ascii_alphanumeric() || character == '_' {
                text.push(character);
                self.advance();
            } else {
                break;
            }
        }
        let kind = match text.as_str() {
            "output" => TokenKind::Output,
            "state" => TokenKind::State,
            "buffer" => TokenKind::Buffer,
            "fn" => TokenKind::Fn,
            "pass" => TokenKind::Pass,
            "audio" => TokenKind::Audio,
            "shader" => TokenKind::Shader,
            "let" => TokenKind::Let,
            "if" => TokenKind::If,
            "else" => TokenKind::Else,
            "for" => TokenKind::For,
            "while" => TokenKind::While,
            _ => TokenKind::Ident(text),
        };
        Token { kind, line, column }
    }

    fn lex_number(&mut self, line: usize, column: usize) -> Result<Token, DslError> {
        let mut text = String::new();
        let mut has_digits = false;
        while let Some(character) = self.peek() {
            if character.is_ascii_digit() {
                text.push(character);
                self.advance();
                has_digits = true;
            } else {
                break;
            }
        }
        if self.peek() == Some('.') {
            text.push('.');
            self.advance();
            while let Some(character) = self.peek() {
                if character.is_ascii_digit() {
                    text.push(character);
                    self.advance();
                    has_digits = true;
                } else {
                    break;
                }
            }
        }
        if !has_digits {
            return Err(DslError::new(
                format!("invalid numeric literal `{text}`"),
                line,
                column,
            ));
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            if let Some(exponent) = self.advance() {
                text.push(exponent);
            }
            if matches!(self.peek(), Some('+') | Some('-')) {
                if let Some(sign) = self.advance() {
                    text.push(sign);
                }
            }
            let mut exponent_digits = false;
            while let Some(character) = self.peek() {
                if character.is_ascii_digit() {
                    text.push(character);
                    self.advance();
                    exponent_digits = true;
                } else {
                    break;
                }
            }
            if !exponent_digits {
                return Err(DslError::new(
                    format!("invalid numeric literal `{text}`"),
                    line,
                    column,
                ));
            }
        }
        if let Some(next) = self.peek() {
            if next.is_ascii_alphanumeric() || next == '_' || next == '.' {
                return Err(DslError::new(
                    format!("invalid numeric literal `{text}`"),
                    line,
                    column,
                ));
            }
        }
        let value: f32 = text.parse().map_err(|_| {
            DslError::new(
                format!("invalid numeric literal `{text}`"),
                line,
                column,
            )
        })?;
        if !value.is_finite() {
            return Err(DslError::new(
                format!("numeric literal `{text}` is out of range for f32"),
                line,
                column,
            ));
        }
        Ok(Token {
            kind: TokenKind::Number(value),
            line,
            column,
        })
    }

    fn lex_string(&mut self, line: usize, column: usize) -> Result<Token, DslError> {
        self.advance();
        let mut value = String::new();
        loop {
            let Some(character) = self.peek() else {
                return Err(DslError::new("unterminated string literal", line, column));
            };
            if character == '\n' || character == '\r' {
                return Err(DslError::new("unterminated string literal", line, column));
            }
            if character == '"' {
                self.advance();
                break;
            }
            if character == '\\' {
                let escape_line = self.line;
                let escape_column = self.column;
                self.advance();
                let Some(escaped) = self.peek() else {
                    return Err(DslError::new("unterminated string literal", line, column));
                };
                self.advance();
                match escaped {
                    'n' => value.push('\n'),
                    'r' => value.push('\r'),
                    't' => value.push('\t'),
                    '"' => value.push('"'),
                    '\\' => value.push('\\'),
                    '/' => value.push('/'),
                    other => {
                        return Err(DslError::new(
                            format!("unsupported string escape `\\{other}`"),
                            escape_line,
                            escape_column,
                        ));
                    }
                }
            } else {
                value.push(character);
                self.advance();
            }
        }
        Ok(Token {
            kind: TokenKind::String(value),
            line,
            column,
        })
    }
}