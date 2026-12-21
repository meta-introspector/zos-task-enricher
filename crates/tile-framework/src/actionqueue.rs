//! Tile actions as posts, executed by a local worker service.
//!
//! The rule this module enforces: no tile action is a refusal. Pressing a
//! tile's button writes an action request — as a durable post (`zos paste
//! post`, title `tile-action: TILE/ACTION`, body the request JSON) and as
//! a file in the shared queue — and returns a queued receipt with the
//! action id. A worker service (`tile-worker`, run under systemd) drains
//! the queue, executes the mapped local tool, posts the result back as a
//! reply to the action post, and drops a result file the tile server
//! serves on `action=result` polls.
//!
//! Configuration is the environment: `TILE_ACTION_DIR` (default
//! `/mnt/data3/kant/tile-actions`, shared between the tile servers and
//! the worker regardless of which user each runs as),
//! `TILE_ACTION_NO_POST=1` disables the paste posting (tests),
//! `FORGEJO_BASE`/`FORGEJO_TOKEN`, `IPFS_RPC_BASE`, `TILE_GIT_REPO`,
//! `LEAN_BIN`.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tile_core::json::{parse, Json};

/// The shared action queue directory (queue/, done/, work/, posts/).
pub fn queue_dir() -> PathBuf {
    std::env::var("TILE_ACTION_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/mnt/data3/kant/tile-actions"))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn next_id() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{}", now_unix(), std::process::id(), n)
}

fn ensure_dirs(base: &Path) -> Result<(), String> {
    for sub in ["queue", "done", "work", "posts"] {
        fs::create_dir_all(base.join(sub)).map_err(|e| format!("create {}: {e}", base.join(sub).display()))?;
    }
    Ok(())
}

/// One tile action request. This is the post body and the queue file.
#[derive(Debug, Clone)]
pub struct ActionRequest {
    pub id: String,
    pub tile: String,
    pub action: String,
    pub title: String,
    pub paste_id: String,
    pub content: String,
    pub source: String,
    pub requested_at: u64,
    pub post_id: String,
    pub post_cid: String,
}

impl ActionRequest {
    pub fn new(tile: &str, action: &str, title: &str, paste_id: &str, content: &str, source: &str) -> Self {
        ActionRequest {
            id: next_id(),
            tile: tile.to_string(),
            action: action.to_string(),
            title: title.to_string(),
            paste_id: paste_id.to_string(),
            content: content.to_string(),
            source: source.to_string(),
            requested_at: now_unix(),
            post_id: String::new(),
            post_cid: String::new(),
        }
    }

    pub fn to_json(&self) -> Json {
        Json::obj([
            ("id", Json::str(self.id.clone())),
            ("tile", Json::str(self.tile.clone())),
            ("action", Json::str(self.action.clone())),
            ("title", Json::str(self.title.clone())),
            ("paste_id", Json::str(self.paste_id.clone())),
            ("content", Json::str(self.content.clone())),
            ("source", Json::str(self.source.clone())),
            ("requested_at", Json::Num(self.requested_at as f64)),
            ("post_id", Json::str(self.post_id.clone())),
            ("post_cid", Json::str(self.post_cid.clone())),
        ])
    }

    pub fn from_json(v: &Json) -> Option<ActionRequest> {
        Some(ActionRequest {
            id: v.get("id")?.as_str()?.to_string(),
            tile: v.get("tile").and_then(Json::as_str).unwrap_or("").to_string(),
            action: v.get("action").and_then(Json::as_str).unwrap_or("").to_string(),
            title: v.get("title").and_then(Json::as_str).unwrap_or("").to_string(),
            paste_id: v.get("paste_id").and_then(Json::as_str).unwrap_or("").to_string(),
            content: v.get("content").and_then(Json::as_str).unwrap_or("").to_string(),
            source: v.get("source").and_then(Json::as_str).unwrap_or("").to_string(),
            requested_at: v.get("requested_at").and_then(Json::as_f64).unwrap_or(0.0) as u64,
            post_id: v.get("post_id").and_then(Json::as_str).unwrap_or("").to_string(),
            post_cid: v.get("post_cid").and_then(Json::as_str).unwrap_or("").to_string(),
        })
    }
}

