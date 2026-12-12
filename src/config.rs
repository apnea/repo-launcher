//! The declaration (`repos.toml`) and the disk facts built from it.
//!
//! The file declares what to watch; the app reads it on every scan and never
//! writes it:
//!
//! ```toml
//! interval = 5        # seconds between scans
//!
//! [[tree]]
//! name = "home"       # section label for repos at the root itself
//! root = "~"
//! ```
//!
//! Every git repository found inside a tree becomes a button. Everything the
//! launcher offers is either **Discovered** (found by a scan, kept in memory
//! only) or **Declared** (listed here, cloned on first launch). See
//! `GLOSSARY.md`.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

pub const MANIFEST_FILE: &str = "repos.toml";
/// Command run in the bottom terminal window unless a repo says otherwise.
pub const DEFAULT_BOTTOM_CMD: &str = "opencode";
/// Seconds between scans when the declaration does not say.
pub const DEFAULT_INTERVAL: u64 = 5;
/// How deep a scan descends below a tree root. A repository is never
/// descended into, so depth only reaches repositories buried under plain
/// directories.
pub const SCAN_DEPTH: usize = 5;

/// Directories that are never descended into when scanning.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "build", "dist"];

pub type Result<T> = std::result::Result<T, String>;

/// Serializes tests that mutate process env or spawn PATH-resolved programs
/// (`git`): env and PATH are process-wide, and Rust runs a crate's tests on
/// parallel threads.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

// ------------------------------------------------------------------ declaration

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// Label on the button. Unique within its section.
    pub name: String,
    /// Any URL `git clone` understands: GitHub, Codeberg, GitLab, self-hosted.
    pub upstream: String,
    /// Directory under the tree's root. Defaults to `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Command for the bottom terminal window, run through the user's shell.
    /// Defaults to [`DEFAULT_BOTTOM_CMD`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
}

impl Repo {
    pub fn dir(&self) -> &str {
        self.dir.as_deref().unwrap_or(&self.name)
    }
}

/// One directory tree to watch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    /// Section label for repositories at the root itself. Defaults to the
    /// root's last path component.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Directory tree to watch. May start with `~`.
    pub root: String,
    /// Declared repositories, offered even while they are not on disk yet.
    #[serde(default)]
    pub repos: Vec<Repo>,
}

/// The whole declaration: what to watch, how often, and what to always offer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declaration {
    /// Seconds between scans.
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default, rename = "tree")]
    pub trees: Vec<Tree>,
}

fn default_interval() -> u64 {
    DEFAULT_INTERVAL
}

impl Default for Declaration {
    fn default() -> Self {
        Declaration {
            interval: DEFAULT_INTERVAL,
            trees: Vec::new(),
        }
    }
}

impl Declaration {
    /// Seconds to wait between scans, at least one.
    pub fn interval(&self) -> u64 {
        self.interval.max(1)
    }
}

// ------------------------------------------------------------------ locations

/// Where `repos.toml` lives: `--home`/`REPO_LAUNCHER_HOME` when given,
/// otherwise `~/.config/repo-launcher`. The page is compiled in, so the
/// declaration is the only file the launcher needs at runtime.
pub fn home() -> PathBuf {
    std::env::var_os("REPO_LAUNCHER_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(default_home)
}

/// The per-user home of the declaration.
pub fn default_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| user_home().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("repo-launcher")
}

pub fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Expand a leading `~`.
pub fn expand_tilde(path: &str) -> PathBuf {
    if path == "~" {
        return user_home().unwrap_or_else(|| PathBuf::from(path));
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = user_home() {
            return home.join(rest);
        }
    }
    PathBuf::from(path)
}

/// The directory a declared repo is (or will be) checked out in.
pub fn repo_path(tree: &Tree, repo: &Repo) -> PathBuf {
    expand_tilde(&tree.root).join(repo.dir())
}

// ------------------------------------------------------------------ reading

pub fn manifest_path(home: &Path) -> PathBuf {
    home.join(MANIFEST_FILE)
}

