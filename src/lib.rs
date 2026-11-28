//! AI Completion for OpenIDEA: inline suggestions from Ollama, OpenAI or any
//! OpenAI-compatible `/v1/completions` endpoint (fill-in-the-middle with
//! `prompt` + `suffix`). The IDE cancels a request as soon as the user types on;
//! the API key is filled in by the IDE (`{{secret:api-key}}`) and never seen here.

mod backend;
mod config;
mod errors;
mod postprocess;
mod prompt;

use openidea_plugin::host;
use openidea_plugin::providers::{Document, InlineSuggestion, Providers};
use openidea_plugin::{
    Context, Error, Event, EventKind, HttpRequest, Invocation, LogLevel, NotificationAction,
    NotificationLevel, Plugin, Position, StatusItem, StatusMenuEntry, register_plugin,
};

use config::Config;
use errors::{Failure, FailureKind};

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
    }

    fn refresh_status(&mut self) {
        let cfg = self.config();
        self.refresh_status_with(&cfg);
    }

    fn refresh_status_with(&self, cfg: &Config) {
        let (text, tooltip) = if !cfg.enabled {
            (
                "AI: off".to_owned(),
                "AI Completion is off. Click to enable it.".to_owned(),
            )
        } else if self.state == State::Error {
            (
                "AI: error".to_owned(),
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "AI Completion could not reach the model.".to_owned()),
            )
        } else {
            (
                format!("AI: {}", short_model(&cfg.model)),
                format!(
                    "{} · {}\n{}\nClick to enable or disable.",
                    cfg.backend.label(),
                    cfg.model,
                    cfg.endpoint
                ),
            )
        };

        let item = StatusItem {
            text,
            tooltip: Some(tooltip),
            command: Some("toggle".into()),
        };
        let toggle = if cfg.enabled {
            "Disable AI Completion"
        } else {
            "Enable AI Completion"
        };
        let menu = vec![
            StatusMenuEntry::action(toggle, "toggle"),
            StatusMenuEntry::action("Test connection", "test"),
            StatusMenuEntry::Separator,
            StatusMenuEntry::Header(format!("{} · {}", cfg.backend.label(), cfg.model)),
            StatusMenuEntry::action("Show status", "status"),
        ];
        if host::set_status_item_menu(STATUS_ID, &item, &menu).is_err() {
            host::set_status_item(STATUS_ID, &item);
        }
    }

    fn success(&mut self, cfg: &Config) {
        let was_error = self.state != State::Ok;
        let had_error = self.last_error.take().is_some();
        self.last_error_kind = None;
        self.state = State::Ok;
        if had_error {
            host::notify(
                NotificationLevel::Info,
                "AI Completion",
                "Suggestions are working again.",
            );
        }
        if was_error {
            self.refresh_status_with(cfg);
        }
    }

    fn report(&mut self, failure: Failure, cfg: &Config) {
        let message = failure.hint(cfg);
        host::log(LogLevel::Warn, &format!("AI Completion: {message}"));

        let changed = self.last_error_kind != Some(failure.kind);
        self.last_error = Some(message.clone());
        self.last_error_kind = Some(failure.kind);
        self.state = State::Error;

        if changed {
            let actions = [
                NotificationAction::new("Test connection", "test"),
                NotificationAction::new("Show status", "status"),
            ];
            if host::notify_with_actions(
                NotificationLevel::Warning,
                "AI Completion",
                &message,
                &actions,
            )
            .is_err()
            {
                host::notify(NotificationLevel::Warning, "AI Completion", &message);
            }
        }
        self.refresh_status_with(cfg);
    }

    fn test_connection(&mut self, cfg: &Config) -> Result<String, Error> {
        let prompt = backend::test_prompt();
        let request = match backend::request(cfg, &prompt) {
            Ok(request) => request,
            Err(failure) => {
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                return Ok(message);
            }
        };

        let mut http = HttpRequest::post(&request.url, request.body.clone())
            .header("Content-Type", "application/json");
        if let Some((name, value)) = request.auth {
            http = http.header(name, &value);
        }
        http.timeout_ms = Some(cfg.timeout_ms);

        match host::fetch(&http) {
            Ok(response) if response.status == 200 => match backend::suggestion(&response.text()) {
                Ok(Some(raw)) => {
                    let text = postprocess::clean(&raw, &prompt.document_suffix, cfg.max_lines)
                        .unwrap_or_default();
                    let message = if text.is_empty() {
                        "Connected. The model returned no text.".to_owned()
                    } else {
                        format!(
                            "Connected. Suggestion: {}",
                            text.lines().next().unwrap_or("")
                        )
                    };
                    self.success(cfg);
                    host::notify(NotificationLevel::Info, "AI Completion", &message);
                    Ok(message)
                }
                Ok(None) => {
                    self.success(cfg);
                    let message = "Connected. The model returned no suggestion.";
                    host::notify(NotificationLevel::Info, "AI Completion", message);
                    Ok(message.to_owned())
                }
                Err(failure) => {
                    let message = failure.hint(cfg);
                    self.report(failure, cfg);
                    Ok(message)
                }
            },
            Ok(response) => {
                let failure = Failure::from_response(&response, cfg);
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                Ok(message)
            }
            Err(Error::Cancelled) => Ok("Test cancelled.".to_owned()),
            Err(error) => {
                let failure = Failure::from_error(error, cfg)
                    .unwrap_or_else(|| Failure::invalid("The request was cancelled."));
                let message = failure.hint(cfg);
                self.report(failure, cfg);
                Ok(message)
            }
        }
    }

    fn status_text(&self, cfg: &Config) -> String {
        let trigger = match cfg.trigger {
            config::Trigger::LineEnd => "line-end",
            config::Trigger::BeforePunctuation => "before-punctuation",
            config::Trigger::Always => "always",
        };
        let fim = match cfg.fim.resolve(&cfg.model) {
            config::Fim::Qwen => "qwen",
            config::Fim::CodeLlama => "codellama",
            config::Fim::None | config::Fim::Auto => "none",
        };
        let mut lines = vec![
            format!("Enabled: {}", if cfg.enabled { "yes" } else { "no" }),
            format!("Backend: {}", cfg.backend.label()),
            format!("Endpoint: {}", cfg.endpoint),
            format!("Model: {}", cfg.model),
            format!("Trigger: {trigger}"),
            format!("FIM: {fim}"),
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
        let cfg = self.config();
        if !cfg.enabled {
            return None;
        }
        let prompt = prompt::build(doc, at, &cfg)?;

        let request = match backend::request(&cfg, &prompt) {
            Ok(request) => request,
            Err(failure) => {
                self.report(failure, &cfg);
                return None;
            }
        };

        let mut http = HttpRequest::post(&request.url, request.body)
            .header("Content-Type", "application/json");
        if let Some((name, value)) = request.auth {
            http = http.header(name, &value);
        }
        http.timeout_ms = Some(cfg.timeout_ms);

        match host::fetch(&http) {
            Ok(response) if response.status == 200 => match backend::suggestion(&response.text()) {
                Ok(Some(raw)) => {
                    let text = postprocess::clean(&raw, &prompt.document_suffix, cfg.max_lines)?;
                    self.success(&cfg);
                    Some(InlineSuggestion {
                        insert_text: text,
                        replace: None,
                    })
                }
                Ok(None) => {
                    self.success(&cfg);
                    None
                }
                Err(failure) => {
                    self.report(failure, &cfg);
                    None
                }
            },
            Ok(response) => {
                self.report(Failure::from_response(&response, &cfg), &cfg);
                None
            }
            // Superseded by the next keystroke: nothing to report.
            Err(Error::Cancelled) => None,
            Err(error) => {
                if let Some(failure) = Failure::from_error(error, &cfg) {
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
        self.refresh_status();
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
                    "AI Completion is on."
                } else {
                    "AI Completion is off."
                };
                self.cfg = Some(next.clone());
                self.state = State::Idle;
                self.last_error = None;
                self.last_error_kind = None;
                self.refresh_status_with(&next);
                host::notify(NotificationLevel::Info, "AI Completion", message);
                Ok(Some(message.to_owned()))
            }
            "test" => {
                let cfg = self.config();
                self.test_connection(&cfg).map(Some)
            }
            "status" => {
                let cfg = self.config();
                let message = self.status_text(&cfg);
                host::notify(NotificationLevel::Info, "AI Completion", &message);
                Ok(Some(message))
            }
            "setup" => {
                let cfg = self.config();
                let message = format!(
                    "1. Open Settings › Editor › General › Inline Completion and enable it.\n\
                     2. Open Settings › Plugins › AI Completion.\n\
                     3. Choose the backend: Ollama, OpenAI or Custom.\n\
                     4. Ollama: `ollama serve` and `ollama pull {}`.\n\
                     5. Set the endpoint and model, then apply the value to approve the host.\n\
                     6. Run “AI Completion: Test Connection”.\n\n\
                     Current: {} · {}\n{}",
                    cfg.model,
                    cfg.backend.label(),
                    cfg.model,
                    cfg.endpoint
                );
                host::notify(NotificationLevel::Info, "AI Completion", &message);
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
    fn toggle_is_kept_in_storage() {
        let host = host(&["events", "storage"]);
        let mut plugin = AiCompletion::default();
        plugin
            .run_command("toggle", &host.invocation(), None)
            .unwrap();
        assert_eq!(storage::get("enabled").unwrap().as_deref(), Some("false"));
        let suggestion = plugin.inline_completion(&doc("let x = "), Position::new(0, 8));
        assert!(suggestion.is_none());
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
    }
}