fn no_post() -> bool {
    std::env::var("TILE_ACTION_NO_POST").map(|v| v == "1").unwrap_or(false)
}

/// Post text through `zos paste post`; returns (id, cid, url) strings when
/// the receipt parses. Best-effort by design: callers treat failure as
/// "queued locally only" rather than losing the action.
pub fn post_text(title: &str, description: &str, keywords: &str, body: &str, reply_to: Option<&str>) -> Option<(String, String, String)> {
    if no_post() {
        return None;
    }
    let base = queue_dir();
    let _ = ensure_dirs(&base);
    let file = base.join("posts").join(format!("{}-{}.md", now_unix(), std::process::id()));
    fs::write(&file, body).ok()?;
    let mut cmd = Command::new("zos");
    cmd.arg("paste").arg("post")
        .arg("--title").arg(title)
        .arg("--description").arg(description)
        .arg("--keywords").arg(keywords)
        .arg("--file").arg(&file);
    if let Some(reply) = reply_to {
        if !reply.is_empty() {
            cmd.arg("--reply-to").arg(reply);
        }
    }
    let (rc, out, _err, _) = run_tool_full(&mut cmd, "", 60);
    if rc != 0 {
        return None;
    }
    let start = out.find('{')?;
    let receipt = parse(&out[start..]).ok()?;
    Some((
        receipt.get("id").and_then(Json::as_str).unwrap_or("").to_string(),
        receipt.get("cid").and_then(Json::as_str).unwrap_or("").to_string(),
        receipt.get("url").and_then(Json::as_str).unwrap_or("").to_string(),
    ))
}

/// Enqueue one action: queue file first (the worker's wakeup), then the
/// durable post describing it. Returns (action_id, post_id).
pub fn enqueue(tile: &str, action: &str, title: &str, paste_id: &str, content: &str, source: &str) -> Result<(String, String), String> {
    let base = queue_dir();
    ensure_dirs(&base)?;
    let mut req = ActionRequest::new(tile, action, title, paste_id, content, source);
    let queue_file = base.join("queue").join(format!("{}.json", req.id));
    fs::write(&queue_file, req.to_json().dump()).map_err(|e| format!("write {}: {e}", queue_file.display()))?;

    let post_title = format!("tile-action: {}/{}", tile, action);
    let description = format!("action {} of tile {} (paste {}, source {})", req.id, tile, paste_id, source);
    if let Some((post_id, cid, _url)) = post_text(&post_title, &description, &format!("tile-actions,{tile}"), &req.to_json().dump(), None) {
        req.post_id = post_id;
        req.post_cid = cid;
        let _ = fs::write(&queue_file, req.to_json().dump());
    }
    crate::debug_log!("enqueue: tile={} action={} id={} post={}", tile, action, req.id, req.post_id);
    Ok((req.id, req.post_id))
}

/// Read a finished result by action id.
pub fn read_result(id: &str) -> Option<Json> {
    if id.is_empty() || id.contains('/') || id.contains("..") {
        return None;
    }
    let file = queue_dir().join("done").join(format!("{id}.json"));
    let text = fs::read_to_string(file).ok()?;
    parse(&text).ok()
}

/// Find a finished result by the action post's id.
pub fn find_result_by_post(post_id: &str) -> Option<Json> {
    if post_id.is_empty() {
        return None;
    }
    let done = queue_dir().join("done");
    for entry in fs::read_dir(&done).ok()?.flatten() {
        let Ok(text) = fs::read_to_string(entry.path()) else { continue };
        let Ok(v) = parse(&text) else { continue };
        if v.get("action_post_id").and_then(Json::as_str) == Some(post_id) {
            return Some(v);
        }
    }
    None
}

