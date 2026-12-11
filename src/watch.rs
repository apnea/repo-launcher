//! Keeps the view current: rebuild it every interval, tell the journal what
//! changed.
//!
//! The declaration is re-read on every tick, so editing `repos.toml` — a new
//! tree, a declared repo, a different interval — takes effect without a
//! restart. The page reads the latest report through [`Watch`].

use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::config::{self, Declaration};
use crate::view::{self, Report, View};
use crate::Logger;

/// Shared, ever-current result of the last scan.
pub struct Watch {
    state: RwLock<Arc<Report>>,
    /// Set while `repos.toml` cannot be read or parsed; cleared on the next
    /// good read.
    problem: RwLock<Option<String>>,
}

impl Watch {
    pub fn view(&self) -> Arc<View> {
        Arc::new(self.report().view.clone())
    }

    pub fn report(&self) -> Arc<Report> {
        self.state.read().unwrap().clone()
    }

    /// What is wrong with `repos.toml` right now, if anything.
    pub fn problem(&self) -> Option<String> {
        self.problem.read().unwrap().clone()
    }
}

/// Build the first report, then keep rebuilding on a thread of its own.
///
/// A declaration that cannot be read does not stop the launcher: it starts
/// with an empty view and the problem is reported through [`Watch::problem`].
pub fn start(home: PathBuf) -> Arc<Watch> {
    let (declaration, problem) = match config::load(&home) {
        Ok(declaration) => (declaration, None),
        Err(e) => {
            eprintln!("repo-launcher: {e}");
            (Declaration::default(), Some(e))
        }
    };
    let watch = Arc::new(Watch {
        state: RwLock::new(Arc::new(view::build(&declaration))),
        problem: RwLock::new(problem),
    });
    let worker = Arc::clone(&watch);
    std::thread::spawn(move || loop {
        let interval = match config::load(&home) {
            Ok(declaration) => {
                let mut log = Logger::new(false);
                let report = view::build(&declaration);
                announce(&worker, &report, &mut log);
                *worker.state.write().unwrap() = Arc::new(report);
                *worker.problem.write().unwrap() = None;
                declaration.interval()
            }
            Err(e) => {
                eprintln!("repo-launcher: {e}");
                *worker.problem.write().unwrap() = Some(e);
                config::DEFAULT_INTERVAL
            }
        };
        std::thread::sleep(Duration::from_secs(interval));
    });
    watch
}

/// Log what a new report changes compared with the last one, plus any notes
/// that have not been told yet.
fn announce(watch: &Watch, report: &Report, log: &mut Logger) {
    let previous = watch.report();
    if report.view != previous.view {
        let before = index(&previous.view);
        let after = index(&report.view);
        for key in after.difference(&before) {
            log.log(format!("discovered {key}"));
        }
        for key in before.difference(&after) {
            log.log(format!("{key} is gone"));
        }
    }
    for note in &report.warnings {
        log.log(format!("note: {note}"));
    }
}

/// The `(section, name)` of every button, as sortable strings.
fn index(view: &View) -> std::collections::BTreeSet<String> {
    view.sections
        .iter()
        .flat_map(|s| {
            s.repos
                .iter()
                .map(move |e| format!("{}/{}", s.name, e.name))
        })
        .collect()
}
