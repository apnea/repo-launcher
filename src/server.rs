//! The local web page and its two endpoints.
//!
//! Bound to loopback only. The one thing it can do on request is launch a repo
//! that is named in the manifest, so a page can never make it run an arbitrary
//! command. Cross-site requests are turned away three ways: the `Host` must be
//! ours, the body must be JSON (which forces a CORS preflight that is never
//! answered), and browsers' own origin hints must say "same origin".

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;
use tiny_http::{Header, Method, Request, Response, Server};

use crate::config::{self, LocalState, Manifest};
use crate::{launch, Logger};

pub const DEFAULT_PORT: u16 = 4747;
/// Requests larger than this are rejected without being read.
const MAX_BODY: usize = 64 * 1024;

type Reply = Result<(u16, String, &'static str), (u16, String)>;

/// Serve the page and the API until the process is stopped.
pub fn serve(home: PathBuf, port: u16) -> Result<(), String> {
    let server = Server::http(("127.0.0.1", port))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    eprintln!(
        "repo-launcher: serving {} at http://127.0.0.1:{port}/",
        home.display()
    );
    // Only one launch at a time: two would race for the same spare workspace.
    let launching = Mutex::new(());
    for request in server.incoming_requests() {
        handle(request, &home, port, &launching);
    }
    Ok(())
}

fn handle(mut request: Request, home: &Path, port: u16, launching: &Mutex<()>) {
    let path = request.url().split('?').next().unwrap_or("").to_string();
    let reply = match (request.method().clone(), path.as_str()) {
        (Method::Get, "/") | (Method::Get, "/index.html") => page(home),
        (Method::Get, "/api/repos") => repos(home),
        (Method::Post, "/api/launch") => launch_request(&mut request, home, port, launching),
        _ => Err((404, "there is nothing here".into())),
    };
    let (status, body, content_type) = match reply {
        Ok(reply) => reply,
        Err((status, message)) => (
            status,
            json!({ "ok": false, "error": message }).to_string(),
            "application/json; charset=utf-8",
        ),
    };
    // Read again on every request, so a `git pull` shows up on the next reload.
    let headers = vec![
        Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()).expect("static header"),
        Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).expect("static header"),
    ];
    let mut response = Response::from_string(body).with_status_code(status);
    for header in headers {
        response = response.with_header(header);
    }
    let _ = request.respond(response);
}

fn page(home: &Path) -> Reply {
    match std::fs::read_to_string(home.join("web").join("index.html")) {
        Ok(html) => Ok((200, html, "text/html; charset=utf-8")),
        Err(e) => Err((
            500,
            format!("cannot read {}: {e}", home.join("web/index.html").display()),
        )),
    }
}

fn repos(home: &Path) -> Reply {
    let manifest = config::load(home).map_err(|e| (500, e))?;
    let groups: Vec<_> = manifest
        .groups
        .iter()
        .map(|group| {
            let repos: Vec<_> = group
                .repos
                .iter()
                .map(|repo| {
                    let path = config::repo_path(group, repo);
                    json!({
                        "name": repo.name,
                        "upstream": repo.upstream,
                        "cmd": repo.bottom_cmd(),
                        "path": path.display().to_string(),
                        // "repo": checked out, "clone": will be cloned on first launch,
                        // "blocked": exists but is not a repository.
                        "state": match config::local_state(&path) {
                            LocalState::Repo => "repo",
                            LocalState::Clone => "clone",
                            LocalState::Blocked => "blocked",
                        },
                    })
                })
                .collect();
            json!({ "name": group.name, "root": group.root, "repos": repos })
        })
        .collect();
    Ok((
        200,
        json!({ "ok": true, "groups": groups }).to_string(),
        "application/json; charset=utf-8",
    ))
}

fn is_our_host(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

fn launch_request(request: &mut Request, home: &Path, port: u16, launching: &Mutex<()>) -> Reply {
    let headers = request.headers();
    let get = |name: &str| -> Option<&str> {
        headers
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    };
    let refuse = |why: &str| Err((403, format!("request refused: {why}")));

    let hosts: Vec<&str> = headers
        .iter()
        .filter(|h| h.field.as_str().as_str().eq_ignore_ascii_case("host"))
        .map(|h| h.value.as_str())
        .collect();
    if hosts.len() != 1 || !is_our_host(hosts[0], port) {
        return refuse("unexpected Host header");
    }
    let json_body =
        get("content-type").is_some_and(|c| c.to_ascii_lowercase().starts_with("application/json"));
    if !json_body {
        return refuse("body must be JSON");
    }
    if let Some(origin) = get("origin") {
        let ours = [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
        ];
        if !ours.iter().any(|o| o == origin) {
            return refuse("cross-origin request");
        }
    }
    if let Some(site) = get("sec-fetch-site") {
        if site != "same-origin" && site != "none" {
            return refuse("cross-site request");
        }
    }

    let mut body = String::new();
    if request
        .as_reader()
        .take(MAX_BODY as u64 + 1)
        .read_to_string(&mut body)
        .is_err()
        || body.len() > MAX_BODY
    {
        return Err((400, "cannot read the request body".into()));
    }
    let value: serde_json::Value = match serde_json::from_str(&body) {
        Ok(value) => value,
        Err(e) => return Err((400, format!("body is not valid JSON: {e}"))),
    };
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let Some(repo) = text("repo").filter(|r| !r.is_empty()) else {
        return Err((400, "the request needs a \"repo\" name".into()));
    };
    let group = text("group").filter(|g| !g.is_empty());

    let Ok(_guard) = launching.try_lock() else {
        return Err((409, "another launch is still running".into()));
    };
    let manifest: Manifest = match config::load(home) {
        Ok(manifest) => manifest,
        Err(e) => return Err((500, e)),
    };
    let mut log = Logger::new(false);
    let started = std::time::Instant::now();
    let result = launch::launch(&manifest, &repo, group.as_deref(), &mut log);
    let seconds = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let (status, body) = match result {
        Ok(outcome) => {
            let windows: Vec<_> = outcome
                .windows
                .iter()
                .map(|w| {
                    json!({
                        "role": w.role,
                        "appId": w.app_id,
                        "title": w.title,
                        "geometry": w.geometry.map(|g| json!({
                            "x": g.x, "y": g.y, "width": g.width, "height": g.height,
                        })),
                    })
                })
                .collect();
            let body = json!({
                "ok": true,
                "seconds": seconds,
                "cloned": outcome.cloned,
                "layoutOk": outcome.layout_ok,
                "path": outcome.path.display().to_string(),
                "windows": windows,
                "log": log.lines(),
            });
            (200, body.to_string())
        }
        Err(error) => {
            eprintln!("repo-launcher: launch of {repo:?} failed: {error}");
            for line in log.lines() {
                eprintln!("repo-launcher:   {line}");
            }
            let body = json!({
                "ok": false, "error": error, "seconds": seconds, "log": log.lines(),
            });
            (500, body.to_string())
        }
    };
    Ok((status, body, "application/json; charset=utf-8"))
}