/// Pending requests, oldest first (by id, which begins with the epoch).
pub fn list_requests() -> Vec<(PathBuf, ActionRequest)> {
    let base = queue_dir();
    let _ = ensure_dirs(&base);
    let mut out: Vec<(PathBuf, ActionRequest)> = Vec::new();
    let Ok(entries) = fs::read_dir(base.join("queue")) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().map(|e| e != "json").unwrap_or(true) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(v) = parse(&text) else { continue };
        if let Some(req) = ActionRequest::from_json(&v) {
            out.push((path, req));
        }
    }
    out.sort_by(|a, b| a.1.id.cmp(&b.1.id));
    out
}

/// Persist a result object as done/ID.json (the tile server reads these).
pub fn save_result(id: &str, value: &Json) -> Result<(), String> {
    let base = queue_dir();
    ensure_dirs(&base)?;
    let file = base.join("done").join(format!("{id}.json"));
    fs::write(&file, value.dump()).map_err(|e| format!("write {}: {e}", file.display()))
}

/// All finished results (done/ID.json), oldest id first.
pub fn list_results() -> Vec<(PathBuf, Json)> {
    let done = queue_dir().join("done");
    let mut out: Vec<(PathBuf, Json)> = Vec::new();
    let Ok(entries) = fs::read_dir(&done) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().map(|e| e != "json").unwrap_or(true) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        let Ok(v) = parse(&text) else { continue };
        out.push((path, v));
    }
    out.sort_by(|a, b| a.1.get("id").and_then(Json::as_str).unwrap_or("").cmp(b.1.get("id").and_then(Json::as_str).unwrap_or("")));
    out
}

/// Remove a queue file once its result is saved.
pub fn complete_request(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Run a command with stdin input and a wall-clock timeout, capturing
/// stdout/stderr on threads so large outputs cannot deadlock the wait.
pub fn run_tool_full(cmd: &mut Command, input: &str, timeout_secs: u64) -> (i64, String, String, bool) {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (-1, String::new(), format!("spawn failed: {e}"), false),
    };
    let mut stdin = child.stdin.take();
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let input_owned = input.to_string();
    let writer = std::thread::spawn(move || {
        if let Some(mut s) = stdin.take() {
            let _ = s.write_all(input_owned.as_bytes());
        }
    });
    let reader_out = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut p) = stdout_pipe.take() {
            let _ = p.read_to_string(&mut buf);
        }
        buf
    });
    let reader_err = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut p) = stderr_pipe.take() {
            let _ = p.read_to_string(&mut buf);
        }
        buf
    });
    let started = Instant::now();
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() > timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break,
        }
    }
    let status = child.wait().ok();
    let _ = writer.join();
    let out = reader_out.join().unwrap_or_default();
    let err = reader_err.join().unwrap_or_default();
    let rc = if timed_out {
        -1
    } else {
        status.and_then(|s| s.code()).map(|c| c as i64).unwrap_or(-1)
    };
    (rc, out, err, timed_out)
}

fn run_tool(prog: &str, args: &[&str], input: &str, timeout_secs: u64) -> (i64, String, String, bool) {
    let mut cmd = Command::new(prog);
    cmd.args(args);
    run_tool_full(&mut cmd, input, timeout_secs)
}

fn cap(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!("{kept}\n[truncated: {} chars total]", text.chars().count())
}

fn which_tool(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        if p.is_file() {
            return Some(p);
        }
        return None;
    }
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(':') {
        if dir.is_empty() {
            continue;
        }
        let cand = Path::new(dir).join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn lean_bin() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("LEAN_BIN") {
        if !explicit.is_empty() {
            return Some(PathBuf::from(explicit));
        }
    }
    if let Some(p) = which_tool("lean") {
        return Some(p);
    }
    // The lean-worker service on this host runs the nix-store lean4.
    let Ok(entries) = fs::read_dir("/nix/store") else { return None };
    let mut found: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.contains("-lean4-") {
            let cand = entry.path().join("bin").join("lean");
            if cand.is_file() {
                found.push(cand);
            }
        }
    }
    found.sort();
    found.into_iter().next()
}

