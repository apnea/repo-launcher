//! The live view: every repository the page and launcher can offer right now.
//!
//! A view is rebuilt from scratch on every scan: **Discovered** repositories
//! come from the trees, **Declared** ones from the file, and each lands in
//! the **Section** its folder chain gives it. Nothing here is persisted; see
//! `GLOSSARY.md` for the terms.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::{self, Declaration, Repo, Tree};

/// One button, resolved: what the page and launcher consume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Label on the button: the folder's name for discovered repos, the
    /// declared name otherwise.
    pub name: String,
    pub section: String,
    pub upstream: String,
    /// Command for the bottom terminal window; `None` means the default.
    pub cmd: Option<String>,
    /// Directory the repo lives (or will live) in.
    pub path: PathBuf,
}

impl Entry {
    pub fn bottom_cmd(&self) -> &str {
        self.cmd.as_deref().unwrap_or(config::DEFAULT_BOTTOM_CMD)
    }
}

/// Repositories sharing the same parent-directory chain inside a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The folder chain, `/`-separated; for repos at a tree's root, the
    /// tree's name.
    pub name: String,
    pub repos: Vec<Entry>,
}

/// Everything that can be launched right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// Alphabetically by name.
    pub sections: Vec<Section>,
    /// The scan interval the declaration asks for, echoed to the page.
    pub interval: u64,
}

/// What one rebuild produced, including everything worth telling the user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub view: View,
    /// `<section>: <rel>` for repositories without an origin remote.
    pub skipped: Vec<String>,
    /// One-off notes: unreadable directories, replaced duplicates.
    pub warnings: Vec<String>,
}

/// The section a repo belongs to: its parent-directory chain, or the tree's
/// name for repos at the root itself.
fn section_name(chain: &str, tree: &Tree) -> String {
    if chain.is_empty() {
        tree.name
            .clone()
            .unwrap_or_else(|| root_label(&config::expand_tilde(&tree.root)))
    } else {
        chain.to_string()
    }
}

