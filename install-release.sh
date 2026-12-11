#!/usr/bin/env bash
# Install a prebuilt repo-launcher: no build, no root.
#
#   ./install-release.sh [--port N] [declaration]
#
# The optional declaration is a repos.toml to install: a local path or an
# https:// URL. It is only installed when
# ~/.config/repo-launcher/repos.toml does not exist yet; a declaration
# already on the machine is never overwritten. Without one, the page shows
# its usual hint and you add trees by hand.
#
# Requirements of the machine itself: a COSMIC desktop session, and
# ghostty, codium and git in PATH. This script warns when they are missing
# and installs anyway.
set -euo pipefail

PORT=4747
DECL_SRC=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --port) PORT="${2:?--port needs a value}"; shift 2 ;;
        -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) DECL_SRC="$1"; shift ;;
    esac
done

HERE="$(cd "$(dirname "$0")" && pwd)"
[ -x "$HERE/repo-launcher" ] || { echo "no repo-launcher binary next to this script; extract the whole release tarball first" >&2; exit 1; }

step() { printf '\n== %s\n' "$*"; }

for command in ghostty codium git; do
    if ! command -v "$command" >/dev/null 2>&1; then
        echo "warning: $command is not in PATH; launching repos will not fully work" >&2
    fi
done

BIN="$HOME/.local/bin/repo-launcher"
step "Installing $BIN ($(cat "$HERE/VERSION"))"
install -Dm755 "$HERE/repo-launcher" "$BIN"

UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
UNIT="$UNIT_DIR/repo-launcher.service"
step "Installing $UNIT"
mkdir -p "$UNIT_DIR"
# Fill in the @NAME@ placeholders of the unit template, one line at a time.
render() {
    local template="$1" line pair name value
    shift
    while IFS= read -r line || [ -n "$line" ]; do
        for pair in "$@"; do
            name="${pair%%=*}"
            value="${pair#*=}"
            line="${line//"@$name@"/$value}"
        done
        printf '%s\n' "$line"
    done < "$template"
}
render "$HERE/repo-launcher.service" "BIN=$BIN" "PORT=$PORT" > "$UNIT"

DECL_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/repo-launcher"
DECL="$DECL_DIR/repos.toml"
if [ -n "$DECL_SRC" ]; then
    if [ -f "$DECL" ]; then
        step "Declaration"
        echo "There is already a declaration at $DECL; leaving it alone."
    else
        step "Installing your declaration at $DECL"
        mkdir -p "$DECL_DIR"
        case "$DECL_SRC" in
            http://*|https://*) curl -fsS "$DECL_SRC" -o "$DECL.tmp" ;;
            *) cp "$DECL_SRC" "$DECL.tmp" ;;
        esac
        if "$BIN" --home "$DECL_DIR" list >/dev/null 2>&1; then
            mv "$DECL.tmp" "$DECL"
        else
            rm -f "$DECL.tmp"
            echo "That declaration does not parse; it was not installed." >&2
            exit 1
        fi
    fi
fi

if ! systemctl --user show-environment >/dev/null 2>&1; then
    echo "There is no systemd user session here, so the service cannot be installed." >&2
    echo "Start the page by hand with: $BIN serve --port $PORT" >&2
    exit 1
fi
step "Starting the service"
systemctl --user daemon-reload
systemctl --user enable repo-launcher.service >/dev/null 2>&1
systemctl --user restart repo-launcher.service

for _ in $(seq 1 50); do
    if curl -fsS "http://127.0.0.1:$PORT/api/repos" >/dev/null 2>&1; then
        step "Ready"
        echo "Bookmark: http://127.0.0.1:$PORT/"
        echo "Your declaration: $DECL"
        echo "Add a [[tree]] with a root to watch a directory."
        exit 0
    fi
    sleep 0.1
done
echo "The service did not answer on port $PORT." >&2
echo "Look at: journalctl --user -u repo-launcher -n 20" >&2
exit 1