fn missing_output(tool: &str, hint: &str) -> String {
    format!("tile-action-worker: {tool} is not available on this host. {hint}")
}

/// Count nodes and edges in a Tulip (.tlp) graph file, in-process: the
/// `(nodes 1 2 3)` declaration and the `(edge a b)` lines.
pub fn tulip_summary(content: &str) -> String {
    let mut nodes: Vec<String> = Vec::new();
    let mut edges = 0usize;
    for token_line in content.lines() {
        let line = token_line.trim();
        if let Some(rest) = line.strip_prefix("(nodes") {
            let body = rest.trim_end_matches(')');
            for tok in body.split_whitespace() {
                if tok.chars().all(|c| c.is_ascii_digit()) {
                    nodes.push(tok.to_string());
                }
            }
        } else if line.starts_with("(edge") {
            edges += 1;
        }
    }
    let n = nodes.len() as f64;
    let density = if n > 1.0 { (2.0 * edges as f64) / (n * (n - 1.0)) } else { 0.0 };
    format!(
        "tulip graph: nodes={} edges={} density={density:.4}\nnode ids: {}",
        nodes.len(),
        edges,
        nodes.join(",")
    )
}

/// The Forgejo API path an action reads. Pure, so the mapping is tested
/// without a server.
pub fn forgejo_path(action: &str) -> String {
    match action {
        "issues" => "/api/v1/issues/search?state=open&limit=20".to_string(),
        "prs" => "/api/v1/issues/search?type=pulls&state=open&limit=20".to_string(),
        "repos" => "/api/v1/repos/search?limit=20".to_string(),
        "issue" | "pull" => "/api/v1/user/issues?limit=20".to_string(),
        other => format!("/api/v1/{other}"),
    }
}

fn forgejo_execute(req: &ActionRequest) -> (String, i64) {
    let base = std::env::var("FORGEJO_BASE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:3000".to_string());
    let base = base.trim_end_matches('/');
    let url = format!("{base}{}", forgejo_path(&req.action));
    let mut args: Vec<String> = vec!["-s".into(), "-m".into(), "20".into(), "-w".into(), "\\nHTTP_STATUS:%{http_code}".into()];
    if let Ok(token) = std::env::var("FORGEJO_TOKEN") {
        if !token.is_empty() {
            args.push("-H".into());
            args.push(format!("Authorization: token {token}"));
        }
    }
    args.push(url.clone());
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (rc, out, err, timed_out) = run_tool("curl", &refs, "", 30);
    if timed_out {
        return (format!("forgejo action {} timed out after 30s ({url})", req.action), -1);
    }
    // curl prints only the -w trailer (HTTP_STATUS:000) when the connect
    // itself fails; that is an unreachable forge, not an empty answer.
    let body = out.trim().strip_suffix("HTTP_STATUS:000").map(|b| b.trim()).unwrap_or(out.trim());
    if rc != 0 && body.is_empty() {
        return (format!("forgejo unreachable at {base}: curl rc={rc} {}", cap(err.trim(), 400)), rc);
    }
    (cap(&out, 20000), rc)
}

fn git_execute(req: &ActionRequest) -> (String, i64) {
    let repo = std::env::var("TILE_GIT_REPO")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/home/mdupont/projects/task-enricher".to_string());
    let first = req.content.split_whitespace().next().unwrap_or("");
    let safe_ref = !first.is_empty()
        && first.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | '~' | '^'));
    let args: Vec<&str> = match req.action.as_str() {
        "branches" => vec!["branch", "-a"],
        "status" => vec!["status", "--short"],
        "diff" => vec!["diff", "--stat"],
        "show" => vec!["show", "--stat", if safe_ref { first } else { "HEAD" }],
        _ => vec!["log", "--oneline", "-n", "20"],
    };
    let mut full: Vec<&str> = vec!["-C", &repo];
    full.extend(args.iter().cloned());
    let (rc, out, err, _) = run_tool("git", &full, "", 30);
    if rc != 0 && out.is_empty() {
        return (format!("git {} failed in {repo} rc={rc}: {}", req.action, cap(err.trim(), 400)), rc);
    }
    (cap(&out, 20000), rc)
}

