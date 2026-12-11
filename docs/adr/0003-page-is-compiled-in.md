# The page is compiled in; the declaration lives in the user's config

The served page used to be read from `$REPO_LAUNCHER_HOME/web/index.html`,
and the manifest lived in the same directory — so the systemd service
depended on a git checkout staying put forever, and a `git pull` in that
checkout silently changed what was served.

We compile `web/index.html` into the binary and default the declaration to
`~/.config/repo-launcher/repos.toml` (`--home` / `REPO_LAUNCHER_HOME`
override it), so an installed launcher needs no checkout at runtime and the
checkout is only needed to build. Serving the page from the checkout was
rejected: it turned `git pull` into a deploy step and broke when the
directory moved; being able to edit the page without rebuilding was judged
not worth that dependency. `install.sh` moves an old checkout copy of the
declaration to the new location and never overwrites one already there.