/// Read the declaration. A missing file is an empty declaration.
pub fn load(home: &Path) -> Result<Declaration> {
    let path = manifest_path(home);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Declaration::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn parse(text: &str) -> Result<Declaration> {
    if text.contains("[[group]]") {
        return Err(
            "this repos.toml is in the old format ([[group]] blocks); \
                    the launcher now watches [[tree]] blocks instead — the README shows the format"
                .into(),
        );
    }
    let declaration: Declaration =
        toml::from_str(text).map_err(|e| format!("not valid repos.toml: {e}"))?;
    validate(&declaration)?;
    Ok(declaration)
}

fn validate(declaration: &Declaration) -> Result<()> {
    let mut trees = std::collections::BTreeSet::new();
    for tree in &declaration.trees {
        if tree.root.trim().is_empty() {
            return Err("a tree has no root".into());
        }
        let label = tree.name.as_deref().unwrap_or("its root's name");
        if !trees.insert(tree.root.as_str()) {
            return Err(format!("the root {:?} is listed twice", tree.root));
        }
        let mut names = std::collections::BTreeSet::new();
        for repo in &tree.repos {
            if repo.name.trim().is_empty() {
                return Err(format!("a declared repo in {label:?} has an empty name"));
            }
            if !names.insert(repo.name.as_str()) {
                return Err(format!(
                    "repo {:?} is declared twice in {label:?}",
                    repo.name
                ));
            }
            let valid_dir = !repo.dir().is_empty()
                && !repo.dir().starts_with('/')
                && !repo.dir().contains('\\')
                && Path::new(repo.dir())
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)));
            if !valid_dir {
                return Err(format!(
                    "declared repo {:?} in {label:?} has an unsafe or empty dir",
                    repo.name
                ));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ the disk

/// State of a repo's directory on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalState {
    /// Checked out already.
    Repo,
    /// Missing or empty: it will be cloned on first launch.
    Clone,
    /// Exists, but is neither a git repository nor empty. It will not be touched.
    Blocked,
}

pub fn local_state(path: &Path) -> LocalState {
    let Ok(meta) = std::fs::metadata(path) else {
        return LocalState::Clone;
    };
    if !meta.is_dir() {
        return LocalState::Blocked;
    }
    if path.join(".git").exists() {
        return LocalState::Repo;
    }
    // yadm keeps the home repository elsewhere, so a managed home has
    // neither `.git` nor an empty directory to offer.
    if user_home().is_some_and(|home| home == path) && yadm_origin(path).is_some() {
        return LocalState::Repo;
    }
    let Ok(mut entries) = std::fs::read_dir(path) else {
        return LocalState::Blocked;
    };
    if entries.next().is_none() {
        LocalState::Clone
    } else {
        LocalState::Blocked
    }
}

/// A git repository found on disk, before it is placed in a section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Path relative to the scanned root, `/`-separated. Empty means the
    /// root itself is the repository.
    pub rel: String,
    pub upstream: String,
}

/// Find git repositories up to [`SCAN_DEPTH`] levels below `root`.
/// A repository is not descended into. Repositories without an `origin`
/// remote are reported in `skipped`, not in `found`.
pub fn scan(root: &Path, skipped: &mut Vec<String>) -> Result<Vec<Found>> {
    let mut found = Vec::new();
    scan_dir(root, "", SCAN_DEPTH, &mut found, skipped)?;
    Ok(found)
}

fn scan_dir(
    dir: &Path,
    prefix: &str,
    depth: usize,
    found: &mut Vec<Found>,
    skipped: &mut Vec<String>,
) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut children: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        children.push((name, entry.path()));
    }
    children.sort();
    for (name, path) in children {
        let rel = format!("{prefix}{name}");
        if path.join(".git").exists() {
            match git_origin(&path) {
                Some(upstream) => found.push(Found { rel, upstream }),
                None => skipped.push(rel),
            }
        } else if depth > 1 {
            scan_dir(&path, &format!("{rel}/"), depth - 1, found, skipped)?;
        }
    }
    Ok(())
}

/// The `origin` URL of a repository, if it has one.
pub fn git_origin(dir: &Path) -> Option<String> {
    git_output(&["-C", dir.to_str()?, "remote", "get-url", "origin"])
}

/// The origin URL of the yadm-managed repository that keeps the user's home
/// directory, if `yadm` is installed and home is managed. yadm does not keep
/// its repository at `~/.git`, so it cannot be found by the usual check.
pub fn yadm_origin(home: &Path) -> Option<String> {
    if user_home()?.canonicalize().ok()? != home.canonicalize().ok()? {
        return None;
    }
    // Ask yadm itself: its repository lives wherever the user configured it,
    // and plain git in the home directory cannot see it.
    let managed = Command::new("yadm")
        .arg("rev-parse")
        .arg("--git-dir")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !managed {
        return None;
    }
    yadm_output(&["remote", "get-url", "origin"])
}

