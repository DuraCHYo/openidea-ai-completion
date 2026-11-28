//! Request/response shapes for the OpenAI-compatible `/v1/completions` API.

use openidea_plugin::host;
use serde_json::{Value, json};

use crate::config::Config;
use crate::errors::Failure;
use crate::prompt::Prompt;

pub struct Request {
    pub url: String,
    pub body: String,
    pub auth: Option<(&'static str, String)>,
}

pub fn request(cfg: &Config, prompt: &Prompt) -> Result<Request, Failure> {
    if cfg.endpoint.trim().is_empty() {
        return Err(Failure::invalid(
            "No endpoint is configured. Open Settings › Plugins › AI Completion and set one.",
        ));
    }

    let url = format!("{}/v1/completions", cfg.endpoint.trim_end_matches('/'));
    let body = json!({
        "model": cfg.model,
        "prompt": prompt.text,
        "suffix": prompt.request_suffix,
        "max_tokens": cfg.max_tokens,
        "temperature": 0,
        "stream": false,
        "stop": ["\n\n"],
    })
    .to_string();

    let auth = auth_for(cfg);
    Ok(Request { url, body, auth })
}

fn auth_for(cfg: &Config) -> Option<(&'static str, String)> {
    let has = |name: &str| host::secret_is_set(name);
    match cfg.backend {
        crate::config::Backend::OpenAi if is_openai(&cfg.endpoint) && has("api-key") => {
            Some(("Authorization", "Bearer {{secret:api-key}}".into()))
        }
        crate::config::Backend::Custom if has("custom-api-key") => {
            Some(("Authorization", "Bearer {{secret:custom-api-key}}".into()))
        }
        _ => None,
    }
}

/// Whether `endpoint` is OpenAI's API host itself, so the OpenAI key may go to
/// it: `https`, exactly `api.openai.com` (or `:443`), and no `user@` before
/// the host (`https://api.openai.com@localhost` is localhost).
pub fn is_openai(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    matches!(authority, "api.openai.com" | "api.openai.com:443")
}

/// The suggestion in a `/v1/completions` response.
pub fn suggestion(body: &str) -> Result<Option<String>, Failure> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| Failure::bad_response("the server did not return JSON"))?;

    if let Some(error) = value.get("error") {
        return Err(Failure::server(error));
    }

    let text = value["choices"][0]["text"].as_str();
    Ok(text
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty()))
}

/// A request used by the “Test connection” command: a tiny function body.
pub fn test_prompt() -> Prompt {
    Prompt {
        text: "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
        request_suffix: "\n}\n".into(),
        document_suffix: "\n}\n".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Fim};
    use openidea_plugin::mock::MockHost;

    fn cfg() -> Config {
        Config {
            enabled: true,
            backend: crate::config::Backend::Ollama,
            endpoint: "http://localhost:11434".into(),
            model: "m".into(),
            trigger: crate::config::Trigger::BeforePunctuation,
            fim: Fim::None,
            max_tokens: 64,
            max_lines: 2,
            timeout_ms: 4_000,
            skip_globs: vec![],
        }
    }

    #[test]
    fn asks_with_prompt_and_suffix() {
        let host = MockHost::install();
        let req = request(&cfg(), &test_prompt()).unwrap();
        assert_eq!(req.url, "http://localhost:11434/v1/completions");
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
        assert_eq!(body["suffix"], "\n}\n");
        assert!(req.auth.is_none());
        drop(host);
    }

    #[test]
    fn openai_uses_the_secret_only_at_the_real_host() {
        let host = MockHost::install().with_capabilities(&["secrets"]);
        host.set_secret("api-key", "sk-test");
        let mut c = cfg();
        c.backend = crate::config::Backend::OpenAi;
        c.endpoint = "https://api.openai.com".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert!(req.auth.is_some());
        assert!(is_openai("https://api.openai.com/v1"));
        assert!(!is_openai("https://api.openai.com@localhost:9999"));
        assert!(!is_openai("http://api.openai.com"));
        drop(host);
    }

    #[test]
    fn custom_endpoint_uses_its_own_secret() {
        let host = MockHost::install().with_capabilities(&["secrets"]);
        host.set_secret("api-key", "sk-openai");
        host.set_secret("custom-api-key", "sk-custom");
        let mut c = cfg();
        c.backend = crate::config::Backend::Custom;
        c.endpoint = "https://llm.example.com".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.auth.unwrap().1, "Bearer {{secret:custom-api-key}}");
        drop(host);
    }

    #[test]
    fn parses_text_and_server_errors() {
        let ok = r#"{"choices":[{"text":"a + b\n"}]}"#;
        assert_eq!(suggestion(ok).unwrap().as_deref(), Some("a + b\n"));
        let err = r#"{"error":{"message":"model 'm' not found"}}"#;
        assert_eq!(suggestion(err).unwrap_err().message, "model 'm' not found");
        assert!(suggestion("not json").is_err());
    }
}
