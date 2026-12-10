//! `repo-launcher`: one button per repo, each opening a ready-made tiled
//! workspace with a shell, Codium and a second terminal window.
//!
//! `repos.toml` and `web/` are read from the checkout this binary belongs to
//! (`REPO_LAUNCHER_HOME`, or the current directory).

mod config;
mod launch;
mod server;
mod wayland;

use std::path::PathBuf;
use std::time::{Duration, Instant};

const USAGE: &str = "\
usage: repo-launcher <command>

  serve [--port N]                 the web page (default port 4747)
  launch <repo> [--group G]        open the tiled workspace for a repo
  import <group> <dir> [--depth N] fill one group of repos.toml from a directory
  list                             show the manifest and what is checked out
  info                             show workspaces and windows (read-only)

Options: --home <dir>  where repos.toml and web/ live (default: REPO_LAUNCHER_HOME, or .)
A repo can be written as group/name when the name exists in several groups.";

/// Collects log lines and, for command-line use, echoes them.
pub struct Logger {
    started: Instant,
    echo: bool,
    lines: Vec<String>,
}

impl Logger {
    pub fn new(echo: bool) -> Self {
        Logger {
            started: Instant::now(),
            echo,
            lines: Vec::new(),
        }
    }

    pub fn log(&mut self, message: impl Into<String>) {
        let line = format!(
            "[{:6} ms] {}",
            self.started.elapsed().as_millis(),
            message.into()
        );
        if self.echo {
            eprintln!("{line}");
        }
        self.lines.push(line);
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn seconds(&self) -> f64 {
        (self.started.elapsed().as_secs_f64() * 10.0).round() / 10.0
    }
}

fn main() {
    let mut home: Option<PathBuf> = None;
    let mut args: Vec<String> = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--home" => home = it.next().map(PathBuf::from),
            other => args.push(other.to_string()),
        }
    }
    if let Some(home) = home {
        std::env::set_var("REPO_LAUNCHER_HOME", home);
    }

    let command = args.first().map(String::as_str);
    let result = match command {
        Some("serve") => serve(&args[1..]),
        Some("launch") => launch_cmd(&args[1..]),
        Some("import") => import_cmd(&args[1..]),
        Some("list") => list(),
        Some("info") => info(),
        Some("help") | Some("--help") | None => {
            eprintln!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command {other:?}\n\n{USAGE}")),
    };
    if let Err(message) = result {
        eprintln!("repo-launcher: {message}");
        std::process::exit(1);
    }
}

/// Split `--flag value` options from plain arguments.
fn options(args: &[String], flags: &[&str]) -> (Vec<String>, Vec<(String, Option<String>)>) {
    let mut positional = Vec::new();
    let mut options = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if flags.contains(&arg.as_str()) {
            let value = it.next().cloned();
            options.push((arg.clone(), value));
        } else if !arg.starts_with("--") {
            positional.push(arg.clone());
        }
    }
    (positional, options)
}

fn value_of(options: &[(String, Option<String>)], flag: &str) -> Result<Option<String>, String> {
    match options.iter().find(|(name, _)| name == flag) {
        None => Ok(None),
        Some((_, Some(value))) => Ok(Some(value.clone())),
        Some((_, None)) => Err(format!("{flag} needs a value")),
    }
}

fn serve(args: &[String]) -> Result<(), String> {
    let port = match value_of(&options(args, &["--port"]).1, "--port")? {
        Some(port) => port
            .parse::<u16>()
            .map_err(|_| "not a port number".to_string())?,
        None => match std::env::var("REPO_LAUNCHER_PORT") {
            Ok(port) => port
                .parse::<u16>()
                .map_err(|_| "REPO_LAUNCHER_PORT is not a port number".to_string())?,
            Err(_) => server::DEFAULT_PORT,
        },
    };
    let home = config::home();
    if !home.join("web").join("index.html").is_file() {
        return Err(format!(
            "{} has no web/index.html; run this from the repository checkout or set REPO_LAUNCHER_HOME",
            home.display()
        ));
    }
    server::serve(home, port)
}

fn launch_cmd(args: &[String]) -> Result<(), String> {
    let (positional, options) = options(args, &["--group"]);
    let Some(repo) = positional.first().cloned() else {
        return Err(format!("launch needs a repo name\n\n{USAGE}"));
    };
    let group = value_of(&options, "--group")?;
    let manifest = config::load(&config::home())?;
    let mut log = Logger::new(true);
    // Last resort so a stuck launch can never hold the terminal forever.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(70));
        eprintln!("repo-launcher: giving up, the launch took too long");
        std::process::exit(3);
    });
    let outcome = launch::launch(&manifest, &repo, group.as_deref(), &mut log)?;
    eprintln!(
        "repo-launcher: {} opened in {} s{}",
        repo,
        log.seconds(),
        if outcome.layout_ok {
            ""
        } else {
            " (but the windows are not in the intended layout)"
        }
    );
    Ok(())
}

fn import_cmd(args: &[String]) -> Result<(), String> {
    let (positional, opts) = options(args, &["--depth"]);
    let depth = match value_of(&opts, "--depth")? {
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|d| *d > 0)
            .ok_or("--depth needs a positive number")?,
        None => config::DEFAULT_IMPORT_DEPTH,
    };
    let [group, directory] = &positional[..] else {
        return Err("usage: repo-launcher import <group> <directory> [--depth N]".to_string());
    };
    let report = config::import(&config::home(), group, directory, depth)?;
    println!(
        "group {:?} ({}): {} repos in {}",
        report.group,
        directory,
        report.repos.len(),
        report.manifest.display()
    );
    for name in &report.repos {
        println!("  {name}");
    }
    for name in &report.added {
        println!("  added {name}");
    }
    for name in &report.removed {
        println!("  removed {name} (not on disk any more)");
    }
    for name in &report.skipped {
        println!("  skipped {name} (no origin remote)");
    }
    Ok(())
}

fn list() -> Result<(), String> {
    let home = config::home();
    let manifest = config::load(&home)?;
    if manifest.groups.is_empty() {
        println!(
            "{} lists no repos yet; fill a group with: ./import.sh <group> <directory>",
            config::manifest_path(&home).display()
        );
    }
    for group in &manifest.groups {
        println!("{} ({})", group.name, group.root);
        for repo in &group.repos {
            let state = match config::local_state(&config::repo_path(group, repo)) {
                config::LocalState::Repo => "checked out",
                config::LocalState::Clone => "cloned on first launch",
                config::LocalState::Blocked => "NOT a git repo",
            };
            println!("  {:<40} {}", repo.name, state);
            println!("  {:<40} {}", "", repo.upstream);
        }
    }
    Ok(())
}

fn info() -> Result<(), String> {
    let mut session = wayland::Session::connect(Duration::from_secs(10))?;
    session.settle();
    print!("{}", session.describe_all());
    Ok(())
}
