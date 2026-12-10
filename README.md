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
self-hosted). A repo that is not checked out yet is cloned first.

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

Run `./install.sh` again after `git pull` to update. It never touches
`repos.toml`.

The page is served from the checkout, so keep the directory where it is.

## Fill the page

`repos.toml` lists the repos. Fill a group from a directory tree:

```
./import.sh personal ~/src
./import.sh upstream ~/src/upstream --depth 2
```

- Each group is one section of buttons and one directory tree.
- Without `--depth`, only direct children are looked at. With `--depth 2`,
  repositories nested one level deeper are found too.
- Repositories without an `origin` remote are skipped and reported.
- Re-running an import rewrites only that group. Repos that are no longer on
  disk are dropped from it; everything else in the file is left as it is.

`repos.toml` is yours and is not kept in this repository;
`repos.example.toml` shows its format. To carry your list to another machine,
copy the file, or run the imports there again.

## Use

Open the bookmark, type in the filter if you have many repos, click a repo.

1. The compositor switches to its empty trailing workspace and tiling is
   switched on.
2. A Ghostty window opens in the repo.
3. Codium opens the repo, to the right.
4. The shell is focused again and a second Ghostty window opens below it,
   running `opencode` in the repo.

The page shows what happened for each click ("Show what happened"). A repo
whose folder does not exist yet shows "cloned on first open".

From a terminal, the same works without the page:

```
repo-launcher launch cepat
```

## The manifest

```toml
[[group]]
name = "personal"
root = "~/src"

  [[group.repos]]
  name = "cepat"
  upstream = "https://github.com/apnea/cepat"

  [[group.repos]]
  name = "ssd-test"
  upstream = "git@github.com:apnea/ssd-bench.git"
  cmd = "lazygit"
```

| Key | Meaning |
|---|---|
| `group.name` | Section heading on the page |
| `group.root` | Directory tree of the group; `~` is allowed |
| `repo.name` | Button label and, by default, the folder name under `root` |
| `repo.upstream` | Any URL `git clone` accepts |
| `repo.dir` | Optional. Folder name, when it differs from `name` |
| `repo.cmd` | Optional. Command for the bottom window. Default `opencode`. It runs through your shell (`$SHELL -i -l -c`), so it has the same PATH and variables as a command typed in a terminal, and shell syntax works |

If a name exists in several groups, write it as `group/name`.

## How it works

Everything on the desktop goes through the compositor; no keystrokes are
synthesized. The order of the steps matters: the compositor tiles each new
window next to the focused one, stacking top/bottom when that window is taller
than wide. Hence shell, Codium, then (shell focused again) the bottom window.

The web page is served by the same binary, on `127.0.0.1` only. The one thing
it can do on request is launch a repo named in `repos.toml`; it cannot run
anything else. Requests from other sites are refused.

Files it creates: `~/.local/bin/repo-launcher` and
`~/.config/systemd/user/repo-launcher.service`. Nothing else.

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
