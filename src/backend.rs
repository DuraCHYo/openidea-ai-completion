//! Request/response shapes for OpenAI-compatible completions: the legacy
//! `/v1/completions` API (prompt + suffix) and the `/v1/chat/completions`
//! fallback used by chat-only models and servers.

use openidea_plugin::host;
use serde_json::{Value, json};

use crate::config::{Api, Backend, Config};
use crate::errors::Failure;
use crate::prompt::Prompt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestKind {
    Completions,
    Chat,
}

pub struct Request {
    pub url: String,
    pub body: String,
    pub auth: Option<(&'static str, String)>,
    pub kind: RequestKind,
}

pub fn request(cfg: &Config, prompt: &Prompt) -> Result<Request, Failure> {
    request_kind(cfg, prompt, preferred_kind(cfg))
}

/// Path of a prompt + suffix request: the `completionsPath` setting when set,
/// else the host/model default. Mistral Codestral and DeepSeek expose FIM on
/// their own paths; every other server uses the legacy OpenAI one.
pub fn completions_path(cfg: &Config) -> &str {
    if !cfg.completions_path.is_empty() {
        return &cfg.completions_path;
    }
    if is_mistral(&cfg.endpoint) && cfg.model.to_ascii_lowercase().contains("codestral") {
        "/v1/fim/completions"
    } else if is_deepseek(&cfg.endpoint) {
        // DeepSeek's docs say base_url=…/beta, which already carries the prefix.
        if cfg.endpoint.trim_end_matches('/').ends_with("/beta") {
            "/completions"
        } else {
            "/beta/completions"
        }
    } else {
        "/v1/completions"
    }
}

pub fn preferred_kind(cfg: &Config) -> RequestKind {
    match cfg.api {
        Api::Chat => RequestKind::Chat,
        Api::Completions => RequestKind::Completions,
        Api::Auto => match cfg.backend {
            // An instruct model lives on the legacy completions endpoint; a
            // chat model on a modern OpenAI model list does not.
            Backend::OpenAi if !cfg.model.to_ascii_lowercase().contains("instruct") => {
                RequestKind::Chat
            }
            _ => RequestKind::Completions,
        },
    }
}

const LEGACY_CHAT: &str = "/v1/chat/completions";

/// Base for prompt + suffix requests, and whether the selected path was
/// removed from the endpoint. The fallback is already legacy-normalized, so
/// callers must not normalize it a second time.
fn completions_base(cfg: &Config) -> (&str, bool) {
    let endpoint = cfg.endpoint.trim_end_matches('/');
    let path = completions_path(cfg).trim_end_matches('/');
    // A pasted chat URL is a base, not a prefix of the completions path.
    if path != LEGACY_CHAT && endpoint.ends_with(LEGACY_CHAT) {
        return (crate::config::base_url(endpoint), false);
    }
    // Only strip the path itself: `https://completions` with `/completions`
    // must not lose part of its authority.
    if !path.is_empty()
        && let Some(base) = endpoint.strip_suffix(path)
        && base.len() >= path_start(endpoint)
    {
        return (base.trim_end_matches('/'), true);
    }
    (crate::config::base_url(endpoint), false)
}

/// Byte index where the path of `url` begins, just after `scheme://authority`.
fn path_start(url: &str) -> usize {
    let authority = url.find("://").map_or(0, |i| i + 3);
    authority
        + url[authority..]
            .find(['/', '?', '#'])
            .unwrap_or(url.len() - authority)
}

/// Origin and path prefix shared by chat and model discovery: a pasted full FIM
/// URL is reduced to the service base (and legacy-normalized once), and an
/// already normalized endpoint is left as is.
pub fn service_base(cfg: &Config) -> &str {
    let (base, path_removed) = completions_base(cfg);
    // Only the short legacy routes were relative to the `/v1` segment that
    // `base_url` removes. A custom route may live below a gateway prefix that
    // itself ends in `/v1`, which must be kept.
    let path = completions_path(cfg).trim_end_matches('/');
    if path_removed && matches!(path, "/completions" | "/chat/completions") {
        crate::config::base_url(base)
    } else {
        base
    }
}

pub fn request_kind(cfg: &Config, prompt: &Prompt, kind: RequestKind) -> Result<Request, Failure> {
    if cfg.endpoint.trim().is_empty() {
        return Err(Failure::invalid(
            "No endpoint is configured. Open Settings › Plugins › AI Completion and set one.",
        ));
    }

    let path = completions_path(cfg);
    let (url, body) = match kind {
        RequestKind::Completions => (
            format!("{}{path}", completions_base(cfg).0),
            json!({
                "model": cfg.model,
                "prompt": prompt.text,
                "suffix": prompt.request_suffix,
                "max_tokens": cfg.max_tokens,
                "temperature": 0,
                "stream": false,
                "stop": ["\n\n"],
            })
            .to_string(),
        ),
        RequestKind::Chat => {
            let system = "You are an inline code completion engine. Output only the code to insert at <CURSOR>. Do not repeat the text after <CURSOR>. Keep the indentation of the surrounding code. Do not wrap the answer in markdown fences. Do not explain. If nothing should be inserted, return an empty string.";
            let user = format!(
                "File: {}\nLanguage: {}\n\n<code>\n{}<CURSOR>{} </code>",
                prompt.path, prompt.language, prompt.document_prefix, prompt.document_suffix
            );
            (
                format!("{}/v1/chat/completions", service_base(cfg)),
                json!({
                    "model": cfg.model,
                    "messages": [
                        { "role": "system", "content": system },
                        { "role": "user", "content": user },
                    ],
                    "max_tokens": cfg.max_tokens,
                    "temperature": 0,
                    "stream": false,
                    "stop": ["\n\n"],
                })
                .to_string(),
            )
        }
    };

    Ok(Request {
        url,
        body,
        auth: auth(cfg),
        kind,
    })
}

pub fn auth(cfg: &Config) -> Option<(&'static str, String)> {
    let has = |name: &str| host::secret_is_set(name);
    match cfg.backend {
        Backend::OpenAi if is_openai(&cfg.endpoint) && has("api-key") => {
            Some(("Authorization", "Bearer {{secret:api-key}}".into()))
        }
        Backend::Custom if has("custom-api-key") => {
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

/// Whether `endpoint` is a Mistral host; a Codestral model there defaults to
/// `/v1/fim/completions`.
pub fn is_mistral(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    matches!(
        authority,
        "api.mistral.ai"
            | "api.mistral.ai:443"
            | "api.eu.mistral.ai"
            | "api.eu.mistral.ai:443"
            | "codestral.mistral.ai"
            | "codestral.mistral.ai:443"
    )
}

/// Whether `endpoint` is DeepSeek's API host; its FIM endpoint lives under
/// `/beta/completions`.
pub fn is_deepseek(endpoint: &str) -> bool {
    let Some(rest) = endpoint.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    matches!(authority, "api.deepseek.com" | "api.deepseek.com:443")
}

/// `choices[0].text`, the legacy completions shape.
fn completion_text(value: &Value) -> Option<&str> {
    value["choices"][0]["text"].as_str()
}

/// `choices[0].message.content`, the chat shape (also Mistral's FIM response).
fn chat_text(value: &Value) -> Option<&str> {
    value["choices"][0]["message"]["content"]
        .as_str()
        .or_else(|| value["choices"][0]["message"]["content"][0]["text"].as_str())
}

/// The suggestion in a response: legacy `choices[0].text`, chat
/// `choices[0].message.content`, or the chat shape Mistral returns for FIM.
pub fn suggestion(body: &str, kind: RequestKind) -> Result<Option<String>, Failure> {
    let value: Value = serde_json::from_str(body)
        .map_err(|_| Failure::bad_response("the server did not return JSON"))?;

    if let Some(error) = value.get("error") {
        return Err(Failure::server(error));
    }

    let text = match kind {
        // OpenAI-compatible servers answer with `choices[0].text`; Mistral's
        // FIM and a few newer servers use the chat shape.
        RequestKind::Completions => completion_text(&value).or_else(|| chat_text(&value)),
        RequestKind::Chat => chat_text(&value).or_else(|| completion_text(&value)),
    };
    Ok(text
        .map(str::to_owned)
        .filter(|text| !text.trim().is_empty()))
}

/// A request used by the “Test connection” command: a tiny function body.
pub fn test_prompt() -> Prompt {
    Prompt {
        text: "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
        request_suffix: "\n}\n".into(),
        document_prefix: "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
        document_suffix: "\n}\n".into(),
        path: "a.rs".into(),
        language: "rust".into(),
        indent: "    ".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Fim;
    use openidea_plugin::mock::MockHost;

    fn cfg() -> Config {
        Config {
            endpoint: "http://localhost:11434".into(),
            model: "m".into(),
            fim: Fim::None,
            skip_globs: vec![],
            ..Config::default()
        }
    }

    #[test]
    fn asks_with_prompt_and_suffix() {
        let _host = MockHost::install();
        let req = request(&cfg(), &test_prompt()).unwrap();
        assert_eq!(req.url, "http://localhost:11434/v1/completions");
        assert_eq!(req.kind, RequestKind::Completions);
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
        assert_eq!(body["suffix"], "\n}\n");
        assert!(req.auth.is_none());

        let mut with_v1 = cfg();
        with_v1.endpoint = "http://localhost:11434/v1/".into();
        assert_eq!(
            request(&with_v1, &test_prompt()).unwrap().url,
            "http://localhost:11434/v1/completions"
        );
    }

    #[test]
    fn completion_paths_keep_prompt_and_suffix() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://api.mistral.ai/v1".into();
        c.model = "codestral-2508".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.mistral.ai/v1/fim/completions");
        assert_eq!(req.kind, RequestKind::Completions);
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
        assert_eq!(body["suffix"], "\n}\n");
        assert!(body.get("messages").is_none());

        c.endpoint = "https://api.deepseek.com".into();
        c.model = "deepseek-flash".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/beta/completions");

        c.endpoint = "https://api.deepseek.com/beta".into();
        c.completions_path = "/completions".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/beta/completions");

        c.completions_path = String::new();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/beta/completions");

        c.endpoint = "https://api.deepseek.com/beta/completions".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.deepseek.com/beta/completions");

        c.endpoint = "https://api.mistral.ai/v1/fim/completions".into();
        c.model = "codestral-2508".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.mistral.ai/v1/fim/completions");
    }

    #[test]
    fn an_endpoint_naming_the_completions_path_is_not_duplicated() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://llm.example.com/tenant/v1/completions".into();
        c.completions_path = "/tenant/v1/completions".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/tenant/v1/completions");

        c.endpoint = "https://llm.example.com/gateway/v1".into();
        c.completions_path = "/gateway/v1".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/gateway/v1");

        // A trailing slash on the setting must not defeat the comparison, and
        // stays in the request.
        c.endpoint = "https://llm.example.com/custom/fim".into();
        c.completions_path = "/custom/fim/".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/custom/fim/");
    }

    #[test]
    fn a_host_named_like_the_completions_path_is_not_trimmed() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://completions".into();
        c.completions_path = "/completions".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://completions/completions");
    }

    #[test]
    fn a_pasted_fim_url_keeps_chat_on_the_service_base() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://api.mistral.ai/v1/fim/completions".into();
        c.model = "codestral-2508".into();
        c.api = Api::Chat;
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://api.mistral.ai/v1/chat/completions");

        // A full legacy completions URL with the matching short path still
        // normalizes chat to the service base.
        c.endpoint = "https://llm.example.com/v1/completions".into();
        c.completions_path = "/completions".into();
        c.model = "gpt-4o-mini".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/v1/chat/completions");

        // Legacy normalization runs once: a gateway prefix that still ends in
        // /v1 keeps it.
        c.endpoint = "https://llm.example.com/gateway/v1/v1".into();
        c.completions_path = "/custom/fim".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(
            req.url,
            "https://llm.example.com/gateway/v1/v1/chat/completions"
        );

        // Removing the complete legacy route leaves the gateway prefix alone.
        c.endpoint = "https://llm.example.com/gateway/v1/v1/completions".into();
        c.completions_path = String::new();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(
            req.url,
            "https://llm.example.com/gateway/v1/v1/chat/completions"
        );

        // Same for a complete FIM route.
        c.endpoint = "https://llm.example.com/gateway/v1/v1/fim/completions".into();
        c.completions_path = "/v1/fim/completions".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(
            req.url,
            "https://llm.example.com/gateway/v1/v1/chat/completions"
        );

        // Removing a full custom route must not strip a gateway `/v1` prefix
        // from the shared service base used by chat and model discovery.
        c.endpoint = "https://llm.example.com/gateway/v1/custom/fim".into();
        c.completions_path = "/custom/fim".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(
            req.url,
            "https://llm.example.com/gateway/v1/v1/chat/completions"
        );
        assert_eq!(service_base(&c), "https://llm.example.com/gateway/v1");
        assert_eq!(
            format!("{}/v1/models", service_base(&c)),
            "https://llm.example.com/gateway/v1/v1/models"
        );
    }

    #[test]
    fn a_pasted_chat_url_is_not_read_as_a_short_completions_path() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://llm.example.com/v1/chat/completions".into();
        c.completions_path = "/completions".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/completions");

        c.api = Api::Chat;
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/v1/chat/completions");
    }

