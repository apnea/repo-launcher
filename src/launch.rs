//! Open a repo in a ready-made tiled workspace.
//!
//! Everything goes through the compositor; no keystrokes are synthesized.
//!
//! ```text
//! +---------------+---------------+
//! | shell         |               |
//! +---------------+    Codium     |
//! | opencode      |               |
//! +---------------+---------------+
//! ```
//!
//! The order matters. The compositor tiles each new window next to the focused
//! one, stacking top/bottom when that window is taller than wide. So: the
//! shell first, then Codium (it lands on the right), then the shell is focused
//! again and the bottom window lands below it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::{self, Group, LocalState, Manifest, Repo};
use crate::wayland::{Geometry, Session, Window};
use crate::Logger;

const TERMINAL: &str = "ghostty";
/// How Ghostty identifies its windows to the compositor.
const TERMINAL_APP_ID: &str = "com.mitchellh.ghostty";
const EDITOR: &str = "codium";
/// Total time one launch may take.
const BUDGET: Duration = Duration::from_secs(55);
const CLONE_TIMEOUT: Duration = Duration::from_secs(600);

/// One window of the finished workspace.
#[derive(Debug, Clone)]
pub struct Placed {
    pub role: &'static str,
    pub app_id: String,
    pub title: String,
    pub geometry: Option<Geometry>,
}

#[derive(Debug)]
pub struct Outcome {
    pub path: PathBuf,
    /// The repo was missing and has been cloned.
    pub cloned: bool,
    /// The three windows ended up where they should.
    pub layout_ok: bool,
    pub windows: Vec<Placed>,
}

/// Make sure the repo is checked out, then open the workspace for it.
pub fn launch(
    manifest: &Manifest,
    repo: &str,
    group: Option<&str>,
    log: &mut Logger,
) -> Result<Outcome, String> {
    let (group, repo) = config::find(manifest, repo, group)?;
    let (path, cloned) = ensure_checkout(group, repo, log)?;

    let mut session = Session::connect(BUDGET)?;
    session.settle();
    let (layout_ok, windows) = open_workspace(&mut session, &path, repo.bottom_cmd(), log)?;
    Ok(Outcome {
        path,
        cloned,
        layout_ok,
        windows,
    })
}

/// Clone the repo if it is missing. An existing checkout is never touched.
pub fn ensure_checkout(
    group: &Group,
    repo: &Repo,
    log: &mut Logger,
) -> Result<(PathBuf, bool), String> {
    let path = config::repo_path(group, repo);
    match config::local_state(&path) {
        LocalState::Repo => Ok((path, false)),
        LocalState::Clone => {
            log.log(format!(
                "{} does not exist yet; cloning {}",
                path.display(),
                repo.upstream
            ));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            run_git(
                &["clone", &repo.upstream, &path.to_string_lossy()],
                CLONE_TIMEOUT,
                log,
            )?;
            if config::local_state(&path) != LocalState::Repo {
                return Err(format!(
                    "cloning into {} did not produce a git repository",
                    path.display()
                ));
            }
            Ok((path, true))
        }
        LocalState::Blocked => Err(format!(
            "{} exists but is not a git repository; nothing was changed",
            path.display()
        )),
    }
}

fn open_workspace(
    session: &mut Session,
    path: &Path,
    bottom_cmd: &str,
    log: &mut Logger,
) -> Result<(bool, Vec<Placed>), String> {
    // "Navigate to a new workspace": the empty one the compositor keeps at the end.
    let target = session.trailing_workspace()?;
    if !session.is_empty(&target.id) {
        return Err("the last workspace is not empty, so there is no spare one to use".into());
    }
    session.activate(&target.id)?;
    session.set_tiling(&target.id, true)?;
    log.log("switched to the empty workspace at the end and switched tiling on");

    let working_dir = format!("--working-directory={}", path.display());
    let is_terminal = |w: &Window| w.app_id == TERMINAL_APP_ID;
    let is_editor = |w: &Window| {
        let id = w.app_id.to_lowercase();
        id.contains("codeoss") || id.contains("codium") || id.contains("vscode")
    };

    // 1. The shell. It fills the workspace.
    let before = session.window_ids();
    new_terminal_window(session, log, &[&working_dir])?;
    let shell = session.wait_for_new_window(&before, &target.id, is_terminal, "terminal", log)?;
    session.ensure_focused(&shell.id, log)?;

    // 2. The editor. It is tiled to the right of the focused shell.
    let before = session.window_ids();
    spawn(log, EDITOR, &["-n", &path.display().to_string()])?;
    log.log(format!("started {EDITOR} for {}", path.display()));
    let editor = session.wait_for_new_window(&before, &target.id, is_editor, "editor", log)?;

    // 3. The bottom window, tiled below the shell, so the shell must be focused.
    session.refocus(&shell.id, log)?;
    let shell_program = login_shell();
    let command = bottom_window_command(&shell_program, bottom_cmd);
    let mut args: Vec<&str> = vec![&working_dir, "-e"];
    args.extend(command.iter().map(String::as_str));
    new_terminal_window(session, log, &args)?;
    log.log(format!(
        "started a terminal window below it, running {bottom_cmd:?} through {}",
        shell_program
    ));
    let bottom = session.wait_for_new_window(&before, &target.id, is_terminal, "terminal", log)?;

    // 4. Check the layout once the tiling animation has settled.
    std::thread::sleep(Duration::from_millis(600));
    let ids = [shell.id.clone(), bottom.id.clone(), editor.id.clone()];
    let geometries = session.wait_for_geometry(&ids);
    let roles = ["shell", "bottom", "editor"];
    let windows: Vec<Placed> = [shell, bottom, editor]
        .into_iter()
        .zip(roles)
        .zip(&geometries)
        .map(|((w, role), geometry)| Placed {
            role,
            app_id: w.app_id,
            title: w.title,
            geometry: *geometry,
        })
        .collect();
    for w in &windows {
        log.log(format!(
            "{:>6} window {:?}: {:?}",
            w.role, w.title, w.geometry
        ));
    }
    let layout_ok = matches!(
        geometries.as_slice(),
        [Some(s), Some(b), Some(e)]
            if b.y > s.y + 100 && (b.x - s.x).abs() < 200 && e.x > s.x + 500
    );
    log.log(if layout_ok {
        "layout is as intended: shell above the bottom window, editor on the right".to_string()
    } else {
        "layout is NOT as intended; the windows may need moving".to_string()
    });
    Ok((layout_ok, windows))
}