/// The sparse-index path for a crate name (`se/rd/serde`, `1/a`, …):
/// the index layout the cargo protocol serves under `/cargo/`.
pub fn sparse_cargo_path(name: &str) -> String {
    let n = name.trim().to_lowercase();
    if !n.is_ascii() || n.is_empty() {
        return n;
    }
    match n.len() {
        1 => format!("1/{n}"),
        2 => format!("2/{n}"),
        3 => format!("3/{}/{n}", &n[0..1]),
        _ => format!("{}/{}/{n}", &n[0..2], &n[2..4]),
    }
}

fn nora_get(url: &str) -> (i64, String, bool) {
    let (rc, out, err, timed_out) = run_tool("curl", &["-s", "-m", "20", "-w", "\\nHTTP_STATUS:%{http_code}", url], "", 30);
    if timed_out {
        return (-1, format!("timed out fetching {url}"), true);
    }
    let status: i64 = out
        .rsplit("HTTP_STATUS:")
        .next()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(-1);
    let body = out.trim().strip_suffix(&format!("HTTP_STATUS:{status}")).map(|b| b.trim().to_string()).unwrap_or_else(|| out.trim().to_string());
    if status == -1 || status == 0 {
        return (rc, format!("unreachable: curl rc={rc} {}", cap(err.trim(), 300)), true);
    }
    (status, body, false)
}

/// The nora tile talks to the registry server's HTTP API (the `nora`
/// binary itself only starts the server; the host runs it on
/// 127.0.0.1:4000 as `nora-host.service`): health for list/info without
/// a query, the cargo sparse index under `/cargo/` for crate queries.
fn nora_execute(req: &ActionRequest) -> (String, i64) {
    let base = std::env::var("NORA_BASE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:4000".to_string());
    let base = base.trim_end_matches('/');
    let query = req.content.split_whitespace().next().unwrap_or("");
    let needs_crate = matches!(req.action.as_str(), "search" | "info" | "versions") && !query.is_empty();
    if needs_crate {
        let url = format!("{base}/cargo/{}", sparse_cargo_path(query));
        let (status, body, unreachable) = nora_get(&url);
        if unreachable {
            return (format!("nora registry {body} (at {base})"), -1);
        }
        if status == 404 {
            return (format!("crate '{query}' is not in the nora mirror cache at {base} ({url} HTTP 404)"), 4);
        }
        if status != 200 {
            return (format!("nora registry answered HTTP {status} for {url}"), status);
        }
        if req.action == "versions" {
            let mut vers: Vec<String> = Vec::new();
            for line in body.lines() {
                if let Ok(v) = parse(line) {
                    if let Some(s) = v.get("vers").and_then(Json::as_str) {
                        vers.push(s.to_string());
                    }
                }
            }
            return (format!("versions of {query}: {}", vers.join(", ")), 0);
        }
        return (cap(&body, 20000), 0);
    }
    let (_status, body, unreachable) = nora_get(&format!("{base}/health"));
    if unreachable {
        return (format!("nora registry {body} (at {base})"), -1);
    }
    if req.action == "list" {
        let (cstatus, cbody, cunreach) = nora_get(&format!("{base}/cargo/index/config.json"));
        let config_note = if cunreach || cstatus != 200 {
            format!("index config unavailable (HTTP {cstatus})")
        } else {
            format!("cargo index config: {}", cap(&cbody, 400))
        };
        return (format!("{}\n\n{config_note}", cap(&body, 4000)), 0);
    }
    (cap(&body, 20000), 0)
}

