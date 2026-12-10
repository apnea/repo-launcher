#!/usr/bin/env bash
# Fill one group of repos.toml from the git repositories found in a directory.
#
#   ./import.sh <group> <directory> [--depth N]
#
# Examples:
#   ./import.sh personal ~/src
#   ./import.sh upstream ~/src/upstream --depth 2
#
# Only that group is rewritten. Repos it listed before that are no longer on
# disk are dropped; everything else in repos.toml is left exactly as it is.
set -euo pipefail

cd "$(dirname "$0")"
export REPO_LAUNCHER_HOME="$PWD"

if [ "$#" -eq 0 ] || [ "$1" = "-h" ] || [ "$1" = "--help" ]; then
    sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
fi

if [ -x "$HOME/.local/bin/repo-launcher" ]; then
    BIN="$HOME/.local/bin/repo-launcher"
elif [ -x target/release/repo-launcher ]; then
    BIN="$PWD/target/release/repo-launcher"
elif [ -x target/debug/repo-launcher ]; then
    BIN="$PWD/target/debug/repo-launcher"
else
    echo "repo-launcher is not built yet; run ./install.sh first" >&2
    exit 1
fi

exec "$BIN" import "$@"