    #[test]
    fn fim_paths_default_only_for_real_mistral_and_deepseek_hosts() {
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://api.mistral.ai/v1".into();
        c.model = "codestral-2508".into();
        assert_eq!(completions_path(&c), "/v1/fim/completions");
        c.endpoint = "https://codestral.mistral.ai".into();
        assert_eq!(completions_path(&c), "/v1/fim/completions");
        c.endpoint = "https://api.mistral.ai.evil.example".into();
        assert_eq!(completions_path(&c), "/v1/completions");
        c.endpoint = "https://api.mistral.ai@evil.example".into();
        assert_eq!(completions_path(&c), "/v1/completions");
        c.endpoint = "http://api.mistral.ai".into();
        assert_eq!(completions_path(&c), "/v1/completions");
        c.endpoint = "https://api.mistral.ai".into();
        c.model = "mistral-large-latest".into();
        assert_eq!(completions_path(&c), "/v1/completions");
        c.endpoint = "https://api.deepseek.com".into();
        c.model = "deepseek-flash".into();
        assert_eq!(completions_path(&c), "/beta/completions");
        c.endpoint = "https://api.deepseek.com/beta".into();
        assert_eq!(completions_path(&c), "/completions");
        c.endpoint = "https://api.deepseek.com.evil.example".into();
        assert_eq!(completions_path(&c), "/v1/completions");
        c.endpoint = "http://api.deepseek.com".into();
        assert_eq!(completions_path(&c), "/v1/completions");
        c.endpoint = "https://api.deepseek.com".into();
        c.completions_path = "/custom/fim".into();
        assert_eq!(completions_path(&c), "/custom/fim");
    }

