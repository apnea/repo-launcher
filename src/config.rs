//! The manifest (`repos.toml`): which repos exist, where they live, how to open them.
//!
//! The file is a list of groups. Each group is one set of buttons on the page and
//! one directory tree:
//!
//! ```toml
//! [[group]]
//! name = "personal"
//! root = "~/src"
//!
//!   [[group.repos]]
//!   name = "cepat"
//!   upstream = "https://github.com/apnea/cepat"
//! ```
//!
//! `import` rewrites one group at a time and leaves every other byte of the
//! file alone, so groups can be edited by hand or filled in from different trees.

use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

pub const MANIFEST_FILE: &str = "repos.toml";
/// Command run in the bottom terminal window unless a repo says otherwise.
pub const DEFAULT_BOTTOM_CMD: &str = "opencode";
/// Default import depth: direct children of the group's root only.
pub const DEFAULT_IMPORT_DEPTH: usize = 1;

/// Directories that are never descended into when importing.
const SKIP_DIRS: &[&str] = &["node_modules", "target", "build", "dist"];

pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// Label on the button. Unique within its group.
    pub name: String,
    /// Any URL `git clone` understands: GitHub, Codeberg, GitLab, self-hosted.
    pub upstream: String,
    /// Directory under the group's root. Defaults to `name`.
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

    pub fn bottom_cmd(&self) -> &str {
        self.cmd.as_deref().unwrap_or(DEFAULT_BOTTOM_CMD)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    /// Directory tree this group's repos live in. May start with `~`.
    pub root: String,
    #[serde(default)]
    pub repos: Vec<Repo>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default, rename = "group")]
    pub groups: Vec<Group>,
}

// ------------------------------------------------------------------ locations