/// The last path component of a root: `~` becomes the user's name.
fn root_label(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

/// Split a `/`-separated path under a root into section chain and label.
fn split(rel: &str) -> (String, String) {
    match rel.rsplit_once('/') {
        Some((chain, name)) => (chain.to_string(), name.to_string()),
        None => (String::new(), rel.to_string()),
    }
}

/// Build the whole view from a declaration. Local disk reads only; nothing
/// here contacts the network.
pub fn build(declaration: &Declaration) -> Report {
    let mut sections: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut warnings = Vec::new();
    // Discovered repos are deduped by path, first tree wins.
    let mut seen: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();

    for tree in &declaration.trees {
        let root = config::expand_tilde(&tree.root);
        let section_at_root = section_name("", tree);
        let mut tree_skipped = Vec::new();
        let found = match config::scan(&root, &mut tree_skipped) {
            Ok(found) => found,
            Err(e) => {
                warnings.push(e);
                Vec::new()
            }
        };
        for rel in tree_skipped {
            warnings.push(format!(
                "{section_at_root}: {rel} has no origin remote; not listed"
            ));
            skipped.push(format!("{section_at_root}: {rel}"));
        }

        // The root itself can be a repository: normally via `.git`, at home
        // also through yadm, which keeps its repository elsewhere.
        let mut entries: Vec<Entry> = Vec::new();
        if root.join(".git").exists() {
            let name = root_label(&root);
            match config::git_origin(&root) {
                Some(upstream) => entries.push(Entry {
                    name,
                    section: section_at_root.clone(),
                    upstream,
                    cmd: None,
                    path: root.clone(),
                }),
                None => skipped.push(format!("{section_at_root}: <root>")),
            }
        } else if let Some(upstream) = config::yadm_origin(&root) {
            entries.push(Entry {
                name: "yadm".to_string(),
                section: section_at_root.clone(),
                upstream,
                cmd: None,
                path: root.clone(),
            });
        }

        for found in &found {
            let (chain, name) = split(&found.rel);
            let path = root.join(&found.rel);
            if !seen.insert(path.clone()) {
                warnings.push(format!(
                    "{}: {} is already discovered under another tree; skipped",
                    path.display(),
                    name
                ));
                continue;
            }
            entries.push(Entry {
                name,
                section: section_name(&chain, tree),
                upstream: found.upstream.clone(),
                cmd: None,
                path,
            });
        }

        // Declared repos join the view even while they are not on disk yet.
        // A declared entry replaces a discovered one of the same name: the
        // user's explicit words (name, `cmd`) win over the scan.
        for repo in &tree.repos {
            let entry = declared_entry(tree, repo);
            if let Some(existing) = entries
                .iter_mut()
                .find(|e| e.section == entry.section && e.name == entry.name)
            {
                if existing.path != entry.path {
                    warnings.push(format!(
                        "the declared repo {} in {} replaces the discovered folder {}",
                        entry.name,
                        entry.section,
                        existing.path.display()
                    ));
                }
                *existing = entry;
            } else {
                entries.push(entry);
            }
        }

        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in entries {
            sections
                .entry(entry.section.clone())
                .or_default()
                .push(entry);
        }
    }

    Report {
        view: View {
            sections: sections
                .into_iter()
                .map(|(name, repos)| Section { name, repos })
                .collect(),
            interval: declaration.interval(),
        },
        skipped,
        warnings,
    }
}

fn declared_entry(tree: &Tree, repo: &Repo) -> Entry {
    let (chain, _) = split(repo.dir());
    Entry {
        name: repo.name.clone(),
        section: section_name(&chain, tree),
        upstream: repo.upstream.clone(),
        cmd: repo.cmd.clone(),
        path: config::repo_path(tree, repo),
    }
}

/// Find a repo by label, optionally pinned to a section.
///
/// An unqualified name containing a slash is matched literally; it is never
/// read as `section/name`. To disambiguate a label that exists in several
/// sections, pass the section — or write `section…/name`, split at the last
/// slash.
pub fn find<'a>(
    view: &'a View,
    repo: &str,
    section: Option<&str>,
) -> Result<(&'a Section, &'a Entry), String> {
    let in_section = |s: &'a Section| section.is_none_or(|want| s.name == want);
    let mut matches: Vec<(&Section, &Entry)> = view
        .sections
        .iter()
        .filter(|s| in_section(s))
        .filter_map(|s| s.repos.iter().find(|e| e.name == repo).map(|e| (s, e)))
        .collect();
    if matches.is_empty() && section.is_none() && repo.contains('/') {
        let (chain, name) = split(repo);
        matches = view
            .sections
            .iter()
            .filter(|s| s.name == chain)
            .filter_map(|s| s.repos.iter().find(|e| e.name == name).map(|e| (s, e)))
            .collect();
    }
    match matches.as_slice() {
        [(s, e)] => Ok((s, e)),
        [] => Err(format!(
            "there is no repo {repo:?} on the page; discovered repos appear while \
             their folder exists, declared ones are added to {file}",
            file = config::MANIFEST_FILE
        )),
        many => Err(format!(
            "{repo:?} exists in several sections ({}); name the section to pick one",
            many.iter()
                .map(|(s, _)| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;
    use crate::config::ENV_LOCK;

    fn tmp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("repo-launcher-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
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

    fn names<'a>(view: &'a View, section: &str) -> Vec<&'a str> {
        view.sections
            .iter()
            .find(|s| s.name == section)
            .map(|s| s.repos.iter().map(|e| e.name.as_str()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn sections_follow_the_folder_chain() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("sections");
        make_repo(&base, "alpha", Some("https://example.com/a.git"));
        make_repo(&base, "src/cepat", Some("https://example.com/b.git"));
        make_repo(&base, "src/upstream/lib", Some("https://example.com/c.git"));
        make_repo(
            &base,
            "src/tmp/scratch/toy",
            Some("https://example.com/d.git"),
        );

        let text = format!(
            "[[tree]]\nname = \"home\"\nroot = {:?}",
            base.display().to_string()
        );
        let report = build(&parse(&text).unwrap());
        assert_eq!(report.warnings, Vec::<String>::new());

        let view = &report.view;
        // Repos at the root itself belong to the tree's named section.
        assert_eq!(
            view.sections
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["home", "src", "src/tmp/scratch", "src/upstream"]
        );
        assert_eq!(names(view, "home"), vec!["alpha"]);
        assert_eq!(names(view, "src"), vec!["cepat"]);
        assert_eq!(names(view, "src/upstream"), vec!["lib"]);
        assert_eq!(names(view, "src/tmp/scratch"), vec!["toy"]);

        let (s, e) = find(view, "toy", None).unwrap();
        assert_eq!(s.name, "src/tmp/scratch");
        assert_eq!(e.path, base.join("src/tmp/scratch/toy"));
        assert_eq!(e.bottom_cmd(), config::DEFAULT_BOTTOM_CMD);
    }

    #[test]
    fn a_repo_at_the_root_lands_in_the_trees_section() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("rootrepo");
        make_repo(&base, ".git-holder", None); // ensure base exists as a dir
        std::fs::create_dir_all(&base).unwrap();
        git(&base, &["init", "-q"]);
        git(
            &base,
            &["remote", "add", "origin", "https://example.com/root.git"],
        );

        let text = format!(
            "[[tree]]\nname = \"home\"\nroot = {:?}",
            base.display().to_string()
        );
        let view = build(&parse(&text).unwrap()).view;
        assert_eq!(
            names(&view, "home"),
            vec![base.file_name().unwrap().to_str().unwrap()]
        );

        // Without a name, the label is the root's last component.
        let text = format!("[[tree]]\nroot = {:?}", base.display().to_string());
        let view = build(&parse(&text).unwrap()).view;
        let label = base.file_name().unwrap().to_str().unwrap();
        assert_eq!(view.sections.len(), 1);
        assert_eq!(view.sections[0].name, label);
    }

    #[test]
    fn declared_repos_appear_even_while_missing() {
        let base = tmp("declared");
        std::fs::create_dir_all(base.join("src")).unwrap();
        let text = format!(
            "[[tree]]\nname = \"home\"\nroot = {:?}\n\n  [[tree.repos]]\n  name = \"wish\"\n  upstream = \"https://example.com/wish.git\"\n  dir = \"src/wish\"\n  cmd = \"lazygit\"\n",
            base.display().to_string()
        );
        let view = build(&parse(&text).unwrap()).view;
        let (s, e) = find(&view, "wish", None).unwrap();
        assert_eq!(s.name, "src");
        assert_eq!(e.path, base.join("src/wish"));
        assert_eq!(e.bottom_cmd(), "lazygit");
        assert_eq!(config::local_state(&e.path), config::LocalState::Clone);
    }

    #[test]
    fn a_declared_repo_replaces_the_discovered_one() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("replace");
        make_repo(&base, "alpha", Some("https://example.com/a.git"));
        let text = format!(
            "[[tree]]\nroot = {:?}\n\n  [[tree.repos]]\n  name = \"alpha\"\n  upstream = \"https://example.com/a.git\"\n  cmd = \"htop\"\n",
            base.display().to_string()
        );
        let report = build(&parse(&text).unwrap());
        let view = &report.view;
        let label = base.file_name().unwrap().to_str().unwrap();
        let listed = names(view, label);
        assert_eq!(listed, vec!["alpha"]);
        let (_, e) = find(view, "alpha", None).unwrap();
        assert_eq!(e.bottom_cmd(), "htop");
    }

    #[test]
    fn overlapping_trees_do_not_duplicate_buttons() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("overlap");
        make_repo(&base, "src/alpha", Some("https://example.com/a.git"));
        let root = format!("{:?}", base.display().to_string());
        let text = format!(
            "[[tree]]\nroot = {root}\n\n[[tree]]\nname = \"inside\"\nroot = {root_sub}\n",
            root_sub = format!("{:?}", base.join("src").display().to_string())
        );
        let report = build(&parse(&text).unwrap());
        let view = &report.view;
        assert_eq!(names(view, "src"), vec!["alpha"]);
        assert_eq!(names(view, "inside"), Vec::<&str>::new());
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("already discovered")),
            "{:?}",
            report.warnings
        );
    }

    #[test]
    fn find_resolves_names_sections_and_qualifiers() {
        let _env = ENV_LOCK.lock().unwrap();
        let base = tmp("find");
        make_repo(&base, "src/alpha", Some("https://example.com/a.git"));
        make_repo(&base, "work/alpha", Some("https://example.com/b.git"));
        let text = format!("[[tree]]\nroot = {:?}", base.display().to_string());
        let view = build(&parse(&text).unwrap()).view;

        // Ambiguous bare name; the section settles it.
        assert!(find(&view, "alpha", None).is_err());
        let (s, e) = find(&view, "alpha", Some("work")).unwrap();
        assert_eq!(e.upstream, "https://example.com/b.git");
        assert_eq!(s.name, "work");

        // A slashed path qualifies: the last slash separates the section.
        let (_, e) = find(&view, "work/alpha", None).unwrap();
        assert_eq!(e.upstream, "https://example.com/b.git");

        // A slashed name with no match stays a literal name lookup.
        let err = find(&view, "src/nope", None).unwrap_err();
        assert!(err.contains("no repo"), "{err}");
    }

    #[test]
    fn a_missing_tree_root_is_a_warning_not_an_error() {
        let text = "[[tree]]\nroot = \"~/definitely/not/here\"\n";
        let report = build(&parse(text).unwrap());
        assert!(report.view.sections.is_empty());
        assert_eq!(report.warnings.len(), 1);
    }
}
