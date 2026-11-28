# AI Completion (OpenIDEA plugin fork)

Inline (ghost text) completion from a local Ollama model, OpenAI, or any
OpenAI-compatible `/v1/completions` endpoint. This is a fork of the official
`openidea.ai-completion` example plugin, extended into a usable tool.

## What is different from the official 0.1.0

- **Settings page** under Settings › Plugins › AI Completion: backend, endpoint,
  model, API (`auto`/`completions`/`chat`), trigger mode, FIM format, token/line
  limits, timeout, prefix/suffix context, language filter and skip globs.
  No more editing storage through commands.
- **Status bar item** with the current model, an error state, and a menu
  (enable/disable, test connection, copy a model name, show status).
- **Actionable errors** instead of silent log lines: Ollama not running,
  model missing (`ollama pull …`), denied network grant, 401/429, timeout.
  Notifications are sent once per error kind, not on every keystroke.
- **Custom endpoints** through `net:setting:endpoint`: LM Studio, llama.cpp,
  vLLM, OpenRouter, a corporate gateway. The IDE asks the user to approve the
  host when the endpoint setting is applied.
- **Chat fallback**: a custom server without `/v1/completions` is retried on
  `/v1/chat/completions`; modern OpenAI models use chat automatically.
- **One-entry cache** keyed by prefix, suffix and model settings, so the same
  context is not sent twice.
- **Ollama model picker**: “AI Completion: Copy Model Name…” lists
  `ollama list` results or `/v1/models` from an OpenAI-compatible server and
  copies the chosen name for the settings page.
- **Separate API keys** for OpenAI (`api-key`) and custom hosts
  (`custom-api-key`); the OpenAI key is never sent to another host.
- **Suffix-echo fix**: Ollama sometimes returns `a + b\n}` for a document that
  already has `}` after the caret. The fork strips the echoed suffix instead of
  duplicating the closing brace.
- **Safer defaults**: `.env`, keys, certificates, `node_modules`, `dist`,
  `target`, `vendor` and minified files are never sent to a model.
- **Prompt safety**: no requests in the middle of a word; configurable trigger
  (`line-end`, `before-punctuation`, `always`); configurable FIM templates for
  servers that pass prompts through raw.

## Build

```sh
rustup target add wasm32-wasip2
cargo test
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/depishev_openidea_ai_completion.wasm dist/plugin.wasm
```

The SDK is pinned to OpenIDEA `v0.1.55` (plugin API 1.18) in `Cargo.toml`.

## Install for development

The plugin is linked, not installed from the marketplace. Either:

- run `openidea-plugin link /path/to/openidea-ai-completion`, or
- add the folder to `links.json` in the IDE's plugins directory:

```json
{
  "paths": ["/Users/depishev/Documents/pet-repositories/openidea-ai-completion"]
}
```

Then open **Settings › Plugins** and press **Reload**. Approve the requested
capabilities (`events`, `storage`, and the network hosts you use). If the
official **AI Completion** is still enabled, disable it: two inline-completion
providers would both answer.

## Package

`./pack.sh` builds the component, runs `openidea-plugin check` and writes a
signed `.oiplugin`. It needs the `openidea-plugin` tool and a publisher key:

```sh
cargo install --locked --git https://github.com/l0ng-ai/openidea \
  --tag v0.1.55 ide-host --bin openidea-plugin
openidea-plugin keygen depishev.key
./pack.sh depishev.key
```

The publisher id must be `depishev`, matching the plugin id
`depishev.ai-completion`.

A signed package is built in the repository root as
`depishev.ai-completion-0.2.0.oiplugin`. The signing key is `depishev.key`
(ignored by git — keep it secret and back it up; losing it means future
updates cannot be signed by the same publisher).

## Configure

1. Open **Settings › Editor › General › Inline Completion** and enable it.
2. Open **Settings › Plugins › AI Completion**:
   - Backend: Ollama / OpenAI / Custom.
   - Endpoint: empty for the default (`http://localhost:11434` or
     `https://api.openai.com`); enter a URL for a custom server.
   - Model: empty for the backend default (`qwen2.5-coder:1.5b` or
     `gpt-3.5-turbo-instruct`).
   - API: `auto` (recommended), `completions` or `chat`.
   - For Ollama: `ollama serve` and `ollama pull qwen2.5-coder:1.5b`.
3. Run **AI Completion: Test Connection** from Find Action or the status bar
   menu. **AI Completion: Copy Model Name…** lists the models reported by
   Ollama (`/api/tags`) or an OpenAI-compatible server (`/v1/models`).
4. In the editor, type at the end of a line, pause, and accept with `Tab`.

## Where to see what happened

**AI Completion: Test Connection**, **Show Status**, **Setup Help** and
**Show Output** write to the **AI Completion** output panel and open it. The
first provider call, the first suggestion or an error is also written there, so
a missing ghost text can be diagnosed without the log file.

Plugin notifications are controlled by **Settings › Appearance & Behavior ›
Notifications**. If the **Plugins** group is set to `none` (the default in some
installations), balloons are suppressed even though the plugin sends them; the
output panel and the status bar still update. Set the group to `balloon` or
`sticky`, or use `groups.plugins.display = "balloon"` in `settings.toml`.

`auto` FIM keeps the server-side `suffix` field. Pick `qwen` or `codellama`
only if your server passes prompts through raw; Ollama's current OpenAI and
native endpoints already handle `suffix` themselves.

## Commands

- `AI Completion: Enable / Disable` — also the status bar click.
- `AI Completion: Test Connection`
- `AI Completion: Copy Model Name…` — lists models and copies the name.
- `AI Completion: Show Status` — writes the effective config to the output panel.
- `AI Completion: Show Output` — opens the AI Completion output panel.
- `AI Completion: Setup Help`

## License

Apache-2.0. Based on the official OpenIDEA `ai-completion` plugin.

## Кратко по-русски

1. Запустите OpenIDEA, откройте **Settings › Plugins** и нажмите **Reload**.
   Появится **AI Completion (fork)**; выдайте права.
2. Отключите официальный **AI Completion**, чтобы не было двух провайдеров.
3. В **Settings › Plugins › AI Completion** выберите backend `ollama`,
   endpoint и model можно оставить пустыми — подставятся
   `http://localhost:11434` и `qwen2.5-coder:1.5b`.
4. В **Settings › Editor › General › Inline Completion** включите подсказки.
5. Запустите **AI Completion: Test Connection**. В редакторе встаньте в конец
   строки и подождите; `Tab` принимает подсказку, `Esc` скрывает.
6. Если подсказок нет, откройте **AI Completion: Show Output** — там видно,
   дошёл ли запрос до модели и что она вернула.
7. Всплывающие уведомления плагина включаются в
   **Settings › Appearance & Behavior › Notifications** — группа **Plugins**
   должна быть `balloon` или `sticky`, а не `none`.

