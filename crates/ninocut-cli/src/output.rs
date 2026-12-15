//! Machine-readable and human-readable command output.
//!
//! Machine output goes to stdout and is never mixed with logs or progress
//! messages. Human diagnostics go to stderr.

use std::io::{self, Write};

use ninocut_core::{ErrorInfo, CLI_SCHEMA, VERSION};
use serde::Serialize;

/// stdout/stderr writer for command results.
#[derive(Debug, Clone, Copy)]
pub struct Output {
    json: bool,
}

impl Output {
    #[must_use]
    pub const fn new(json: bool) -> Self {
        Self { json }
    }

    #[must_use]
    pub const fn is_json(self) -> bool {
        self.json
    }

    pub fn success<T: Serialize>(self, command: &str, data: &T) -> Result<(), ErrorInfo> {
        #[derive(Serialize)]
        struct Envelope<'a, T: Serialize> {
            schema: &'static str,
            ok: bool,
            command: &'a str,
            version: &'static str,
            data: &'a T,
        }

        let envelope = Envelope {
            schema: CLI_SCHEMA,
            ok: true,
            command,
            version: VERSION,
            data,
        };
        let value = serde_json::to_value(&envelope)
            .map_err(|error| ErrorInfo::io("encode JSON envelope", error))?;
        ninocut_schemas::validate_document("cli-envelope", &value).map_err(|error| {
            ErrorInfo::new(
                ninocut_core::ErrorCode::Internal,
                format!("CLI envelope schema violation: {error}"),
            )
        })?;
        let stdout = io::stdout();
        let mut handle = stdout.lock();
        serde_json::to_writer_pretty(&mut handle, &value)
            .map_err(|error| ErrorInfo::io("write JSON to stdout", error))?;
        writeln!(handle).map_err(|error| ErrorInfo::io("write JSON to stdout", error))?;
        Ok(())
    }

    pub fn failure(self, command: &str, error: &ErrorInfo) {
        if self.json {
            #[derive(Serialize)]
            struct Envelope<'a> {
                schema: &'static str,
                ok: bool,
                command: &'a str,
                version: &'static str,
                error: &'a ErrorInfo,
            }

            let envelope = Envelope {
                schema: CLI_SCHEMA,
                ok: false,
                command,
                version: VERSION,
                error,
            };
            let value = match serde_json::to_value(&envelope) {
                Ok(value) => value,
                Err(write_error) => {
                    eprintln!(
                        "error [{}]: {} (additionally failed to encode JSON: {write_error})",
                        error.code.as_str(),
                        error.message
                    );
                    return;
                }
            };
            if let Err(schema_error) = ninocut_schemas::validate_document("cli-envelope", &value) {
                eprintln!(
                    "error [{}]: {} (additionally invalid CLI envelope: {schema_error})",
                    error.code.as_str(),
                    error.message
                );
                return;
            }
            let stdout = io::stdout();
            let mut handle = stdout.lock();
            let written = serde_json::to_writer_pretty(&mut handle, &value)
                .map_err(|error| error.to_string())
                .and_then(|()| writeln!(handle).map_err(|error| error.to_string()));
            if let Err(write_error) = written {
                eprintln!(
                    "error [{}]: {} (additionally failed to write JSON: {write_error})",
                    error.code.as_str(),
                    error.message
                );
            }
        } else {
            eprintln!("error [{}]: {}", error.code.as_str(), error.message);
        }
    }
}