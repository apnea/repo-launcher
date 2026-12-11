# repo-launcher

One button per repo. Clicking it opens a new tiled COSMIC workspace, ready to
work in:

```
+------------------+------------------+
| shell            |                  |
+------------------+      Codium      |
| opencode         |                  |
+------------------+------------------+
```

It works with any directory tree and any git host (GitHub, Codeberg, GitLab,
self-hosted). The launcher watches a set of directory trees, so repositories
appear on the page when you clone them and disappear when you delete them.
A repo that is not checked out yet is cloned first.

## Requirements

- A COSMIC desktop session. The launcher talks to the compositor's own
  workspace, tiling and window protocols.
- [Ghostty](https://ghostty.org), VSCodium (`codium`) and `git` in `PATH`.
  The bottom window runs `opencode` unless a repo says otherwise.
- Rust to build. `install.sh` installs rustup into `~/.cargo` if `cargo` is
  missing, no root needed.

## Install

```
git clone https://github.com/apnea/repo-launcher.git ~/src/repo-launcher
cd ~/src/repo-launcher
./install.sh
```

This builds the binary, installs `~/.local/bin/repo-launcher`, installs and
starts a small user service, and prints the address to bookmark:
<http://127.0.0.1:4747/>. The service starts with every login.

Run `./install.sh` again after `git pull` to update. It never overwrites your
declaration.

## Install without building

For other machines of the same kind (Fedora, COSMIC), a release carries a
ready binary and a small installer:

    gh release download --repo apnea/repo-launcher --pattern 'repo-launcher-*.tar.gz'
    tar xzf repo-launcher-*-x86_64-linux.tar.gz
    cd repo-launcher-*-x86_64-linux
    ./install-release.sh

Without the GitHub CLI, download the tarball from the
[releases page](https://github.com/apnea/repo-launcher/releases) by hand
(verify with the `.sha256` file next to it). To carry your declaration along,
pass it — a local path or an https:// URL:

    ./install-release.sh ~/.config/repo-launcher/repos.toml

A declaration already on the machine is never overwritten; without one, the
page shows its usual hint. The checkout, Rust and cargo are not needed —
only the requirements above, on the machine itself.

The page is compiled into the binary, and your declaration lives at
`~/.config/repo-launcher/repos.toml` — the checkout is only needed to build.
If a `repos.toml` is found in the checkout when installing, `install.sh` moves
it there. `--home <dir>` (or `REPO_LAUNCHER_HOME`) points the launcher at any
other directory holding a `repos.toml`.

## Tell it what to watch

`~/.config/repo-launcher/repos.toml` declares which trees to watch. The
launcher scans them every few seconds and keeps the page in sync by itself:

```toml
interval = 5        # seconds between scans

[[tree]]
name = "home"       # section for repos at the root itself (e.g. a yadm repo)
root = "~"

[[tree]]
root = "/mnt/data/work"
```

- Every git repository with an `origin` remote inside a tree is listed —
  down five folder levels deep. Repositories are never descended into, so
  vendored clones and submodules inside a repo are not listed.
- Each repository appears under a section named after the folders it sits
  in: `~/src/cepat` lands in section `src`, `~/src/upstream/lib` in
  section `src/upstream`. Sections follow the disk; no configuration.
- A repository without an `origin` remote is not listed.
- Trees may sit on different disks. Two trees that overlap are merged;
  the first tree to find a repository wins.
- The launcher never writes `repos.toml`. To watch more, add a tree.
  To always offer a repository — even before it is cloned — declare it:

```toml
  [[tree.repos]]
  name = "my-app"
  upstream = "https://github.com/me/my-app"
  cmd = "lazygit"   # only when the bottom window should not run opencode
```

A declared repository that is not on disk yet shows "cloned on first open"
and is cloned when you click it. `repos.example.toml` shows the full format.

## Use

Open the bookmark and click a repo; the page refreshes itself every scan.
Type in the filter if you have many repos.

1. The compositor switches to its empty trailing workspace and tiling is
   switched on.
2. A Ghostty window opens in the repo.
3. Codium opens the repo, to the right.
4. The shell is focused again and a second Ghostty window opens below it,
   running `opencode` in the repo.

The page shows what happened for each click ("Show what happened").

From a terminal, the same works without the page:

```
repo-launcher launch cepat                    # name is enough when unique
repo-launcher launch lib --section src/upstream
```

## The manifest

```toml
interval = 5

[[tree]]
name = "home"
root = "~"

  [[tree.repos]]
  name = "my-app"
  upstream = "https://github.com/me/my-app"
  cmd = "lazygit"
```

| Key | Meaning |
|---|---|
| `interval` | Seconds between scans; default 5 |
| `tree.root` | Directory tree to watch; `~` is allowed |
| `tree.name` | Section for repositories at the root itself; default: the root's last path component |
| `repo.name` | Button label |
| `repo.upstream` | Any URL `git clone` accepts |
| `repo.dir` | Optional. Folder under the tree root, when it is not `name` |
| `repo.cmd` | Optional. Command for the bottom window. Default `opencode`. It runs through your shell (`$SHELL -i -l -c`), so it has the same PATH and variables as a command typed in a terminal, and shell syntax works |

A repository that yadm manages (your dotfiles, kept in `$HOME`) is discovered
automatically when a tree watches the home directory; its button is labelled
`yadm`.

## How it works

A scan walks every tree, finds git repositories, and rebuilds the page's
list from scratch; scanning reads the remotes from disk and never touches
the network. The declaration is re-read on every scan, so edits to
`repos.toml` take effect without a restart.

Everything on the desktop goes through the compositor; no keystrokes are
synthesized. The order of the steps matters: the compositor tiles each new
window next to the focused one, stacking top/bottom when that window is taller
than wide. Hence shell, Codium, then (shell focused again) the bottom window.

The web page is served by the same binary, on `127.0.0.1` only; it is
compiled in, so the binary needs no checkout. The one thing
it can do on request is launch a repo shown on the page; it cannot run
anything else. Requests from other sites are refused.

Files it creates: `~/.local/bin/repo-launcher` and
`~/.config/systemd/user/repo-launcher.service`. Nothing else — the
declaration at `~/.config/repo-launcher/repos.toml` is yours alone.

## Notes and limits

- The layout rule depends on proportions. On a display so wide that the shell
  window ends up wider than tall, the bottom window lands beside it instead.
  The page then reports that the layout is not as intended.
- With several displays, the one holding the focused window is used.
- The bottom window is a separate window, not a split of the first. Switch
  between them with the compositor's focus keys.
- The bottom window has the environment of an interactive login shell, the
  same as a terminal you open yourself. That is what makes `opencode` found:
  it is typically installed into a directory that only `~/.bashrc` adds to
  the PATH.
- Closing the bottom window asks for confirmation, even once `opencode` has
  exited. Ghostty only closes without asking when its shell integration tells
  it the shell is at a prompt, and a window started with a command does not get
  that integration.
- Starting Codium when it is not running also restores its previous windows.
- Another port: `REPO_LAUNCHER_PORT=5000 ./install.sh`.
- `repo-launcher info` lists workspaces and windows, and changes nothing.
  Useful when something looks odd.

## Uninstall

```
systemctl --user disable --now repo-launcher.service
rm ~/.config/systemd/user/repo-launcher.service ~/.local/bin/repo-launcher
```
