//! Turns transport and HTTP failures into one actionable sentence.

use openidea_plugin::{Error, HttpResponse};
use serde_json::Value;

use crate::config::{Backend, Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    Denied,
    Offline,
    ModelMissing,
    Auth,
    RateLimit,
    Timeout,
    Context,
    Http,
    BadResponse,
    Other,
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub kind: FailureKind,
    pub message: String,
}

impl Failure {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            kind: FailureKind::Other,
            message: message.into(),
        }
    }

    pub fn bad_response(message: impl Into<String>) -> Self {
        Self {
            kind: FailureKind::BadResponse,
            message: message.into(),
        }
    }

    pub fn server(error: &Value) -> Self {
        let message = server_message(error);
        let lower = message.to_ascii_lowercase();
        let kind = if lower.contains("model")
            && (lower.contains("not found") || lower.contains("does not exist"))
        {
            FailureKind::ModelMissing
        } else {
            FailureKind::Other
        };
        Self { kind, message }
    }

    pub fn from_response(response: &HttpResponse, _cfg: &Config) -> Self {
        let body = response.text();
        let detail = server_message_from_body(&body);
        let lower = detail.to_ascii_lowercase();
        let kind = match response.status {
            400 if lower.contains("context")
                || lower.contains("too many tokens")
                || lower.contains("maximum context") =>
            {
                FailureKind::Context
            }
            401 | 403 => FailureKind::Auth,
            404 => FailureKind::ModelMissing,
            408 | 504 => FailureKind::Timeout,
            413 => FailureKind::Context,
            429 => FailureKind::RateLimit,
            500..=599 => FailureKind::Http,
            _ => FailureKind::Http,
        };
        Self {
            kind,
            message: format!("HTTP {}: {}", response.status, detail),
        }
    }

    /// `None` for a request the user superseded by typing on.
    pub fn from_error(error: Error, _cfg: &Config) -> Option<Self> {
        let (kind, message) = match error {
            Error::Cancelled => return None,
            Error::Denied(capability) => (
                FailureKind::Denied,
                format!("{capability} is not granted to this plugin"),
            ),
            Error::Stale => (
                FailureKind::Other,
                "the document changed in the meantime".into(),
            ),
            Error::NotFound(message) => (FailureKind::Other, message),
            Error::Invalid(message) => (FailureKind::Other, message),
            Error::Failed(message) => (classify(&message), message),
        };
        Some(Self { kind, message })
    }

    pub fn hint(&self, cfg: &Config) -> String {
        let host = cfg.host();
        match self.kind {
            FailureKind::Denied => format!(
                "Network access to {host} is not granted. Open Settings › Plugins › AI Completion, apply the endpoint and approve the host."
            ),
            FailureKind::Offline => match cfg.backend {
                Backend::Ollama => format!(
                    "Cannot reach {}. Is Ollama running? Start it with `ollama serve`.",
                    cfg.endpoint
                ),
                _ => format!(
                    "Cannot reach {}. Check the endpoint and your network.",
                    cfg.endpoint
                ),
            },
            FailureKind::ModelMissing => match cfg.backend {
                Backend::Ollama => format!(
                    "Model `{}` was not found at {host}. Run `ollama pull {}`.",
                    cfg.model, cfg.model
                ),
                _ => format!(
                    "Model `{}` was not found at {host}. Check the model name and the Completions path.",
                    cfg.model
                ),
            },
            FailureKind::Auth => {
                "Authentication failed. Check the API key in Settings › Plugins › AI Completion."
                    .into()
            }
            FailureKind::RateLimit => {
                "The provider is rate-limiting requests. Try again in a moment.".into()
            }
            FailureKind::Timeout => format!(
                "No answer within {} ms. Increase the timeout or choose a smaller model.",
                cfg.timeout_ms
            ),
            FailureKind::Context => "The context is too long for this model. Reduce Prefix context (chars), Suffix context (chars) or Max tokens in Settings › Plugins › AI Completion.".into(),
            FailureKind::Http => format!("HTTP error from {host}: {}", self.message),
            FailureKind::BadResponse => {
                format!("Unexpected response from {host}: {}", self.message)
            }
            FailureKind::Other => self.message.clone(),
        }
    }
}

fn classify(message: &str) -> FailureKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") {
        FailureKind::Timeout
    } else if lower.contains("connection refused")
        || lower.contains("failed to connect")
        || lower.contains("unreachable")
        || lower.contains("dns")
        || lower.contains("network error")
    {
        FailureKind::Offline
    } else {
        FailureKind::Other
    }
}

fn server_message_from_body(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        for key in ["error", "message"] {
            if let Some(value) = value.get(key) {
                return server_message(value);
            }
        }
    }
    head(body, 300).trim().to_owned()
}

fn server_message(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    if let Some(text) = value.get("message").and_then(Value::as_str) {
        return text.to_owned();
    }
    if let Some(text) = value.get("error").and_then(Value::as_str) {
        return text.to_owned();
    }
    value.to_string()
}

fn head(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn cfg() -> Config {
        Config {
            endpoint: "http://localhost:11434".into(),
            model: "qwen2.5-coder:1.5b".into(),
            ..Config::default()
        }
    }

    #[test]
    fn explains_missing_models_and_auth() {
        let missing = Failure::from_response(
            &HttpResponse {
                status: 404,
                headers: vec![],
                body: br#"{"error":"model 'nope' not found"}"#.to_vec(),
            },
            &cfg(),
        );
        assert_eq!(missing.kind, FailureKind::ModelMissing);
        assert!(
            missing
                .hint(&cfg())
                .contains("ollama pull qwen2.5-coder:1.5b")
        );

        let auth = Failure::from_response(
            &HttpResponse {
                status: 401,
                headers: vec![],
                body: b"{}".to_vec(),
            },
            &cfg(),
        );
        assert_eq!(auth.kind, FailureKind::Auth);
        assert!(auth.hint(&cfg()).contains("API key"));

        let context = Failure::from_response(
            &HttpResponse {
                status: 400,
                headers: vec![],
                body: br#"{"error":"maximum context length exceeded"}"#.to_vec(),
            },
            &cfg(),
        );
        assert_eq!(context.kind, FailureKind::Context);
        assert!(context.hint(&cfg()).contains("Prefix context"));

        let model = Failure::server(&serde_json::json!({"message": "model 'x' not found"}));
        assert_eq!(model.kind, FailureKind::ModelMissing);
    }

    #[test]
    fn classifies_transport_errors() {
        let timeout =
            Failure::from_error(Error::Failed("request timed out".into()), &cfg()).unwrap();
        assert_eq!(timeout.kind, FailureKind::Timeout);
        let offline =
            Failure::from_error(Error::Failed("connection refused".into()), &cfg()).unwrap();
        assert_eq!(offline.kind, FailureKind::Offline);
        assert!(Failure::from_error(Error::Cancelled, &cfg()).is_none());
        let denied = Failure::from_error(Error::Denied("net:localhost".into()), &cfg()).unwrap();
        assert_eq!(denied.kind, FailureKind::Denied);
        assert!(denied.hint(&cfg()).contains("Settings"));
    }
}