/// Run a yadm command and take its first line of output, if it succeeded.
fn yadm_output(args: &[&str]) -> Option<String> {
    let out = Command::new("yadm")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// Run a git command and take its first line of output, if it succeeded.
fn git_output(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!url.is_empty()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("repo-launcher-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    pub(super) fn make_repo(parent: &Path, rel: &str, origin: Option<&str>) -> PathBuf {
        let dir = parent.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        if let Some(origin) = origin {
            git(&dir, &["remote", "add", "origin", origin]);
        }
        dir
    }

    #[test]
    fn parses_the_documented_shape() {
        let text = r#"
interval = 5

[[tree]]
name = "home"
root = "~"

  [[tree.repos]]
  name = "cepat"
  upstream = "https://github.com/apnea/cepat"

  [[tree.repos]]
  name = "tools/acme"
  upstream = "git@github.com:me/tools.git"
  dir = "tools/acme"
  cmd = "lazygit"
"#;
        let d = parse(text).unwrap();
        assert_eq!(d.interval(), 5);
        assert_eq!(d.trees.len(), 1);
        let tree = &d.trees[0];
        assert_eq!(tree.name.as_deref(), Some("home"));
        assert_eq!(tree.repos.len(), 2);
        assert_eq!(tree.repos[0].dir(), "cepat");
        assert_eq!(tree.repos[1].dir(), "tools/acme");
        assert_eq!(parse("tree = 5\n").is_err(), true);

        // The interval default and the empty file.
        let d = parse("").unwrap();
        assert_eq!(d.interval(), DEFAULT_INTERVAL);
        assert!(d.trees.is_empty());
    }

    #[test]
    fn rejects_the_old_format_and_bad_declarations() {
        let old = "[[group]]\nname = \"a\"\nroot = \"/a\"\n";
        let err = parse(old).unwrap_err();
        assert!(err.contains("old format"), "{err}");

        assert!(parse("[[tree]]\nroot = \"\"\n").is_err(), "empty root");
        assert!(
            parse("[[tree]]\nroot = \"/a\"\n\n[[tree]]\nroot = \"/a\"\n").is_err(),
            "duplicate root"
        );
        assert!(
            parse("[[tree]]\nroot = \"/a\"\n  [[tree.repos]]\n  name = \"x\"\n  upstream = \"u\"\n  [[tree.repos]]\n  name = \"x\"\n  upstream = \"u\"\n")
                .is_err(),
            "duplicate declared name"
        );
        assert!(
            parse("[[tree]]\nroot = \"/a\"\n  [[tree.repos]]\n  name = \"x\"\n  upstream = \"u\"\n  dir = \"../escape\"\n")
                .is_err(),
            "unsafe dir"
        );
    }

    #[test]
    fn local_state_tells_the_cases_apart() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("state");
        let missing = base.join("missing");
        assert_eq!(local_state(&missing), LocalState::Clone);

        std::fs::create_dir(&missing).unwrap();
        assert_eq!(local_state(&missing), LocalState::Clone);

        std::fs::write(missing.join("note.txt"), "x").unwrap();
        assert_eq!(local_state(&missing), LocalState::Blocked);

        let repo = make_repo(&base, "repo", None);
        assert_eq!(local_state(&repo), LocalState::Repo);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_finds_nested_repos_and_skips_the_rest() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("scan");
        make_repo(&base, "alpha", Some("https://example.com/a/alpha.git"));
        make_repo(
            &base,
            "vendor/nested/lib",
            Some("https://example.com/a/lib.git"),
        );
        make_repo(&base, "noorigin", None);
        // Five components: exactly at the scan depth.
        make_repo(
            &base,
            "plain/a/b/c/bottom",
            Some("https://example.com/a/bottom.git"),
        );
        // Seven: below it, never reached.
        make_repo(
            &base,
            "deep/a/b/c/d/bottomless",
            Some("https://example.com/a/bottomless.git"),
        );
        std::fs::create_dir_all(base.join("target/inner")).unwrap();
        std::fs::create_dir_all(base.join(".hidden/x")).unwrap();
        std::fs::write(base.join("file.txt"), "x").unwrap();

        let mut skipped = Vec::new();
        let found = scan(&base, &mut skipped).unwrap();
        assert_eq!(
            found.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "plain/a/b/c/bottom", "vendor/nested/lib"]
        );
        assert_eq!(found[0].upstream, "https://example.com/a/alpha.git");
        assert_eq!(skipped, vec!["noorigin".to_string()]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn expand_tilde_handles_home() {
        let _env = ENV_LOCK.lock().unwrap();
        assert_eq!(expand_tilde("/abs/path"), PathBuf::from("/abs/path"));
        std::env::set_var("HOME", "/home/tester");
        assert_eq!(expand_tilde("~/src"), PathBuf::from("/home/tester/src"));
        assert_eq!(expand_tilde("~"), PathBuf::from("/home/tester"));
    }

    #[cfg(unix)]
    #[test]
    fn yadm_makes_home_a_repo() {
        let _env = ENV_LOCK.lock().unwrap();
        use std::os::unix::fs::PermissionsExt;

        let base = tmp("yadm");
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let stub = bin.join("yadm");
        std::fs::write(
            &stub,
            "#!/bin/sh\nif [ \"$1 $2\" = \"rev-parse --git-dir\" ]; then exit 0; fi\n\
             echo https://example.com/dotfiles.git\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        // A managed home has no `.git` and is not empty: the classic Blocked case.
        let home = base.join("home");
        std::fs::create_dir_all(home.join("some/dir")).unwrap();

        let old_home = std::env::var("HOME").unwrap_or_default();
        let old_path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("HOME", &home);
        std::env::set_var("PATH", format!("{}:{old_path}", bin.display()));
        assert_eq!(
            yadm_origin(&home).as_deref(),
            Some("https://example.com/dotfiles.git")
        );
        assert_eq!(local_state(&home), LocalState::Repo);
        // Without the yadm binary nothing changes.
        std::env::set_var("PATH", old_path.clone());
        assert_eq!(yadm_origin(&home), None);
        assert_eq!(local_state(&home), LocalState::Blocked);
        std::env::set_var("HOME", old_home);
        std::env::set_var("PATH", old_path);
        let _ = std::fs::remove_dir_all(&base);
    }
}
