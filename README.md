# AI Code Completion
![Downloads](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fgithub.com%2Fl0ng-ai%2Fopenidea-plugins%2Freleases%2Fdownload%2Findex%2Findex.json&query=%24.plugins%5B189%5D.downloads&label=Downloads)

Inline (ghost text) completion from a local Ollama model, OpenAI, or any
OpenAI-compatible `/v1/completions` endpoint. This plugin is based on the official
`openidea.ai-completion` example plugin, extended into a usable tool.

## What is different from the official 0.1.0

- **Settings page** under Settings › Plugins › AI Code Completion: backend, endpoint,
  model, API (`auto`/`completions`/`chat`), completions path, trigger mode, FIM prompt format, token/line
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
- **Ollama model picker**: “AI Code Completion: Copy Model Name…” lists
  `ollama list` results or `/v1/models` from an OpenAI-compatible server and
  copies the chosen name for the settings page.
- **Separate API keys** for OpenAI (`api-key`) and custom hosts
  (`custom-api-key`); the OpenAI key is never sent to another host.
- **Suffix-echo fix**: Ollama sometimes returns `a + b\n}` for a document that
  already has `}` after the caret. The plugin strips the echoed suffix instead of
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
`depishev.ai-completion-0.3.0.oiplugin`. The signing key is `depishev.key`
(ignored by git — keep it secret and back it up; losing it means future
updates cannot be signed by the same publisher).

## Configure

1. Open **Settings › Editor › General › Inline Completion** and enable it.
2. Open **Settings › Plugins › AI Code Completion**:
   - Backend: Ollama / OpenAI / Custom.
   - Endpoint: empty for the default (`http://localhost:11434` or
     `https://api.openai.com`); enter a URL for a custom server.
   - Model: empty for the backend default (`qwen2.5-coder:1.5b` or
     `gpt-3.5-turbo-instruct`).
   - API: `auto` (recommended), `completions` or `chat`.
   - Completions path: empty for the host default (`/v1/completions`, or the FIM
     path on Mistral Codestral and DeepSeek); set it to the exact path of another
     server, e.g. `/v1/fim/completions` or `/beta/completions`.
   - For Ollama: `ollama serve` and `ollama pull qwen2.5-coder:1.5b`.
3. Run **AI Code Completion: Test Connection** from Find Action or the status bar
   menu. **AI Code Completion: Copy Model Name…** lists the models reported by
   Ollama (`/api/tags`) or an OpenAI-compatible server (`/v1/models`).
4. In the editor, type at the end of a line, pause, and accept with `Tab`.

### FIM servers

Some providers expose fill-in-the-middle on their own path. The plugin only
changes the URL; the request stays `prompt` + `suffix` and the response may be
`choices[0].text` or `choices[0].message.content`.

| Provider                  | Endpoint                  | Completions path | Model            |
| ------------------------- | ------------------------- | ---------------- | ---------------- |
| Ollama / OpenAI-compatible | as configured            | empty (`/v1/completions`) | any             |
| Mistral Codestral         | `https://api.mistral.ai`  | empty (detected: `/v1/fim/completions`) | `codestral-2508` |
| DeepSeek                  | `https://api.deepseek.com`| empty (detected: `/beta/completions`)   | `deepseek-flash` |
| Other FIM server          | its origin                | its path (e.g. `/custom/fim`)           | its model        |

A non-empty **Completions path** wins over detection; the endpoint is the
origin (for DeepSeek, set the path to `/beta/completions`, not `/beta` in the
endpoint). Use **Custom endpoint API key** for Mistral and DeepSeek.

For a server that needs FIM tokens inside the prompt instead of a server-side
suffix, keep the path and choose the matching **FIM prompt format** (`qwen` or
`codellama`).

## Notifications

**AI Code Completion: Test Connection**, **Show Status**, **Setup Help** and errors
are shown as IDE notifications. The status bar tooltip also keeps the last test
result. Per-call details (provider call, HTTP status, raw response, errors) stay
in the plugin log (`Help › Show Log in Finder`).

Plugin notifications are controlled by **Settings › Appearance & Behavior ›
Notifications**. If the **Plugins** group is set to `none`, balloons are
suppressed even though the plugin sends them. Set the group to `balloon` or
`sticky` (or `groups.plugins.display = "balloon"` in `settings.toml`), and keep
`balloons = true`.

`auto` FIM keeps the server-side `suffix` field. Pick `qwen` or `codellama`
only if your server passes prompts through raw; Ollama's current OpenAI and
native endpoints already handle `suffix` themselves.

## Permissions

- `events` (required): listen for the IDE's `settings-changed` event so the
  status bar and cached configuration refresh. No file contents leave the
  plugin for this.
- `storage` (required): remember the on/off switch between restarts.
- `net:localhost` (optional): send the code around the caret to a local Ollama
  server at `http://localhost:11434`.
- `net:api.openai.com` (optional): send the same context to OpenAI when the
  user selects that backend.
- `net:setting:endpoint` / `net.http:setting:endpoint` (optional): reach a
  custom OpenAI-compatible server. The user enters the endpoint in Settings and
  the IDE asks them to approve that host; plain HTTP is a separate approval.
- `secrets` (optional): keep the OpenAI or custom endpoint API key in the
  system keychain. The OpenAI key is only sent to `api.openai.com`; the custom
  key only to the configured endpoint.
- `clipboard` (optional): copy a model name chosen in the model picker so the
  user can paste it into the Model setting.

There are no `process:`, `fs.*` or `project.write` capabilities. The plugin
never writes files outside its own storage.

## Commands

- `AI Code Completion: Enable / Disable` — also the status bar click.
- `AI Code Completion: Test Connection`
- `AI Code Completion: Copy Model Name…` — lists models and copies the name.
- `AI Code Completion: Show Status` — shows the effective configuration.
- `AI Code Completion: Setup Help`

## License

Apache-2.0. Based on the official OpenIDEA `ai-completion` plugin.

## Кратко по-русски

1. Запустите OpenIDEA, откройте **Settings › Plugins** и нажмите **Reload**.
   Появится **AI Code Completion**; выдайте права.
2. Отключите официальный **AI Completion**, чтобы не было двух провайдеров.
3. В **Settings › Plugins › AI Code Completion** выберите backend `ollama`,
   endpoint и model можно оставить пустыми — подставятся
   `http://localhost:11434` и `qwen2.5-coder:1.5b`.
4. В **Settings › Editor › General › Inline Completion** включите подсказки.
5. Запустите **AI Code Completion: Test Connection**. В редакторе встаньте в конец
   строки и подождите; `Tab` принимает подсказку, `Esc` скрывает.
6. Если подсказок нет, проверьте уведомление и tooltip статус-бара, а подробности
   запроса смотрите в `Help › Show Log in Finder` по строкам `AI Code Completion`.
7. Всплывающие уведомления плагина включаются в
   **Settings › Appearance & Behavior › Notifications** — группа **Plugins**
   должна быть `balloon` или `sticky`, а не `none`.