/// Where `repos.toml` and `web/` live: the checkout of this repository.
pub fn home() -> PathBuf {
    std::env::var_os("REPO_LAUNCHER_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn user_home() -> Option<PathBuf> {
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

/// Where a repo is (or will be) checked out.
pub fn repo_path(group: &Group, repo: &Repo) -> PathBuf {
    expand_tilde(&group.root).join(repo.dir())
}

// ------------------------------------------------------------------ reading

pub fn manifest_path(home: &Path) -> PathBuf {
    home.join(MANIFEST_FILE)
}

/// Read the manifest. A missing file is an empty manifest.
pub fn load(home: &Path) -> Result<Manifest> {
    let path = manifest_path(home);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Manifest::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn parse(text: &str) -> Result<Manifest> {
    let manifest: Manifest =
        toml::from_str(text).map_err(|e| format!("not valid repos.toml: {e}"))?;
    validate(&manifest)?;
    Ok(manifest)
}

fn validate(manifest: &Manifest) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for group in &manifest.groups {
        if group.name.trim().is_empty() {
            return Err("a group has an empty name".into());
        }
        if !seen.insert(group.name.as_str()) {
            return Err(format!("group {:?} is listed twice", group.name));
        }
        if group.root.trim().is_empty() {
            return Err(format!("group {:?} has no root", group.name));
        }
        for repo in &group.repos {
            let valid_dir = !repo.dir().is_empty()
                && !repo.dir().starts_with('/')
                && !repo.dir().contains('\\')
                && Path::new(repo.dir())
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)));
            if !valid_dir {
                return Err(format!(
                    "repo {:?} in group {:?} has an unsafe or empty dir",
                    repo.name, group.name
                ));
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for repo in &group.repos {
            if !names.insert(repo.name.as_str()) {
                return Err(format!(
                    "repo {:?} is listed twice in group {:?}",
                    repo.name, group.name
                ));
            }
        }
    }
    Ok(())
}

/// Find a repo by name, optionally qualified as `group/name`.
pub fn find<'a>(
    manifest: &'a Manifest,
    repo: &str,
    group: Option<&str>,
) -> Result<(&'a Group, &'a Repo)> {
    let (qualified_group, name) = match repo.split_once('/') {
        Some((g, n)) => (Some(g), n),
        None => (group, repo),
    };
    let found: Vec<(&Group, &Repo)> = manifest
        .groups
        .iter()
        .filter(|g| qualified_group.is_none_or(|q| g.name == q))
        .filter_map(|g| g.repos.iter().find(|r| r.name == name).map(|r| (g, r)))
        .collect();
    match found.as_slice() {
        [(g, r)] => Ok((g, r)),
        [] => Err(format!(
            "there is no repo {name:?} in {file}; add it with import.sh or by hand",
            file = MANIFEST_FILE
        )),
        many => Err(format!(
            "{name:?} exists in several groups ({}); write it as group/name",
            many.iter()
                .map(|(g, _)| g.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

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
    let Ok(mut entries) = std::fs::read_dir(path) else {
        return LocalState::Blocked;
    };
    if entries.next().is_none() {
        LocalState::Clone
    } else {
        LocalState::Blocked
    }
}

// ------------------------------------------------------------------ importing

/// A git repository found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Path relative to the scanned root, `/`-separated.
    pub rel: String,
    pub upstream: String,
}

/// Find git repositories up to `depth` levels below `root`.
/// A repository is not descended into. Returns what was found and what was
/// skipped for having no `origin` remote.
pub fn scan(root: &Path, depth: usize) -> Result<(Vec<Found>, Vec<String>)> {
    let mut found = Vec::new();
    let mut skipped = Vec::new();
    scan_dir(root, "", depth.max(1), &mut found, &mut skipped)?;
    Ok((found, skipped))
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

/// Write a path under the user's home as `~/...`, so the manifest keeps working
/// on another workstation with a different user name.
fn portable_root(path: &Path) -> String {
    if let Some(home) = user_home() {
        if let Ok(rest) = path.strip_prefix(&home) {
            return if rest.as_os_str().is_empty() {
                "~".to_string()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}

/// The `origin` URL of a repository, if it has one.
fn git_origin(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .args(["-C", dir.to_str()?, "remote", "get-url", "origin"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!url.is_empty()).then_some(url)
}

/// Build the group for an import from what was found on disk.
///
/// A repo directly under the root keeps its directory name as its label. A
/// nested one uses its relative path, so labels stay unique. `cmd` overrides
/// are carried over from the previous version of the group.
pub fn group_from_scan(name: &str, root: &str, found: &[Found], previous: Option<&Group>) -> Group {
    Group {
        name: name.to_string(),
        root: root.to_string(),
        repos: found
            .iter()
            .map(|f| {
                let nested = f.rel.contains('/');
                let cmd = previous
                    .and_then(|g| g.repos.iter().find(|r| r.name == f.rel))
                    .and_then(|r| r.cmd.clone());
                Repo {
                    name: f.rel.clone(),
                    upstream: f.upstream.clone(),
                    dir: nested.then(|| f.rel.clone()),
                    cmd,
                }
            })
            .collect(),
    }
}

/// Render a group the way `import` writes it.
pub fn render_group(group: &Group) -> String {
    fn quoted(s: &str) -> String {
        toml::Value::String(s.to_string()).to_string()
    }
    let mut out = format!(
        "[[group]]\nname = {}\nroot = {}\n",
        quoted(&group.name),
        quoted(&group.root)
    );
    for repo in &group.repos {
        out.push_str(&format!(
            "\n  [[group.repos]]\n  name = {}\n  upstream = {}\n",
            quoted(&repo.name),
            quoted(&repo.upstream)
        ));
        if let Some(dir) = &repo.dir {
            out.push_str(&format!("  dir = {}\n", quoted(dir)));
        }
        if let Some(cmd) = &repo.cmd {
            out.push_str(&format!("  cmd = {}\n", quoted(cmd)));
        }
    }
    out
}

/// What an import changed.
#[derive(Debug, Default)]
pub struct ImportReport {
    pub group: String,
    pub repos: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Repos skipped because they have no `origin` remote.
    pub skipped: Vec<String>,
    pub manifest: PathBuf,
}

/// Rewrite one group of the manifest from the git repositories in a directory.
/// Every other group is left exactly as it is.
pub fn import(home: &Path, group: &str, directory: &str, depth: usize) -> Result<ImportReport> {
    if group.trim().is_empty() {
        return Err("the group needs a name".into());
    }
    if !(directory.starts_with("~/") || directory.starts_with('/')) {
        return Err(format!(
            "{directory:?} is not an absolute path; use /path or ~/path so the manifest stays portable"
        ));
    }
    let root = expand_tilde(directory);
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }

    let (found, skipped) = scan(&root, depth)?;
    let path = manifest_path(home);
    let old_text = std::fs::read_to_string(&path).unwrap_or_default();
    let previous = parse(&old_text)
        .ok()
        .and_then(|m| m.groups.into_iter().find(|g| g.name == group));
    let new_group = group_from_scan(group, &portable_root(&root), &found, previous.as_ref());
    let new_text = replace_group(&old_text, &new_group)?;
    let before = without_group(&old_text, group)?;
    let after = without_group(&new_text, group)?;
    if before != after {
        return Err(
            "the import would have changed something outside the group; nothing was written".into(),
        );
    }

    let old_names: Vec<&str> = previous
        .as_ref()
        .map(|g| g.repos.iter().map(|r| r.name.as_str()).collect())
        .unwrap_or_default();
    let report = ImportReport {
        group: group.to_string(),
        repos: new_group.repos.iter().map(|r| r.name.clone()).collect(),
        added: new_group
            .repos
            .iter()
            .filter(|r| !old_names.contains(&r.name.as_str()))
            .map(|r| r.name.clone())
            .collect(),
        removed: old_names
            .iter()
            .filter(|n| !new_group.repos.iter().any(|r| r.name == **n))
            .map(|n| n.to_string())
            .collect(),
        skipped,
        manifest: path.clone(),
    };
    if new_text != old_text {
        std::fs::write(&path, new_text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(report)
}

/// The whole manifest as a value, minus one group. Used to prove that an import
/// changed nothing else.
fn without_group(text: &str, group: &str) -> Result<toml::Value> {
    let mut value: toml::Value =
        toml::from_str(text).map_err(|e| format!("{MANIFEST_FILE} cannot be read: {e}"))?;
    let table = value.as_table_mut().expect("a TOML document is a table");
    if let Some(groups) = table.get_mut("group").and_then(|g| g.as_array_mut()) {
        groups.retain(|g| g.get("name").and_then(|n| n.as_str()) != Some(group));
    }
    // "no groups left" and "never had a group" must compare equal.
    let empty = table
        .get("group")
        .and_then(|g| g.as_array())
        .is_none_or(|g| g.is_empty());
    if empty {
        table.remove("group");
    }
    Ok(value)
}

/// One `[[group]]` block of the manifest, as its own little document.
/// A block that does not hold exactly one group cannot be read, and is left alone.
#[derive(Deserialize)]
struct Block {
    group: Vec<Group>,
}

/// Replace the block of one group in the manifest text, or append it.
fn replace_group(text: &str, group: &Group) -> Result<String> {
    let lines: Vec<&str> = text.lines().collect();
    // Start of each group block, with the comment lines above it, and the line holding its header.
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("[[group]]") {
            let mut start = i;
            while start > 0 {
                let prev = lines[start - 1].trim_start();
                if prev.is_empty() || prev.starts_with('#') {
                    start -= 1;
                } else {
                    break;
                }
            }
            blocks.push((start, i));
        }
    }

    let rendered = render_group(group);
    let mut out = String::new();
    let mut replaced = false;
    for (n, &(start, header)) in blocks.iter().enumerate() {
        let end = blocks.get(n + 1).map_or(lines.len(), |&(s, _)| s);
        out.push_str(&lines[start..header].join("\n"));
        if !lines[start..header].is_empty() {
            out.push('\n');
        }
        let body = lines[header..end].join("\n");
        let existing: Option<Block> = toml::from_str(&body).ok();
        let is_target = existing
            .as_ref()
            .and_then(|b| b.group.first())
            .is_some_and(|g| g.name == group.name);
        if is_target {
            out.push_str(rendered.trim_end_matches('\n'));
            replaced = true;
        } else if existing.is_none() {
            return Err(format!(
                "a group block in {MANIFEST_FILE} cannot be read (near line {}); fix it first",
                header + 1
            ));
        } else {
            out.push_str(&body);
        }
        out.push('\n');
    }
    if !replaced {
        if !out.is_empty() && !out.ends_with("\n\n") {
            while out.ends_with('\n') {
                out.pop();
            }
            out.push_str("\n\n");
        }
        out.push_str(&rendered);
    }
    Ok(out)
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

    fn make_repo(parent: &Path, rel: &str, origin: Option<&str>) -> PathBuf {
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
# my repos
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
"#;
        let m = parse(text).unwrap();
        assert_eq!(m.groups.len(), 1);
        let g = &m.groups[0];
        assert_eq!(g.repos.len(), 2);
        assert_eq!(g.repos[0].dir(), "cepat");
        assert_eq!(g.repos[0].bottom_cmd(), DEFAULT_BOTTOM_CMD);
        assert_eq!(g.repos[1].bottom_cmd(), "lazygit");
        let (fg, fr) = find(&m, "ssd-test", None).unwrap();
        assert_eq!(fg.name, "personal");
        assert_eq!(fr.upstream, "git@github.com:apnea/ssd-bench.git");
        assert!(find(&m, "nope", None).is_err());
    }

    #[test]
    fn find_needs_a_group_whenambiguous() {
        let m = parse(
            "[[group]]\nname = \"a\"\nroot = \"/a\"\n[[group.repos]]\nname = \"x\"\nupstream = \"u\"\n\
             [[group]]\nname = \"b\"\nroot = \"/b\"\n[[group.repos]]\nname = \"x\"\nupstream = \"u\"\n",
        )
        .unwrap();
        assert!(find(&m, "x", None).unwrap_err().contains("group/name"));
        assert_eq!(find(&m, "x", Some("b")).unwrap().0.name, "b");
        assert_eq!(find(&m, "a/x", None).unwrap().0.name, "a");
    }

    #[test]
    fn rejects_dangerous_manifests() {
        assert!(parse("[[group]]\nname = \"a\"\nroot = \"/a\"\n[[group.repos]]\nname = \"x\"\nupstream = \"u\"\ndir = \"../escape\"\n").is_err());
        assert!(parse("[[group]]\nname = \"a\"\nroot = \"/a\"\n[[group.repos]]\nname = \"x\"\nupstream = \"u\"\n[[group.repos]]\nname = \"x\"\nupstream = \"u\"\n").is_err());
        assert!(parse("[[group]]\nname = \"\"\nroot = \"/a\"\n").is_err());
    }

    #[test]
    fn local_state_tells_the_cases_apart() {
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
        let base = tmp("scan");
        make_repo(&base, "alpha", Some("https://example.com/a/alpha.git"));
        make_repo(
            &base,
            "vendor/nested/lib",
            Some("https://example.com/a/lib.git"),
        );
        make_repo(&base, "noorigin", None);
        std::fs::create_dir_all(base.join("plain")).unwrap();
        std::fs::create_dir_all(base.join("target/inner")).unwrap();
        std::fs::create_dir_all(base.join(".hidden/x")).unwrap();
        std::fs::write(base.join("file.txt"), "x").unwrap();

        let (shallow, skipped) = scan(&base, 1).unwrap();
        assert_eq!(
            shallow.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(),
            vec!["alpha"]
        );
        assert_eq!(skipped, vec!["noorigin".to_string()]);

        let (deep, skipped) = scan(&base, 3).unwrap();
        assert_eq!(
            deep.iter().map(|f| f.rel.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "vendor/nested/lib"]
        );
        assert_eq!(deep[1].upstream, "https://example.com/a/lib.git");
        assert_eq!(skipped, vec!["noorigin".to_string()]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn import_rewrites_only_its_own_group() {
        let home = tmp("import");
        std::fs::create_dir_all(home.join("tree")).unwrap();
        let tree = home.join("tree");
        make_repo(&tree, "alpha", Some("https://example.com/a/alpha.git"));
        make_repo(&tree, "beta", Some("https://example.com/a/beta.git"));
        std::fs::create_dir_all(tree.join("notarepo")).unwrap();

        let original = "# top comment\n\n# about a\n[[group]]\nname = \"a\"\nroot = \"/elsewhere\"\n  # a comment inside a\n  [[group.repos]]\n  name = \"keepme\"\n  upstream = \"https://example.com/k.git\"\n  cmd = \"lazygit\"\n";
        std::fs::write(home.join(MANIFEST_FILE), original).unwrap();

        let report = import(&home, "b", tree.to_str().unwrap(), 1).unwrap();
        let after = std::fs::read_to_string(home.join(MANIFEST_FILE)).unwrap();
        assert!(
            after.starts_with(original.trim_end()),
            "group a must be untouched:\n{after}"
        );
        assert!(after.contains("[[group]]\nname = \"b\""));
        assert!(after.contains("upstream = \"https://example.com/a/beta.git\""));
        assert_eq!(report.repos, vec!["alpha", "beta"]);
        assert_eq!(report.added, vec!["alpha", "beta"]);

        // A second import only changes what changed, and keeps `cmd` overrides.
        std::fs::write(
            home.join(MANIFEST_FILE),
            after.replace(
                "  name = \"alpha\"\n  upstream = \"https://example.com/a/alpha.git\"\n",
                "  name = \"alpha\"\n  upstream = \"https://example.com/a/alpha.git\"\n  cmd = \"htop\"\n",
            ),
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(tree.join("beta"));
        let report = import(&home, "b", tree.to_str().unwrap(), 1).unwrap();
        let again = std::fs::read_to_string(home.join(MANIFEST_FILE)).unwrap();
        assert!(again.contains("cmd = \"htop\""), "override kept:\n{again}");
        assert!(!again.contains("a/beta.git"));
        assert_eq!(report.removed, vec!["beta"]);
        assert!(again.contains("name = \"keepme\""));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn import_handles_an_empty_manifest_and_a_portable_root() {
        let home = tmp("empty");
        // A manifest that does not exist yet, with the tree under the home directory.
        let tree = home.join("tree");
        make_repo(&tree, "alpha", Some("https://example.com/a/alpha.git"));
        let old_home = std::env::var("HOME").unwrap_or_default();
        std::env::set_var("HOME", &home);
        std::env::remove_var("REPO_LAUNCHER_HOME");
        let report = import(&home, "first", tree.to_str().unwrap(), 1).unwrap();
        std::env::set_var("HOME", old_home);
        assert_eq!(report.repos, vec!["alpha"]);

        let text = std::fs::read_to_string(home.join(MANIFEST_FILE)).unwrap();
        assert_eq!(parse(&text).unwrap().groups[0].root, "~/tree");

        // Re-importing the same group updates it and nothing else is added.
        make_repo(&tree, "beta", Some("https://example.com/a/beta.git"));
        let report = import(&home, "first", tree.to_str().unwrap(), 1).unwrap();
        assert_eq!(report.repos, vec!["alpha", "beta"]);
        let manifest = parse(&std::fs::read_to_string(home.join(MANIFEST_FILE)).unwrap()).unwrap();
        assert_eq!(manifest.groups.len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn import_refuses_to_break_a_file_it_does_not_understand() {
        let home = tmp("broken");
        std::fs::write(
            home.join(MANIFEST_FILE),
            "[[group]]\nname = \"a\"\nroot = \"",
        )
        .unwrap();
        let tree = home.join("tree");
        make_repo(&tree, "alpha", Some("u"));
        assert!(import(&home, "b", tree.to_str().unwrap(), 1).is_err());
        assert!(!home
            .join(MANIFEST_FILE)
            .to_string_lossy()
            .contains("name = \"b\""));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn expand_tilde_handles_home() {
        assert_eq!(expand_tilde("/abs/path"), PathBuf::from("/abs/path"));
        std::env::set_var("HOME", "/home/tester");
        assert_eq!(expand_tilde("~/src"), PathBuf::from("/home/tester/src"));
        assert_eq!(expand_tilde("~"), PathBuf::from("/home/tester"));
    }
}