/// The user's shell, the program a terminal starts.
fn login_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|shell| Path::new(shell).is_file())
        .or_else(|| {
            // No SHELL in the environment (as in some services): ask the password database.
            let uid = unsafe { libc::getuid() }.to_string();
            std::process::Command::new("getent")
                .args(["passwd", &uid])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| {
                    String::from_utf8_lossy(&out.stdout)
                        .trim_end()
                        .split(':')
                        .nth(6)
                        .filter(|shell| Path::new(shell).is_file())
                        .map(str::to_string)
                })
        })
        .unwrap_or_else(|| "/bin/sh".to_string())
}

/// How the bottom window runs its command.
///
/// It goes through the user's shell in interactive login mode, exactly how a
/// terminal starts a shell. That matters: the command gets the same PATH and
/// environment variables as when it is typed into a terminal, which is where
/// tools like `opencode` usually install themselves. Shell syntax works too.
fn bottom_window_command(shell: &str, command: &str) -> Vec<String> {
    vec![
        shell.to_string(),
        "-i".to_string(),
        "-l".to_string(),
        "-c".to_string(),
        command.to_string(),
    ]
}

/// A command for launching a graphical app: detached from our input and output.
fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Terminal-specific variables would leak into the apps we start.
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        if key.starts_with("GHOSTTY_") || key.starts_with("TERM_PROGRAM") {
            cmd.env_remove(key.as_ref());
        }
    }
    cmd
}

fn spawn(log: &mut Logger, program: &str, args: &[&str]) -> Result<Child, String> {
    let shown = format!("{program} {}", args.join(" "));
    log.log(format!("running: {shown}"));
    command(program)
        .args(args)
        .spawn()
        .map_err(|e| format!("cannot start {shown}: {e}"))
}

/// Ask the running terminal for a new window.
///
/// `+new-window` hands the window to the running instance and returns at once;
/// the arguments after it are passed on. If there is no running instance it
/// fails, and a normal terminal process is started instead.
fn new_terminal_window(
    session: &mut Session,
    log: &mut Logger,
    args: &[&str],
) -> Result<(), String> {
    let mut child = command(TERMINAL)
        .arg("+new-window")
        .args(args)
        .spawn()
        .map_err(|e| format!("cannot start {TERMINAL}: {e}"))?;
    let started = Instant::now();
    let separate_instance = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break false,
            Ok(Some(status)) => {
                log.log(format!(
                    "{TERMINAL} +new-window failed ({status}); starting a separate {TERMINAL}"
                ));
                break true;
            }
            Ok(None) if started.elapsed() > Duration::from_secs(5) => {
                // Still running: it did not hand off and is showing the window itself.
                break false;
            }
            Ok(None) => {
                session.roundtrip()?;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(format!("cannot start {TERMINAL}: {e}")),
        }
    };
    if separate_instance {
        child = command(TERMINAL)
            .args(args)
            .spawn()
            .map_err(|e| format!("cannot start {TERMINAL}: {e}"))?;
    }
    // Dropping the handle does not stop the process.
    drop(child);
    Ok(())
}

/// Run git, with a time limit and without any way to prompt for input.
fn run_git(args: &[&str], timeout: Duration, log: &mut Logger) -> Result<(), String> {
    let mut child = command("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start git: {e}"))?;
    // Drain stderr on its own so git can never block on a full pipe.
    let captured = Arc::new(Mutex::new(String::new()));
    let sink = Arc::clone(&captured);
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut text = String::new();
            if std::io::BufReader::new(stderr)
                .read_to_string(&mut text)
                .is_ok()
            {
                *sink.lock().unwrap() = text;
            }
        });
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {} did not finish in time", args.join(" ")));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("git {} failed: {e}", args.join(" "))),
        }
    };
    let output = captured.lock().unwrap().trim().to_string();
    if !output.is_empty() {
        log.log(format!("git said: {output}"));
    }
    if !status.success() {
        return Err(format!(
            "git {} failed with {}; {}",
            args.join(" "),
            status,
            output
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottom_command_runs_through_an_interactive_login_shell() {
        assert_eq!(
            bottom_window_command("/bin/bash", "opencode"),
            vec!["/bin/bash", "-i", "-l", "-c", "opencode"]
        );
        // Shell syntax is passed on whole, not split into words.
        assert_eq!(
            bottom_window_command("/bin/zsh", "a | b; c > d").pop(),
            Some("a | b; c > d".to_string())
        );
    }
}
