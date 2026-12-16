//! Effect DSL (`.ncut`) lexer, parser, type checker, and compiler support.

pub mod ast;
pub mod lexer;
pub mod parser;
pub mod typecheck;

use std::fmt;

/// A DSL diagnostic with one-based line and column positions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DslError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl DslError {
    #[must_use]
    pub fn new(message: impl Into<String>, line: usize, column: usize) -> Self {
        Self {
            message: message.into(),
            line,
            column,
        }
    }
}

impl fmt::Display for DslError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} at {}:{}", self.message, self.line, self.column)
    }
}

impl std::error::Error for DslError {}
