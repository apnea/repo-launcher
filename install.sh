#!/usr/bin/env bash
# Build and install repo-launcher. Safe to re-run, for example after `git pull`.
#
# Installs:
#   ~/.local/bin/repo-launcher
#   ~/.config/systemd/user/repo-launcher.service   (started now and at every login)
#
# Your declaration lives in ~/.config/repo-launcher/repos.toml. If this
# checkout holds one, it is moved there; a declaration already in place is
# never overwritten. The checkout is only needed to build.
set -euo pipefail

PORT="${REPO_LAUNCHER_PORT:-4747}"
cd "$(dirname "$0")"
CHECKOUT="$PWD"
DECL_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/repo-launcher"
DECL="$DECL_DIR/repos.toml"

step() { printf '\n== %s\n' "$*"; }

# 1. A Rust toolchain. If cargo is missing, rustup is installed into ~/.cargo (no root needed).
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null 2>&1; then
    step "Installing Rust into ~/.cargo (rustup, minimal profile)"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
fi

# 2. Build.
step "Building"
cargo build --release --locked

# 3. Binary.
BIN="$HOME/.local/bin/repo-launcher"
step "Installing $BIN"
install -Dm755 target/release/repo-launcher "$BIN"

# 4. Service.
if ! systemctl --user show-environment >/dev/null 2>&1; then
    echo "There is no systemd user session here, so the service cannot be installed." >&2
    echo "Start the page by hand with: $BIN serve --port $PORT" >&2
    exit 1
fi
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
UNIT="$UNIT_DIR/repo-launcher.service"
step "Installing $UNIT"
mkdir -p "$UNIT_DIR"
# Fill in the @NAME@ placeholders of the unit template, one line at a line.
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
render packaging/repo-launcher.service "BIN=$BIN" "PORT=$PORT" > "$UNIT"

# 4b. Declaration. Move an old checkout copy to its per-user home; never
# overwrite one that is already there.
if [ -f "$CHECKOUT/repos.toml" ] && [ ! -f "$DECL" ]; then
    step "Moving $CHECKOUT/repos.toml to $DECL"
    mkdir -p "$DECL_DIR"
    mv "$CHECKOUT/repos.toml" "$DECL"
fi

step "Starting the service"
systemctl --user daemon-reload
systemctl --user enable repo-launcher.service >/dev/null 2>&1
systemctl --user restart repo-launcher.service

# 5. Check that it answers.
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