fn ipfs_execute(req: &ActionRequest) -> (String, i64) {
    let base = std::env::var("IPFS_RPC_BASE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:8870".to_string());
    let base = base.trim_end_matches('/');
    let first = req.content.split_whitespace().next().unwrap_or("");
    let (url, form_file) = if req.action.starts_with("pin") {
        (format!("{base}/ipfs-rpc/api/v0/pin/add?arg={first}"), None)
    } else if req.action.starts_with("add") {
        (format!("{base}/ipfs-rpc/api/v0/add"), Some(first.to_string()))
    } else {
        (format!("{base}/ipfs-rpc/api/v0/swarm/peers"), None)
    };
    let mut args: Vec<String> = vec!["-s".into(), "-m".into(), "30".into(), "-X".into(), "POST".into()];
    let tmp_path;
    if let Some(_name) = form_file {
        tmp_path = queue_dir().join("work").join(format!("{}-add.bin", req.id));
        let _ = ensure_dirs(&queue_dir());
        if fs::write(&tmp_path, req.content.as_bytes()).is_err() {
            return (format!("ipfs add: cannot stage content under {}", queue_dir().display()), -1);
        }
        args.push("-F".into());
        args.push(format!("file=@{}", tmp_path.display()));
    }
    args.push(url.clone());
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (rc, out, err, _) = run_tool("curl", &refs, "", 40);
    if rc != 0 && out.is_empty() {
        return (format!("ipfs rpc unreachable at {base}: curl rc={rc} {}", cap(err.trim(), 400)), rc);
    }
    (cap(&out, 20000), rc)
}

fn tool_from_stdin(prog: &str, args: &[&str], content: &str, timeout: u64, label: &str) -> (String, i64) {
    let Some(path) = which_tool(prog) else {
        return (missing_output(prog, &format!("looked on PATH for {label}.")), -1);
    };
    let (rc, out, err, timed_out) = run_tool(path.to_str().unwrap_or(prog), args, content, timeout);
    if timed_out {
        return (format!("{prog} timed out after {timeout}s"), -1);
    }
    if rc != 0 && out.is_empty() {
        return (format!("{prog} rc={rc}: {}", cap(err.trim(), 2000)), rc);
    }
    (cap(&out, 50000), rc)
}

fn file_tool(prog_path: &Path, file: &Path, timeout: u64) -> (String, i64) {
    let (rc, out, err, timed_out) = run_tool(prog_path.to_str().unwrap_or(""), &[file.to_str().unwrap_or("")], "", timeout);
    if timed_out {
        return (format!("{} timed out after {timeout}s", prog_path.display()), -1);
    }
    if rc != 0 && out.is_empty() {
        return (format!("{} rc={rc}: {}", prog_path.display(), cap(err.trim(), 2000)), rc);
    }
    (cap(&out, 50000), rc)
}

