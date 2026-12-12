## Agent skills

### Issue tracker

Issues live in GitHub Issues on `apnea/repo-launcher` (via the `gh` CLI). See `docs/agents/issue-tracker.md`.

### Triage labels

Five canonical triage roles, label string equal to the role name. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: root `GLOSSARY.md` + `docs/adr/`. See `docs/agents/domain.md`.

## Rust checks

Before committing, run all three: `cargo fmt`, then
`cargo clippy -- -D warnings`, then `cargo test`. CI runs the same three on
every push to main, in the same fedora:45 container the release job uses.

## Deploy

Committing does not update the running launcher: the systemd service keeps
serving the previously installed binary. `./install.sh` builds the release
binary, installs it to `~/.local/bin/repo-launcher` and restarts the unit,
so run it when the service should serve the new code.
