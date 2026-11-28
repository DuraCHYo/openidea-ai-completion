#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

# Requires the openidea-plugin tool:
#   cargo install --locked --git https://github.com/l0ng-ai/openidea \
#     --tag v0.1.55 ide-host --bin openidea-plugin
#
# The publisher must match the plugin id prefix (`depishev`).
KEY="${1:-depishev.key}"

if ! command -v openidea-plugin >/dev/null 2>&1; then
  echo "openidea-plugin is not installed; see the comment at the top of this script" >&2
  exit 1
fi
if [ ! -f "$KEY" ]; then
  echo "no signing key at $KEY; create one with:" >&2
  echo "  openidea-plugin keygen $KEY" >&2
  exit 1
fi

./build.sh
openidea-plugin check .
openidea-plugin pack . --key "$KEY" --publisher depishev
