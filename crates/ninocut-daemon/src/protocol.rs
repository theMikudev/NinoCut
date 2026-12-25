//! Newline-delimited JSON protocol for the local engine daemon.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const DAEMON_SCHEMA: &str = "ninocut.daemon/v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Status,
    Shutdown,
    ProjectOpen {
        path: String,
        /// Folder-scoped session that owns this project (ADR 0011).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    ProjectClose {
        /// Folder-scoped session to close; omitted for the legacy session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    RenderStart {
        project: String,
        output: String,
        #[serde(default)]
        settings: Value,
        /// Folder-scoped session that owns this render (ADR 0011).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    RenderStop,
    RenderStatus,
    Logs {
        #[serde(default)]
        tail: Option<usize>,
    },
    Resources,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Response {
    pub schema: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

impl Response {
    #[must_use]
    pub fn ok(data: Value) -> Self {
        Self {
            schema: DAEMON_SCHEMA.to_string(),
            ok: true,
            data: Some(data),
            error: None,
            error_code: None,
        }
    }

    #[must_use]
    pub fn error(message: impl Into<String>) -> Self {
        Self::error_with_code("daemon_error", message)
    }

    #[must_use]
    pub fn error_with_code(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            schema: DAEMON_SCHEMA.to_string(),
            ok: false,
            data: None,
            error: Some(message.into()),
            error_code: Some(code.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ClientMessage {
    pub token: String,
    pub request: Request,
}

#[cfg(test)]
mod tests {
    use super::{ClientMessage, Request, Response, DAEMON_SCHEMA};

    #[test]
    fn request_round_trips_through_json() {
        let request = Request::RenderStart {
            project: "project.json".to_string(),
            output: "out.mp4".to_string(),
            settings: serde_json::json!({"resolution": "1920x1080"}),
            session_id: Some("session-1".to_string()),
        };
        let json = serde_json::to_string(&request).unwrap();
        let parsed: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, request);
    }

    #[test]
    fn session_ids_are_optional_for_old_and_new_json() {
        let opened: Request = serde_json::from_str(
            r#"{"command":"project_open","path":"project.json"}"#,
        )
        .unwrap();
        assert_eq!(
            opened,
            Request::ProjectOpen {
                path: "project.json".to_string(),
                session_id: None,
            }
        );
        let closed: Request = serde_json::from_str(r#"{"command":"project_close"}"#).unwrap();
        assert_eq!(
            closed,
            Request::ProjectClose { session_id: None }
        );
        let rendered: Request = serde_json::from_str(
            r#"{"command":"render_start","project":"project.json","output":"out.mp4"}"#,
        )
        .unwrap();
        assert_eq!(
            rendered,
            Request::RenderStart {
                project: "project.json".to_string(),
                output: "out.mp4".to_string(),
                settings: serde_json::Value::Null,
                session_id: None,
            }
        );

        let scoped = Request::ProjectOpen {
            path: "project.json".to_string(),
            session_id: Some("session-1".to_string()),
        };
        let json = serde_json::to_string(&scoped).unwrap();
        assert!(json.contains("\"session_id\":\"session-1\""));
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), scoped);
    }

    #[test]
    fn client_message_round_trips() {
        let message = ClientMessage {
            token: "abc".to_string(),
            request: Request::Status,
        };
        let json = serde_json::to_string(&message).unwrap();
        let parsed: ClientMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, message);
    }

    #[test]
    fn responses_have_the_schema() {
        let response = Response::ok(serde_json::json!({"state": "running"}));
        assert_eq!(response.schema, DAEMON_SCHEMA);
        assert!(response.ok);
        assert!(response.error.is_none());
        let failure = Response::error_with_code("invalid_state", "outside scope");
        assert!(!failure.ok);
        assert_eq!(failure.error_code.as_deref(), Some("invalid_state"));
        let json = serde_json::to_string(&failure).unwrap();
        assert!(json.contains("\"error_code\":\"invalid_state\""));
    }
}