//! Typed builder diagnostics and their machine-readable representation.

use std::fmt;

use serde::Serialize;

/// One machine-readable builder diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

/// Typed error returned by every builder stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError {
    pub code: &'static str,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl BuildError {
    #[must_use]
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            file: None,
            line: None,
            column: None,
        }
    }

    #[must_use]
    pub fn at(
        code: &'static str,
        file: impl Into<String>,
        line: Option<usize>,
        column: Option<usize>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            file: Some(file.into()),
            line,
            column,
        }
    }

    #[must_use]
    pub fn diagnostic(&self) -> Diagnostic {
        Diagnostic {
            code: self.code.to_string(),
            message: self.message.clone(),
            file: self.file.clone(),
            line: self.line,
            column: self.column,
        }
    }

    #[must_use]
    pub fn location_suffix(&self) -> String {
        match (&self.file, self.line, self.column) {
            (Some(file), Some(line), Some(column)) => format!("{file}:{line}:{column}"),
            (Some(file), Some(line), None) => format!("{file}:{line}"),
            (Some(file), None, _) => file.clone(),
            (None, Some(line), Some(column)) => format!("{line}:{column}"),
            (None, Some(line), None) => line.to_string(),
            (None, None, _) => String::new(),
        }
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "error[{}]: {}", self.code, self.message)?;
        let location = self.location_suffix();
        if !location.is_empty() {
            write!(formatter, "\n  --> {location}")?;
        }
        Ok(())
    }
}

impl std::error::Error for BuildError {}