    #[test]
    fn completions_accept_text_and_chat_shaped_choices() {
        let text = r#"{"choices":[{"text":"a + b"}]}"#;
        assert_eq!(
            suggestion(text, RequestKind::Completions)
                .unwrap()
                .as_deref(),
            Some("a + b")
        );
        let chat = r#"{"choices":[{"message":{"content":"a + b"}}]}"#;
        assert_eq!(
            suggestion(chat, RequestKind::Completions)
                .unwrap()
                .as_deref(),
            Some("a + b")
        );
        assert_eq!(
            suggestion(chat, RequestKind::Chat).unwrap().as_deref(),
            Some("a + b")
        );
        assert_eq!(
            suggestion(text, RequestKind::Chat).unwrap().as_deref(),
            Some("a + b")
        );
    }

    #[test]
    fn api_names_round_trip() {
        assert_eq!(Api::parse("completions"), Api::Completions);
        assert_eq!(Api::parse("chat"), Api::Chat);
        assert_eq!(Api::parse("other"), Api::Auto);
        assert_eq!(Api::Completions.as_str(), "completions");
    }

    #[test]
    fn chat_uses_messages_and_the_document_suffix() {
        let _host = MockHost::install();
        let mut c = cfg();
        c.backend = Backend::Custom;
        c.endpoint = "https://llm.example.com".into();
        c.model = "gpt-4o-mini".into();
        c.api = Api::Chat;
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.url, "https://llm.example.com/v1/chat/completions");
        assert_eq!(req.kind, RequestKind::Chat);
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["messages"][0]["role"], "system");
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.contains("<CURSOR>"));
        assert!(user.contains("\n}\n"));
    }

    #[test]
    fn auto_picks_chat_for_modern_openai_models() {
        let mut c = cfg();
        c.backend = Backend::OpenAi;
        c.endpoint = "https://api.openai.com".into();
        c.model = "gpt-4o-mini".into();
        assert_eq!(preferred_kind(&c), RequestKind::Chat);
        c.model = "gpt-3.5-turbo-instruct".into();
        assert_eq!(preferred_kind(&c), RequestKind::Completions);
        c.api = Api::Completions;
        c.model = "gpt-4o-mini".into();
        assert_eq!(preferred_kind(&c), RequestKind::Completions);
    }

    #[test]
    fn openai_uses_the_secret_only_at_the_real_host() {
        let host = MockHost::install().with_capabilities(&["secrets"]);
        host.set_secret("api-key", "sk-test");
        let mut c = cfg();
        c.backend = Backend::OpenAi;
        c.endpoint = "https://api.openai.com".into();
        c.model = "gpt-3.5-turbo-instruct".into();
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
        c.backend = Backend::Custom;
        c.endpoint = "https://llm.example.com".into();
        let req = request(&c, &test_prompt()).unwrap();
        assert_eq!(req.auth.unwrap().1, "Bearer {{secret:custom-api-key}}");
        drop(host);
    }

    #[test]
    fn parses_text_chat_and_server_errors() {
        let ok = r#"{"choices":[{"text":"a + b\n"}]}"#;
        assert_eq!(
            suggestion(ok, RequestKind::Completions).unwrap().as_deref(),
            Some("a + b\n")
        );
        let chat = r#"{"choices":[{"message":{"content":"a + b"}}]}"#;
        assert_eq!(
            suggestion(chat, RequestKind::Chat).unwrap().as_deref(),
            Some("a + b")
        );
        let parts = r#"{"choices":[{"message":{"content":[{"type":"text","text":"a + b"}]}}]}"#;
        assert_eq!(
            suggestion(parts, RequestKind::Chat).unwrap().as_deref(),
            Some("a + b")
        );
        let err = r#"{"error":{"message":"model 'm' not found"}}"#;
        assert_eq!(
            suggestion(err, RequestKind::Completions)
                .unwrap_err()
                .message,
            "model 'm' not found"
        );
        assert!(suggestion("not json", RequestKind::Completions).is_err());
    }
}
