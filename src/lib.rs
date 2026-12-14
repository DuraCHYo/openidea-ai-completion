//! AI Code Completion for OpenIDEA: inline suggestions from Ollama, OpenAI or any
//! OpenAI-compatible completions endpoint (fill-in-the-middle with `prompt` +
//! `suffix`). The path is configurable, so Mistral Codestral
//! (`/v1/fim/completions`), DeepSeek (`/beta/completions`) and the legacy
//! `/v1/completions` all work. The IDE cancels a request as soon as the user
//! types on; the API key is filled in by the IDE (`{{secret:api-key}}`) and
//! never seen here.

mod backend;
mod config;
mod errors;
mod postprocess;
mod prompt;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use openidea_plugin::host;
use openidea_plugin::providers::{Document, InlineSuggestion, Providers};
use openidea_plugin::{
    Context, Error, Event, EventKind, HttpRequest, HttpResponse, Invocation, LogLevel,
    NotificationAction, NotificationLevel, PickItem, Plugin, Position, StatusItem, StatusMenuEntry,
    register_plugin,
};

use backend::RequestKind;
use config::Config;
use errors::{Failure, FailureKind};
use prompt::Prompt;

const STATUS_ID: &str = "depishev.ai-completion.status";

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Idle,
    Ok,
    Error,
}

#[derive(Default)]
pub struct AiCompletion {
    cfg: Option<Config>,
    state: State,
    last_error: Option<String>,
    last_error_kind: Option<FailureKind>,
    /// One-entry cache: the same prefix/suffix must not hit the model again.
    cached: Option<(u64, Option<String>)>,
    /// After a failure, do not hammer a dead server on every keystroke.
    retry_after: Option<Instant>,
    /// Log the first provider call of this instance once.
    logged_call: bool,
    /// Log the first skipped/empty/successful result once.
    logged_result: bool,
    logged_skip: bool,
    /// The last Test Connection result, shown in the status tooltip.
    last_test: Option<String>,
}

fn fetch(cfg: &Config, request: &backend::Request) -> Result<HttpResponse, Error> {
    let mut http = HttpRequest::post(&request.url, request.body.clone())
        .header("Content-Type", "application/json");
    if let Some((name, value)) = &request.auth {
        http = http.header(name, value);
    }
    http.timeout_ms = Some(cfg.timeout_ms);
    host::fetch(&http)
}

/// Sends the preferred request. For a custom OpenAI-compatible server in
/// `auto` mode, a 404/405 on `/v1/completions` retries on
/// `/v1/chat/completions`.
fn send(
    cfg: &Config,
    prompt: &Prompt,
) -> Result<(RequestKind, Result<HttpResponse, Error>), Failure> {
    let request = backend::request(cfg, prompt)?;
    let mut kind = request.kind;
    let mut result = fetch(cfg, &request);

    if cfg.api == config::Api::Auto
        && cfg.backend == config::Backend::Custom
        && kind == RequestKind::Completions
        && matches!(&result, Ok(response) if response.status == 404 || response.status == 405)
    {
        let fallback = backend::request_kind(cfg, prompt, RequestKind::Chat)?;
        kind = fallback.kind;
        result = fetch(cfg, &fallback);
    }
    Ok((kind, result))
}

fn context_key(cfg: &Config, prompt: &Prompt) -> u64 {
    let mut hash = DefaultHasher::new();
    cfg.backend.label().hash(&mut hash);
    cfg.endpoint.hash(&mut hash);
    cfg.model.hash(&mut hash);
    cfg.api.as_str().hash(&mut hash);
    cfg.fim.as_str().hash(&mut hash);
    cfg.max_tokens.hash(&mut hash);
    cfg.max_lines.hash(&mut hash);
    cfg.prefix_chars.hash(&mut hash);
    cfg.suffix_chars.hash(&mut hash);
    prompt.text.hash(&mut hash);
    prompt.request_suffix.hash(&mut hash);
    prompt.path.hash(&mut hash);
    prompt.language.hash(&mut hash);
    hash.finish()
}

impl AiCompletion {
    fn config(&mut self) -> Config {
        if self.cfg.is_none() {
            self.cfg = Some(Config::load());
        }
        self.cfg.clone().expect("config was just loaded")
    }

