# Changelog

## 0.2.0

- Settings page: backend, endpoint, model, API mode, trigger, FIM format,
  token/line limits, timeout, prefix/suffix context, language filter and skip
  globs.
- Status bar item with enable/disable, test connection, model listing and a
  status report; shown at startup.
- Actionable, throttled error notifications (Ollama offline, missing model,
  denied host, 401/403, 429, timeout, context length).
- A visible **AI Completion output panel**: Test connection, status, setup help
  and the first request/result/error of each plugin instance are written there;
  Test and Status open it automatically.
- Custom OpenAI-compatible endpoints, approved through the `endpoint` setting.
- `/v1/chat/completions` fallback and automatic chat for modern OpenAI models.
- One-entry response cache and a short retry cooldown after failures.
- Model listing from Ollama `/api/tags` and OpenAI-compatible `/v1/models`.
- Suffix-echo removal, continuation-line indentation, code-fence stripping.
- Secret/generated-file skip list, separate OpenAI and custom API keys.
- Russian UI catalog for manifest and settings text.
- Verified with `openidea-plugin check` (component API 1.18) and packed as a
  signed `.oiplugin`.
