# Publishing AI Code Completion

The plugin is published as a signed `.oiplugin` package through the community
registry at [l0ng-ai/openidea-plugins](https://github.com/l0ng-ai/openidea-plugins).

## Identity

- plugin id: `depishev.ai-completion`
- display name: `AI Code Completion`
- publisher id: `depishev`
- signing key: `depishev.key` (secret, ignored by git)
- public key: `rgXOBOjQ/KRRv4EOeMMJB3A75j1XzGIMsm916uWK8ns=`

The publisher id must remain the prefix of the plugin id. If you ever change the
publisher, you need a new key and a new plugin id.

## 1. Build and sign

```sh
./pack.sh depishev.key
shasum -a 256 depishev.ai-completion-0.3.0.oiplugin
```

`pack.sh` runs the tests, builds `dist/plugin.wasm`, runs
`openidea-plugin check` and writes the signed package.

## 2. Put the repository on GitHub

From the plugin directory:

```sh
gh repo create <github-login>/openidea-ai-completion --public --source=. --remote=origin --push
```

Use your own GitHub account in `owners` below, even if the publisher id is
`depishev`.

## 3. Attach the package to a release

```sh
gh release create v0.3.0 \
  depishev.ai-completion-0.3.0.oiplugin \
  --title "AI Code Completion 0.3.0" \
  --notes "First public release."
```

The asset URL becomes:

```text
https://github.com/<github-login>/openidea-ai-completion/releases/download/v0.3.0/depishev.ai-completion-0.3.0.oiplugin
```

> **“We don’t support that file type” on GitHub.** GitHub’s release-notes
> editor only accepts the file types it can preview (images, documents,
> archives). Drop the `.oiplugin` into the **Attach binaries** area at the
> bottom of the release form, not into the description box. If the attach area
> still refuses it, rename the file to `.zip` — the package is already a zip
> with the manifest at its root, and `openidea-plugin check` accepts it:
> ```sh
> cp depishev.ai-completion-0.3.0.oiplugin depishev.ai-completion-0.3.0.zip
> openidea-plugin check depishev.ai-completion-0.3.0.zip
> ```
> Upload the `.zip` and use its URL and SHA-256 in the registry entry. You can
> also bypass the web form with `gh release upload v0.3.0 <file>` or the
> GitHub releases API.

## 4. Add the registry entries

Fork and clone `l0ng-ai/openidea-plugins`, then add:

`publishers/depishev.toml`

```toml
name = "depishev"
owners = ["<github-login>"]
keys = ["rgXOBOjQ/KRRv4EOeMMJB3A75j1XzGIMsm916uWK8ns="]
revoked-keys = []
```

`plugins/depishev.ai-completion.toml`

```toml
repository = "https://github.com/<github-login>/openidea-ai-completion"

[[versions]]
version = "0.3.0"
package = "https://github.com/<github-login>/openidea-ai-completion/releases/download/v0.3.0/depishev.ai-completion-0.3.0.oiplugin"
sha256 = "<sha-256 from step 1>"
```

Commit, push and open the pull request:

```sh
git checkout -b add-ai-code-completion
git add publishers/depishev.toml plugins/depishev.ai-completion.toml
git commit -m "Add AI Code Completion"
gh pr create --title "Add AI Code Completion" --body "Signed plugin package."
```

The registry CI downloads the package, checks the SHA-256, verifies the
signature and runs `openidea-plugin check`. The default marketplace merges the
registry index within the hour; users can also use **Rescan Plugins** in
Settings › Plugins.

## 5. Release a new version

1. Bump `version` in `plugin.toml` and `Cargo.toml`.
2. Run `./pack.sh depishev.key`.
3. Create a new GitHub release with the new `.oiplugin`.
4. Add a new `[[versions]]` entry to `plugins/depishev.ai-completion.toml` with
   the new package URL and SHA-256; keep older entries while older IDEs need
   them.

## Key safety

`depishev.key` is the only thing that can sign updates. Back it up somewhere
safe. If it is lost, generate a new key, add it to `keys` in the publisher file
with an endorsement from the old key (`openidea-plugin endorse`), and keep the
old public key for existing installs.