/// Execute one queued action locally. Returns (output, rc); rc -2 means
/// no executor is mapped for this tile/action yet (the request is still
/// delivered and recorded — the mapping table is the only gap).
pub fn execute_action(req: &ActionRequest) -> (String, i64) {
    crate::debug_log!("execute_action: tile={} action={} id={}", req.tile, req.action, req.id);
    match req.tile.as_str() {
        "plantuml" => {
            let (out, rc) = tool_from_stdin("plantuml", &["-pipe", "-tsvg", "-charset", "UTF-8"], &req.content, 30, "plantuml renderer");
            if rc == 0 {
                (format!("plantuml rendered SVG ({} bytes):\n{out}", out.len()), rc)
            } else {
                (out, rc)
            }
        }
        "graphviz" => {
            let args: &[&str] = if req.action == "analyze" { &["-Tcanon"] } else { &["-Tsvg"] };
            tool_from_stdin("dot", args, &req.content, 30, "graphviz dot")
        }
        "minizinc" => {
            let Some(bin) = which_tool("minizinc") else {
                return (missing_output("minizinc", "install with: nix profile install nixpkgs#minizinc (or set MINIZINC_BIN)."), -1);
            };
            let dir = queue_dir().join("work");
            let _ = ensure_dirs(&queue_dir());
            let file = dir.join(format!("{}.mzn", req.id));
            if fs::write(&file, &req.content).is_err() {
                return (format!("minizinc: cannot write {}", file.display()), -1);
            }
            file_tool(&bin, &file, 60)
        }
        "lean" => {
            let Some(bin) = lean_bin() else {
                return (missing_output("lean", "looked on PATH, $LEAN_BIN, and /nix/store/*-lean4-*/bin/lean."), -1);
            };
            let dir = queue_dir().join("work");
            let _ = ensure_dirs(&queue_dir());
            let file = dir.join(format!("{}.lean", req.id));
            if fs::write(&file, &req.content).is_err() {
                return (format!("lean: cannot write {}", file.display()), -1);
            }
            file_tool(&bin, &file, 60)
        }
        "tulip" => (tulip_summary(&req.content), 0),
        "forgejo" => forgejo_execute(req),
        "git" => git_execute(req),
        "ipfs" => ipfs_execute(req),
        "gitcommits" if req.action == "enrich" => {
            let mut enrich_req = req.clone();
            enrich_req.action = "log".to_string();
            git_execute(&enrich_req)
        }
        "git2nora" if req.action == "inspect" => {
            let mut inspect_req = req.clone();
            inspect_req.action = "status".to_string();
            let (status_out, _rc1) = git_execute(&inspect_req);
            inspect_req.action = "log".to_string();
            let (log_out, rc2) = git_execute(&inspect_req);
            (format!("git2nora inspect:\nstatus:\n{status_out}\nlog:\n{log_out}"), rc2)
        }
        "nora" => nora_execute(req),
        _ => (
            format!(
                "tile-action-worker: no executor mapped for {}/{} yet; request recorded as post {} (action {}). Add the mapping in tile-framework actionqueue::execute_action to run this one locally.",
                req.tile, req.action, req.post_id, req.id
            ),
            -2,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tulip_counts_nodes_and_edges() {
        let body = "(nodes 1 2 3)\n(edge 1 2)\n(edge 2 3)\n(edge 1 3)\n";
        let out = tulip_summary(body);
        assert!(out.contains("nodes=3"), "{out}");
        assert!(out.contains("edges=3"), "{out}");
        assert!(out.contains("density=1.0000"), "{out}");
    }

    #[test]
    fn forgejo_paths_map_actions() {
        assert!(forgejo_path("issues").contains("/issues/search"));
        assert!(forgejo_path("prs").contains("type=pulls"));
        assert!(forgejo_path("repos").contains("/repos/search"));
        assert!(forgejo_path("issue").contains("/user/issues"));
    }

    #[test]
    fn sparse_paths_follow_the_cargo_layout() {
        assert_eq!(sparse_cargo_path("a"), "1/a");
        assert_eq!(sparse_cargo_path("ab"), "2/ab");
        assert_eq!(sparse_cargo_path("abc"), "3/a/abc");
        assert_eq!(sparse_cargo_path("serde"), "se/rd/serde");
        assert_eq!(sparse_cargo_path("TOML"), "to/ml/toml");
    }

    #[test]
    fn queue_roundtrip_without_posting() {
        let base = std::env::temp_dir().join(format!("tilefw-actionqueue-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        std::env::set_var("TILE_ACTION_DIR", &base);
        std::env::set_var("TILE_ACTION_NO_POST", "1");

        let (id, post_id) = enqueue("tulip", "analyze", "g.tlp", "paste1", "(nodes 1 2)\n(edge 1 2)\n", "test").unwrap();
        assert!(post_id.is_empty(), "posting disabled in tests");
        let pending = list_requests();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1.id, id);
        assert!(read_result(&id).is_none());

        let (out, rc) = execute_action(&pending[0].1);
        assert_eq!(rc, 0);
        assert!(out.contains("nodes=2"), "{out}");

        let result = Json::obj([
            ("id", Json::str(id.clone())),
            ("status", Json::str("done")),
            ("action_post_id", Json::str("post123".to_string())),
            ("output", Json::str(out)),
        ]);
        save_result(&id, &result).unwrap();
        assert!(read_result(&id).is_some());
        let by_post = find_result_by_post("post123").unwrap();
        assert_eq!(by_post.get("id").and_then(Json::as_str), Some(id.as_str()));
        complete_request(&pending[0].0);
        assert!(list_requests().is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
