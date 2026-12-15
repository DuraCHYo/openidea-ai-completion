# Changelog


## 0.4.1

- Fixed plugin.toml version for publish plugin 

## 0.4.0

- Add a **Completions path** setting for servers whose fill-in-the-middle lives
  on its own route: Mistral Codestral (`/v1/fim/completions`), DeepSeek
  (`/beta/completions`) and any other path. The host/model defaults cover
  Mistral Codestral and DeepSeek; an explicit path wins.
- Completions accept both `choices[0].text` and the chat-shaped
  `choices[0].message.content`, so Mistral's FIM response works without a
  provider-specific API mode.

## 0.3.0

- Renamed to **AI Code Completion** for the public marketplace.
- First public signed release.
- `trigger = always` now also completes inside a word.
- The status bar tooltip keeps the last Test Connection result.
- Results and errors are shown as IDE notifications; the separate output panel
  was removed.

## 0.2.0

- Settings page: backend, endpoint, model, API mode, trigger, FIM format,
  token/line limits, timeout, prefix/suffix context, language filter and skip
  globs.
- Status bar item with enable/disable, test connection, model listing and a
  status report; shown at startup.
- Actionable, throttled error notifications (Ollama offline, missing model,
  denied host, 401/403, 429, timeout, context length).
- Test, status and setup results are shown as IDE notifications; per-call
  details stay in the plugin log.
- Custom OpenAI-compatible endpoints, approved through the `endpoint` setting.
- `/v1/chat/completions` fallback and automatic chat for modern OpenAI models.
- One-entry response cache and a short retry cooldown after failures.
- Model listing from Ollama `/api/tags` and OpenAI-compatible `/v1/models`.
- Suffix-echo removal, continuation-line indentation, code-fence stripping.
- Secret/generated-file skip list, separate OpenAI and custom API keys.
- Russian UI catalog for manifest and settings text.
- Verified with `openidea-plugin check` (component API 1.18) and packed as a
  signed `.oiplugin`.