    fn invalidate(&mut self) {
        self.cfg = None;
        self.state = State::Idle;
        self.last_error = None;
        self.last_error_kind = None;
        self.cached = None;
        self.retry_after = None;
        self.last_test = None;
    }

    fn refresh_status(&mut self) {
        let cfg = self.config();
        self.refresh_status_with(&cfg);
    }

    fn refresh_status_with(&self, cfg: &Config) {
        let (text, tooltip) = if !cfg.enabled {
            (
                "AI: off".to_owned(),
                "AI Code Completion is off. Click to enable it.".to_owned(),
            )
        } else if self.state == State::Error {
            (
                "AI: error".to_owned(),
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "AI Code Completion could not reach the model.".to_owned()),
            )
        } else {
            (
                format!("AI: {}", short_model(&cfg.model)),
                format!(
                    "{} · {}\n{}\nClick to enable or disable.{}",
                    cfg.backend.label(),
                    cfg.model,
                    cfg.endpoint,
                    self.last_test
                        .as_ref()
                        .map(|test| format!("\nLast test: {test}"))
                        .unwrap_or_default()
                ),
            )
        };

        let item = StatusItem {
            text,
            tooltip: Some(tooltip),
            // Clicking opens the menu; if the IDE has no status-item menus,
            // show the status instead of accidentally toggling completion off.
            command: Some("status".into()),
        };
        let toggle = if cfg.enabled {
            "Disable AI Code Completion"
        } else {
            "Enable AI Code Completion"
        };
        let menu = vec![
            StatusMenuEntry::action(toggle, "toggle"),
            StatusMenuEntry::action("Test connection", "test"),
            StatusMenuEntry::action("Copy model name…", "select-model"),
            StatusMenuEntry::Separator,
            StatusMenuEntry::Header(format!("{} · {}", cfg.backend.label(), cfg.model)),
            StatusMenuEntry::action("Show status", "status"),
            StatusMenuEntry::action("Setup help", "setup"),
        ];
        // Set the text first, then attach the menu. Some hosts update only the
        // menu when `set_status_item_menu` is called, leaving stale text.
        host::set_status_item(STATUS_ID, &item);
        let _ = host::set_status_item_menu(STATUS_ID, &item, &menu);
    }

    fn success(&mut self, cfg: &Config) {
        let was_error = self.state != State::Ok;
        let had_error = self.last_error.take().is_some();
        self.last_error_kind = None;
        self.state = State::Ok;
        self.retry_after = None;
        if had_error {
            host::notify(
                NotificationLevel::Info,
                "AI Code Completion",
                "Suggestions are working again.",
            );
        }
        if was_error {
            self.refresh_status_with(cfg);
        }
    }

    fn report(&mut self, failure: Failure, cfg: &Config) {
        let message = failure.hint(cfg);
        let changed = self.last_error_kind != Some(failure.kind);
        self.last_error = Some(message.clone());
        self.last_error_kind = Some(failure.kind);
        self.state = State::Error;
        self.retry_after = Some(Instant::now() + Duration::from_secs(5));

        if changed {
            host::log(LogLevel::Warn, &format!("AI Code Completion: {message}"));
            let actions = [
                NotificationAction::new("Test connection", "test"),
                NotificationAction::new("Show status", "status"),
            ];
            if host::notify_with_actions(
                NotificationLevel::Warning,
                "AI Code Completion",
                &message,
                &actions,
            )
            .is_err()
            {
                host::notify(NotificationLevel::Warning, "AI Code Completion", &message);
            }
        } else {
            host::log(LogLevel::Debug, &format!("AI Code Completion: {message}"));
        }
        self.refresh_status_with(cfg);
    }

    fn notify_output(&self, level: NotificationLevel, message: &str) {
        let actions = [NotificationAction::new("Show status", "status")];
        if host::notify_with_actions(level, "AI Code Completion", message, &actions).is_err() {
            host::notify(level, "AI Code Completion", message);
        }
    }

    fn test_connection(&mut self, cfg: &Config) -> Result<String, Error> {
        let prompt = backend::test_prompt();
        let (kind, result) = match send(cfg, &prompt) {
            Ok(result) => result,
            Err(failure) => {
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                self.last_test = Some(message.clone());
                self.refresh_status_with(cfg);
                return Ok(message);
            }
        };

        let (message, announce) = match result {
            Ok(response) if response.status == 200 => {
                match backend::suggestion(&response.text(), kind) {
                    Ok(Some(raw)) => {
                        let text = postprocess::clean(
                            &raw,
                            &prompt.document_suffix,
                            cfg.max_lines,
                            &prompt.indent,
                        )
                        .unwrap_or_default();
                        self.success(cfg);
                        if text.is_empty() {
                            (
                                "Connected. The model returned no usable text.".to_owned(),
                                true,
                            )
                        } else {
                            (
                                format!(
                                    "Connected. Suggestion: {}",
                                    text.lines().next().unwrap_or("")
                                ),
                                true,
                            )
                        }
                    }
                    Ok(None) => {
                        self.success(cfg);
                        (
                            "Connected. The model returned no suggestion.".to_owned(),
                            true,
                        )
                    }
                    Err(failure) => {
                        let message = failure.hint(cfg);
                        self.report(failure, cfg);
                        (message, false)
                    }
                }
            }
            Ok(response) => {
                let failure = Failure::from_response(&response, cfg);
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                (message, false)
            }
            Err(Error::Cancelled) => ("Test cancelled.".to_owned(), false),
            Err(error) => {
                let failure = Failure::from_error(error, cfg)
                    .unwrap_or_else(|| Failure::invalid("The request was cancelled."));
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                (message, false)
            }
        };

        self.last_test = Some(message.clone());
        self.refresh_status_with(cfg);
        if announce {
            self.notify_output(NotificationLevel::Info, &message);
        }
        Ok(message)
    }

    fn available_models(&self, cfg: &Config) -> Result<Vec<String>, Failure> {
        let base = backend::service_base(cfg);
        let (url, key) = match cfg.backend {
            config::Backend::Ollama => (format!("{base}/api/tags"), "models"),
            _ => (format!("{base}/v1/models"), "data"),
        };
        let mut request = HttpRequest::get(&url);
        if let Some((name, value)) = backend::auth(cfg) {
            request = request.header(name, &value);
        }
        request.timeout_ms = Some(cfg.timeout_ms);

        match host::fetch(&request) {
            Ok(response) if response.status == 200 => {
                let value: serde_json::Value = serde_json::from_str(&response.text())
                    .map_err(|_| Failure::bad_response("the server did not return JSON"))?;
                let field = if key == "models" { "name" } else { "id" };
                let mut names: Vec<String> = value[key]
                    .as_array()
                    .map(|models| {
                        models
                            .iter()
                            .filter_map(|model| model[field].as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                names.sort();
                names.dedup();
                Ok(names)
            }
            Ok(response) => Err(Failure::from_response(&response, cfg)),
            Err(error) => Err(Failure::from_error(error, cfg)
                .unwrap_or_else(|| Failure::invalid("The model list request was cancelled."))),
        }
    }

    fn select_model(&mut self, cfg: &Config) -> Result<Option<String>, Error> {
        let models = match self.available_models(cfg) {
            Ok(models) => models,
            Err(failure) => {
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                return Ok(Some(message));
            }
        };
        if models.is_empty() {
            let pull = if cfg.backend == config::Backend::Ollama {
                format!(" For Ollama run `ollama pull {}` first.", cfg.model)
            } else {
                String::new()
            };
            let message = format!(
                "{} at {} reported no models.{pull}",
                cfg.backend.label(),
                cfg.endpoint
            );
            self.notify_output(NotificationLevel::Info, &message);
            return Ok(Some(message));
        }

        let items: Vec<PickItem> = models
            .iter()
            .map(|model| PickItem::new(model, model))
            .collect();
        let Some(choice) = host::pick("AI Code Completion: choose a model", &items)? else {
            return Ok(Some("Cancelled.".to_owned()));
        };

        let copied = host::copy_to_clipboard(&choice).is_ok();
        let message = if copied {
            format!(
                "Copied `{choice}`. Paste it into Settings › Plugins › AI Code Completion › Model."
            )
        } else {
            format!("Model: {choice}. Set it in Settings › Plugins › AI Code Completion › Model.")
        };
        self.notify_output(NotificationLevel::Info, &message);
        Ok(Some(message))
    }

    fn status_text(&self, cfg: &Config) -> String {
        let trigger = match cfg.trigger {
            config::Trigger::LineEnd => "line-end",
            config::Trigger::BeforePunctuation => "before-punctuation",
            config::Trigger::Always => "always",
        };
        let fim = cfg.fim.resolve(&cfg.model).as_str();
        let mut lines = vec![
            format!("Enabled: {}", if cfg.enabled { "yes" } else { "no" }),
            format!("Backend: {}", cfg.backend.label()),
            format!("Endpoint: {}", cfg.endpoint),
            format!("Model: {}", cfg.model),
            format!("API: {}", cfg.api.as_str()),
            format!("Completions path: {}", backend::completions_path(cfg)),
            format!("Trigger: {trigger}"),
            format!("FIM prompt: {fim}"),
            format!("Context: {} / {} chars", cfg.prefix_chars, cfg.suffix_chars),
            format!(
                "Languages: {}",
                if cfg.languages.is_empty() {
                    "all".to_owned()
                } else {
                    cfg.languages.join(", ")
                }
            ),
            format!("Timeout: {} ms", cfg.timeout_ms),
        ];
        if let Some(error) = &self.last_error {
            lines.push(format!("Last error: {error}"));
        }
        lines.join("\n")
    }
}

impl Providers for AiCompletion {
    fn inline_completion(&mut self, doc: &Document, at: Position) -> Option<InlineSuggestion> {
        if !self.logged_call {
            self.logged_call = true;
            host::log(
                LogLevel::Info,
                &format!(
                    "AI Code Completion: provider called for {} at {}:{}",
                    doc.path, at.line, at.character
                ),
            );
        }
        let cfg = self.config();
        if !cfg.enabled {
            return None;
        }
        if self.retry_after.is_some_and(|at| Instant::now() < at) {
            return None;
        }
        let Some(prompt) = prompt::build(doc, at, &cfg) else {
            if !self.logged_skip {
                self.logged_skip = true;
                host::log(
                    LogLevel::Info,
                    &format!(
                        "AI Code Completion: no request for {}:{}.{} (trigger, language or skip rule)",
                        doc.path, at.line, at.character
                    ),
                );
            }
            return None;
        };
        let key = context_key(&cfg, &prompt);
        if let Some((cached_key, cached)) = &self.cached
            && *cached_key == key
        {
            return cached.clone().map(|insert_text| InlineSuggestion {
                insert_text,
                replace: None,
            });
        }

        let (kind, result) = match send(&cfg, &prompt) {
            Ok(result) => result,
            Err(failure) => {
                self.report(failure, &cfg);
                return None;
            }
        };

        match result {
            Ok(response) if response.status == 200 => {
                match backend::suggestion(&response.text(), kind) {
                    Ok(Some(raw)) => {
                        let Some(text) = postprocess::clean(
                            &raw,
                            &prompt.document_suffix,
                            cfg.max_lines,
                            &prompt.indent,
                        ) else {
                            self.cached = Some((key, None));
                            self.success(&cfg);
                            if !self.logged_result {
                                self.logged_result = true;
                                host::log(
                                    LogLevel::Info,
                                    "AI Code Completion: the model returned no suggestion",
                                );
                            }
                            return None;
                        };
                        self.cached = Some((key, Some(text.clone())));
                        self.success(&cfg);
                        if !self.logged_result {
                            self.logged_result = true;
                            host::log(
                                LogLevel::Info,
                                &format!(
                                    "AI Code Completion: suggestion ({} chars)",
                                    text.chars().count()
                                ),
                            );
                        }
                        Some(InlineSuggestion {
                            insert_text: text,
                            replace: None,
                        })
                    }
                    Ok(None) => {
                        self.cached = Some((key, None));
                        self.success(&cfg);
                        if !self.logged_result {
                            self.logged_result = true;
                            host::log(
                                LogLevel::Info,
                                "AI Code Completion: the model returned no suggestion",
                            );
                        }
                        None
                    }
                    Err(failure) => {
                        self.cached = None;
                        self.report(failure, &cfg);
                        None
                    }
                }
            }
            Ok(response) => {
                self.cached = None;
                self.report(Failure::from_response(&response, &cfg), &cfg);
                None
            }
            // Superseded by the next keystroke: nothing to report.
            Err(Error::Cancelled) => None,
            Err(error) => {
                if let Some(failure) = Failure::from_error(error, &cfg) {
                    self.cached = None;
                    self.report(failure, &cfg);
                }
                None
            }
        }
    }
}

impl Plugin for AiCompletion {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        let _ = host::subscribe(EventKind::SettingsChanged);
        let cfg = self.config();
        host::log(
            LogLevel::Info,
            &format!(
                "AI Code Completion: active (enabled={}, backend={}, model={}, trigger={:?})",
                cfg.enabled,
                cfg.backend.label(),
                cfg.model,
                cfg.trigger
            ),
        );
        self.refresh_status_with(&cfg);
        Ok(())
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        let settings_changed = events
            .iter()
            .any(|event| matches!(event, Event::Other { kind, .. } if kind == "settings-changed"));
        if settings_changed {
            self.invalidate();
            self.refresh_status();
        }
    }

    fn run_command(
        &mut self,
        id: &str,
        _ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "toggle" => {
                let cfg = self.config();
                let next = cfg.set_enabled(!cfg.enabled)?;
                let message = if next.enabled {
                    "AI Code Completion is on."
                } else {
                    "AI Code Completion is off."
                };
                host::log(LogLevel::Info, &format!("AI Code Completion: {message}"));
                self.cfg = Some(next.clone());
                self.state = State::Idle;
                self.last_error = None;
                self.last_error_kind = None;
                self.cached = None;
                self.retry_after = None;
                self.refresh_status_with(&next);
                host::notify(NotificationLevel::Info, "AI Code Completion", message);
                Ok(Some(message.to_owned()))
            }
            "test" => {
                let cfg = self.config();
                self.retry_after = None;
                self.cached = None;
                self.test_connection(&cfg).map(Some)
            }
            "select-model" => {
                let cfg = self.config();
                self.select_model(&cfg)
            }
            "status" => {
                let cfg = self.config();
                let message = self.status_text(&cfg);
                self.notify_output(NotificationLevel::Info, &message);
                Ok(Some(message))
            }
            "setup" => {
                let cfg = self.config();
                let message = format!(
                    "1. Open Settings › Editor › General › Inline Completion and enable it.\n\
                     2. Open Settings › Plugins › AI Code Completion.\n\
                     3. Choose the backend: Ollama, OpenAI or Custom.\n\
                     4. Ollama: `ollama serve` and `ollama pull {}`.\n\
                     5. Set the endpoint and model, then apply the value to approve the host.\n\
                     6. Use “AI Code Completion: Copy Model Name…” to list models.\n\
                     7. Run “AI Code Completion: Test Connection”.\n\n\
                     Current: {} · {}\n{}",
                    cfg.model,
                    cfg.backend.label(),
                    cfg.model,
                    cfg.endpoint
                );
                self.notify_output(NotificationLevel::Info, &message);
                Ok(Some(message))
            }
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }
}

fn short_model(model: &str) -> String {
    let mut short: String = model.chars().take(20).collect();
    if model.chars().count() > 20 {
        short.push('…');
    }
    short
}

register_plugin!(AiCompletion, providers);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::HttpResponse;
    use openidea_plugin::host::storage;
    use openidea_plugin::mock::MockHost;

    fn doc(text: &str) -> Document {
        Document {
            path: "/p/a.rs".into(),
            language: "rust".into(),
            version: 1,
            text: text.into(),
        }
    }

    fn host(capabilities: &[&str]) -> MockHost {
        let mut caps: Vec<&str> = capabilities.to_vec();
        if !caps.contains(&"storage") {
            caps.push("storage");
        }
        let host = MockHost::install().with_capabilities(&caps);
        host.set_setting("backend", "\"ollama\"");
        host.set_setting("endpoint", "\"http://localhost:11434\"");
        host.set_setting("model", "\"qwen2.5-coder:1.5b\"");
        host.set_setting("trigger", "\"before-punctuation\"");
        host.set_setting("fim", "\"none\"");
        host.set_setting("maxTokens", "64");
        host.set_setting("maxLines", "2");
        host.set_setting("timeoutMs", "4000");
        host.set_setting("skipGlobs", "[]");
        host
    }

    #[test]
    fn strips_an_echoed_suffix_and_keeps_the_suggestion() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|request| {
            let body: serde_json::Value =
                serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
            assert_eq!(body["suffix"], "\n}\n");
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"a + b\n}"}]}"#.to_vec(),
            })
        });
        let suggestion = AiCompletion::default()
            .inline_completion(
                &doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n"),
                Position::new(1, 4),
            )
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
        assert_eq!(
            host.requests()[0].url,
            "http://localhost:11434/v1/completions"
        );
    }

    #[test]
    fn mistral_auto_uses_fim_and_reads_the_chat_shape() {
        let host = host(&["events", "net:api.mistral.ai", "secrets"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("endpoint", "\"https://api.mistral.ai/v1\"");
        host.set_setting("model", "\"codestral-2508\"");
        host.set_secret("custom-api-key", "sk-mistral");
        host.on_fetch(|request| {
            assert_eq!(request.url, "https://api.mistral.ai/v1/fim/completions");
            let body: serde_json::Value =
                serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
            assert_eq!(body["suffix"], "\n}\n");
            assert!(body.get("messages").is_none());
            assert!(
                request
                    .headers
                    .contains(&("Authorization".into(), "Bearer sk-mistral".into()))
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"message":{"content":"a + b"}}]}"#.to_vec(),
            })
        });
        let suggestion = AiCompletion::default()
            .inline_completion(
                &doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n"),
                Position::new(1, 4),
            )
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
    }

    #[test]
    fn deepseek_fim_uses_its_beta_path_and_text_shape() {
        let host = host(&["events", "net:api.deepseek.com", "secrets"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("endpoint", "\"https://api.deepseek.com\"");
        host.set_setting("model", "\"deepseek-flash\"");
        host.set_secret("custom-api-key", "sk-deepseek");
        host.on_fetch(|request| {
            assert_eq!(request.url, "https://api.deepseek.com/beta/completions");
            let body: serde_json::Value =
                serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body["prompt"], "fn add(a: i32, b: i32) -> i32 {\n    ");
            assert_eq!(body["suffix"], "\n}\n");
            assert!(
                request
                    .headers
                    .contains(&("Authorization".into(), "Bearer sk-deepseek".into()))
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"a + b"}]}"#.to_vec(),
            })
        });
        let suggestion = AiCompletion::default()
            .inline_completion(
                &doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n"),
                Position::new(1, 4),
            )
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
    }

    #[test]
    fn an_explicit_completions_path_is_used_for_fim() {
        let host = host(&["events", "net:llm.example.com", "secrets"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("endpoint", "\"https://llm.example.com\"");
        host.set_setting("model", "\"codestral-2508\"");
        host.set_setting("completionsPath", "\"/custom/fim\"");
        host.set_secret("custom-api-key", "sk-test");
        host.on_fetch(|request| {
            assert_eq!(request.url, "https://llm.example.com/custom/fim");
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"a + b"}]}"#.to_vec(),
            })
        });
        let suggestion = AiCompletion::default()
            .inline_completion(
                &doc("fn add(a: i32, b: i32) -> i32 {\n    \n}\n"),
                Position::new(1, 4),
            )
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
    }

    #[test]
    fn toggle_is_kept_in_storage() {
        let host = host(&["events", "storage"]);
        let mut plugin = AiCompletion::default();
        plugin
            .run_command("toggle", &host.invocation(), None)
            .unwrap();
        assert_eq!(storage::get("enabled").unwrap().as_deref(), Some("false"));
        assert_eq!(host.status_items()[STATUS_ID].text, "AI: off");
        let suggestion = plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        assert!(suggestion.is_none());

        plugin
            .run_command("toggle", &host.invocation(), None)
            .unwrap();
        assert_eq!(storage::get("enabled").unwrap().as_deref(), Some("true"));
        assert!(host.status_items()[STATUS_ID].text.starts_with("AI: "));
        assert_ne!(host.status_items()[STATUS_ID].text, "AI: off");
    }

    #[test]
    fn a_missing_model_is_explained_once() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 404,
                headers: vec![],
                body: br#"{"error":"model 'qwen2.5-coder:1.5b' not found"}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_none()
        );
        assert!(
            plugin
                .last_error
                .as_deref()
                .unwrap()
                .contains("ollama pull")
        );
        assert_eq!(plugin.last_error_kind, Some(FailureKind::ModelMissing));
        assert!(
            plugin
                .inline_completion(&doc("let y = "), Position::new(0, 8))
                .is_none()
        );
        assert!(
            plugin
                .last_error
                .as_deref()
                .unwrap()
                .contains("ollama pull")
        );
    }

    #[test]
    fn openai_key_stays_at_openai() {
        let host = host(&["events", "net:api.openai.com", "net:localhost", "secrets"]);
        host.set_secret("api-key", "sk-test");
        host.set_setting("backend", "\"openai\"");
        host.set_setting("endpoint", "\"https://api.openai.com\"");
        host.set_setting("model", "\"gpt-3.5-turbo-instruct\"");
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        assert!(
            plugin
                .inline_completion(&doc("let x = "), Position::new(0, 8))
                .is_some()
        );
        assert!(
            host.requests()[0]
                .headers
                .contains(&("Authorization".into(), "Bearer sk-test".into()))
        );

        host.set_setting("backend", "\"custom\"");
        host.set_setting("endpoint", "\"https://localhost:9999\"");
        plugin.invalidate();
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let _ = plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        let sent = &host.requests()[1];
        assert!(!sent.headers.iter().any(|(name, _)| name == "Authorization"));
    }

    #[test]
    fn status_text_names_the_backend_and_model() {
        let _host = host(&["events", "storage"]);
        let plugin = AiCompletion::default();
        let cfg = Config::load();
        let text = plugin.status_text(&cfg);
        assert!(text.contains("Backend: Ollama"));
        assert!(text.contains("qwen2.5-coder:1.5b"));
        assert!(text.contains("API: auto"));
        assert!(text.contains("Languages: all"));
    }

    #[test]
    fn an_identical_context_is_served_from_the_cache() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        let first = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        let second = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        assert_eq!(first.insert_text, "x");
        assert_eq!(second.insert_text, "x");
        assert_eq!(host.requests().len(), 1, "the second call used the cache");
    }

    #[test]
    fn a_custom_server_falls_back_to_chat_completions() {
        let host = host(&["events", "net:localhost"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("endpoint", "\"https://localhost:9999\"");
        host.set_setting("model", "\"gpt-4o-mini\"");
        host.on_fetch(|request| {
            if request.url.ends_with("/v1/completions") {
                Ok(HttpResponse {
                    status: 404,
                    headers: vec![],
                    body: b"{}".to_vec(),
                })
            } else {
                assert!(request.url.ends_with("/v1/chat/completions"));
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: br#"{"choices":[{"message":{"content":"a + b"}}]}"#.to_vec(),
                })
            }
        });
        let mut plugin = AiCompletion::default();
        let suggestion = plugin
            .inline_completion(&doc("let x = "), Position::new(0, 8))
            .unwrap();
        assert_eq!(suggestion.insert_text, "a + b");
        assert_eq!(host.requests().len(), 2);
        assert!(host.requests()[1].url.ends_with("/v1/chat/completions"));
    }

    #[test]
    fn lists_models_for_the_picker() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|request| {
            assert!(request.url.ends_with("/api/tags"));
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"models":[{"name":"qwen2.5-coder:1.5b"},{"name":"codellama:7b"}]}"#
                    .to_vec(),
            })
        });
        let plugin = AiCompletion::default();
        let cfg = Config::load();
        let models = plugin.available_models(&cfg).unwrap();
        assert_eq!(models, vec!["codellama:7b", "qwen2.5-coder:1.5b"]);
    }

    #[test]
    fn lists_models_from_the_service_base_of_a_pasted_fim_url() {
        let host = host(&["events", "net:api.mistral.ai"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting("endpoint", "\"https://api.mistral.ai/v1/fim/completions\"");
        host.set_setting("model", "\"codestral-2508\"");
        host.on_fetch(|request| {
            assert_eq!(request.url, "https://api.mistral.ai/v1/models");
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"data":[{"id":"codestral-2508"}]}"#.to_vec(),
            })
        });
        let plugin = AiCompletion::default();
        let cfg = Config::load();
        let models = plugin.available_models(&cfg).unwrap();
        assert_eq!(models, vec!["codestral-2508"]);
    }

    #[test]
    fn lists_models_from_a_custom_route_under_a_gateway_v1() {
        let host = host(&["events", "net:llm.example.com"]);
        host.set_setting("backend", "\"custom\"");
        host.set_setting(
            "endpoint",
            "\"https://llm.example.com/gateway/v1/custom/fim\"",
        );
        host.set_setting("completionsPath", "\"/custom/fim\"");
        host.set_setting("model", "\"m\"");
        host.on_fetch(|request| {
            assert_eq!(
                request.url,
                "https://llm.example.com/gateway/v1/v1/models"
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"data":[{"id":"m"}]}"#.to_vec(),
            })
        });
        let plugin = AiCompletion::default();
        let cfg = Config::load();
        let models = plugin.available_models(&cfg).unwrap();
        assert_eq!(models, vec!["m"]);
    }

    #[test]
    fn lists_openai_models_with_the_openai_key() {
        let host = host(&["events", "net:api.openai.com", "secrets"]);
        host.set_secret("api-key", "sk-test");
        host.set_setting("backend", "\"openai\"");
        host.set_setting("endpoint", "\"https://api.openai.com\"");
        host.set_setting("model", "\"gpt-3.5-turbo-instruct\"");
        host.on_fetch(|request| {
            assert!(request.url.ends_with("/v1/models"));
            assert!(
                request
                    .headers
                    .contains(&("Authorization".into(), "Bearer sk-test".into()))
            );
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"data":[{"id":"gpt-4o-mini"},{"id":"gpt-3.5-turbo-instruct"}]}"#
                    .to_vec(),
            })
        });
        let plugin = AiCompletion::default();
        let cfg = Config::load();
        let models = plugin.available_models(&cfg).unwrap();
        assert_eq!(models, vec!["gpt-3.5-turbo-instruct", "gpt-4o-mini"]);
    }

    #[test]
    fn the_model_picker_copies_the_choice() {
        let host = host(&["events", "net:localhost", "clipboard"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"models":[{"name":"codellama:7b"}]}"#.to_vec(),
            })
        });
        host.answer_next_prompt(Some(&["codellama:7b"]));
        let mut plugin = AiCompletion::default();
        let message = plugin
            .run_command("select-model", &host.invocation(), None)
            .unwrap()
            .unwrap();
        assert!(message.contains("Copied"));
        assert_eq!(host.clipboard().as_deref(), Some("codellama:7b"));
    }

    #[test]
    fn test_connection_notifies_with_the_result() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: br#"{"choices":[{"text":"x"}]}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        plugin
            .run_command("test", &host.invocation(), None)
            .unwrap();
        assert!(
            host.notifications_with_actions()
                .iter()
                .any(|n| n.notification.body.contains("Connected. Suggestion: x"))
        );
        let status = host.status_items();
        assert!(
            status[STATUS_ID]
                .tooltip
                .as_deref()
                .unwrap_or_default()
                .contains("Last test")
        );
    }

    #[test]
    fn reports_once_and_sets_the_status_bar() {
        let host = host(&["events", "net:localhost"]);
        host.on_fetch(|_| {
            Ok(HttpResponse {
                status: 404,
                headers: vec![],
                body: br#"{"error":"model 'qwen2.5-coder:1.5b' not found"}"#.to_vec(),
            })
        });
        let mut plugin = AiCompletion::default();
        plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        let status = host.status_items();
        assert_eq!(status[STATUS_ID].text, "AI: error");
        assert_eq!(host.notifications_with_actions().len(), 1);

        plugin.retry_after = None;
        plugin.inline_completion(&doc("let y = "), Position::new(0, 8));
        assert_eq!(
            host.notifications_with_actions().len(),
            1,
            "the same failure kind is not announced twice"
        );
    }
}
