# The manifest is declaration-only; the app never writes it

`repos.toml` once held the full list of repos, and `repo-launcher import` rewrote
groups of it from disk scans. That write path silently dropped hand-maintained
repos (see the "removed X (not on disk any more)" incident of 2026-12-11): any
import against a differently-rooted directory destroyed the group's list.

We decided the app never writes the manifest. The file is a hand-edited
declaration — which trees to watch, plus any **Declared** repos and per-repo
overrides — while everything a **Scan** finds is a **Discovered** repo kept
in memory only. The served view is the merge of the two. Considered and
rejected: keeping import with per-group locking (still loses hand edits),
and writing a generated cache file (two sources of truth).

Consequence: deleting a repo's folder is the only way a Discovered button
disappears, and no code path can discard a user's declaration.
