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

use crate::config::{self, LocalState};
use crate::view::{self, Entry, View};
use crate::wayland::{Geometry, Session, Window};
use crate::Logger;

const TERMINAL: &str = "ghostty";
/// How Ghostty identifies its windows to the compositor.
const TERMINAL_APP_ID: &str = "com.mitchellh.ghostty";
const EDITOR: &str = "codium";
/// Total time one launch may take, clone included. Both entry points pass it;
/// `launch` clamps each step to what is left of it.
pub const DEFAULT_BUDGET: Duration =
    Duration::from_secs(CLONE_TIMEOUT.as_secs() + BUDGET.as_secs());
/// Time the compositor part of a launch may take.
const BUDGET: Duration = Duration::from_secs(55);
/// Time one clone may take.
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

/// A clone the launcher started can leave a partial folder behind when it is
/// killed. That folder was missing or empty before cloning — the launcher owns
/// it — so remove it instead of leaving a **Blocked** folder the next launch
/// would refuse to touch. Folders the user made stay untouched.
fn remove_partial_clone(path: &Path, launcher_owned: bool, log: &mut Logger) {
    if !launcher_owned || config::local_state(path) != LocalState::Blocked {
        return;
    }
    match std::fs::remove_dir_all(path) {
        Ok(()) => log.log(format!("removed the partial clone at {}", path.display())),
        Err(e) => log.log(format!(
            "could not remove the partial clone at {}: {e}",
            path.display()
        )),
    }
}

/// Make sure the repo is checked out, then open the workspace for it.
///
/// Timing is cooperative: each step is clamped to what is left of `budget` —
/// the clone at most `CLONE_TIMEOUT`, the compositor part at most `BUDGET`,
/// and every compositor wait honours that deadline. A raw compositor
/// round-trip is not clamped, so a hung compositor can still outlast it.
pub fn launch(
    view: &View,
    repo: &str,
    section: Option<&str>,
    budget: Duration,
    log: &mut Logger,
) -> Result<Outcome, String> {
    let started = Instant::now();
    let remaining = || budget.saturating_sub(started.elapsed());
    let (_, entry) = view::find(view, repo, section)?;
    let (path, cloned) = ensure_checkout(entry, CLONE_TIMEOUT.min(remaining()), log)?;

    let mut session = Session::connect(BUDGET.min(remaining()))?;
    session.settle();
    let (layout_ok, windows) = open_workspace(&mut session, &path, entry.bottom_cmd(), log)?;
    Ok(Outcome {
        path,
        cloned,
        layout_ok,
        windows,
    })
}

/// Clone the repo if it is missing. An existing checkout is never touched.
/// The clone must finish inside `timeout`.
fn ensure_checkout(
    entry: &Entry,
    timeout: Duration,
    log: &mut Logger,
) -> Result<(PathBuf, bool), String> {
    let path = entry.path.clone();
    match config::local_state(&path) {
        LocalState::Repo => Ok((path, false)),
        LocalState::Clone => {
            log.log(format!(
                "{} does not exist yet; cloning {}",
                path.display(),
                entry.upstream
            ));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            // Missing or empty: the folder is the launcher's to clean up.
            let launcher_owned = config::local_state(&path) == LocalState::Clone;
            if let Err(error) = run_git(
                &["clone", &entry.upstream, &path.to_string_lossy()],
                timeout,
                log,
            ) {
                remove_partial_clone(&path, launcher_owned, log);
                return Err(error);
            }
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

    /// A clone the launcher kills leaves a partial folder behind. The launcher
    /// owns that folder — it was missing before cloning — so the folder is
    /// removed instead of lingering as **Blocked**.
    #[cfg(unix)]
    #[test]
    fn a_clone_killed_by_the_timeout_leaves_no_partial_folder() {
        let _env = crate::config::ENV_LOCK.lock().unwrap();
        use std::os::unix::fs::PermissionsExt;

        let base = std::env::temp_dir().join(format!(
            "repo-launcher-clone-timeout-{}",
            std::process::id()
        ));
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // A fake `git` that pretends to clone: leaves junk in the target, then
        // hangs until the timeout kills it. `exec` so the kill reaches sleep.
        let stub = bin.join("git");
        std::fs::write(
            &stub,
            "#!/bin/sh\n\
             /bin/mkdir -p \"$3\"\n\
             printf partial > \"$3/junk\"\n\
             exec /bin/sleep 30\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let target = base.join("repo");
        let entry = Entry {
            name: "repo".into(),
            section: "scratch".into(),
            upstream: "https://example.com/nope.git".into(),
            cmd: None,
            path: target.clone(),
        };
        let mut log = Logger::new(false);

        let old_path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", &bin);
        let result = ensure_checkout(&entry, Duration::from_millis(400), &mut log);
        std::env::set_var("PATH", old_path);

        let Err(error) = result else {
            panic!("the clone should be killed by the timeout, got: Ok(..)")
        };
        assert!(
            error.contains("did not finish in time"),
            "the clone should be killed by the timeout, got: {error}"
        );
        assert!(
            !target.exists(),
            "the partial clone folder should be removed"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
