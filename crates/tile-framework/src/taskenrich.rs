//! Flexible task enrichment over the external `task-enricher` binary.
//!
//! The binary enriches a task directory (SYSTEM.md in, ENRICHMENT.md out)
//! from many sources, and already exposes fine control: `--focus` picks
//! sources (non-focused phases are neither run nor emitted), `--dir`
//! picks one task, and `--config`/`--shmem-client`/`--planner-cmd`/
//! `--rag-cmd` override its backends. This module wraps that surface so
//! the same control is available from the zos plugin verbs (`enrich`,
//! `document`) and from the control-plane tile (`tasks`), for individual
//! tasks and for posts: a post id resolves to (or creates) a task dir
//! seeded from the post body, then enriches like any other task.
//!
//! [`document_task`] is the inverse direction: a task directory becomes
//! a post (SYSTEM.md plus enrichment summary), previewed by default and
//! published only on request.
//!
//! Configuration is the environment: `ZOS_TASKS_DIR` (default
//! `~/dotagents/tasks`), `TASK_ENRICHER_BIN` (default `task-enricher`
//! on PATH).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tile_core::json::Json;

/// Every enrichment source the binary's `--focus` accepts, in its order.
pub const PHASES: [&str; 13] = [
    "agent-logs", "git", "local", "shmem", "planner", "rag", "timeline", "oeis",
    "wikipedia", "osm", "wikidata", "crossref", "tools",
];

/// The tasks directory: `ZOS_TASKS_DIR`, else `~/dotagents/tasks`.
pub fn default_tasks_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ZOS_TASKS_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    home_dir().join("dotagents").join("tasks")
}

pub fn home_dir() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."))
}

/// The enricher binary: `TASK_ENRICHER_BIN`, else `task-enricher` on PATH.
pub fn default_enricher() -> PathBuf {
    std::env::var("TASK_ENRICHER_BIN")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("task-enricher"))
}

/// Task and post ids become path segments, so they are validated hard:
/// alphanumerics, dash, underscore and dot only, never a bare dot segment.
pub fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Validate phase names against [`PHASES`], preserving order, de-duplicated.
pub fn validate_phases(names: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let name = name.trim().to_lowercase();
        if name.is_empty() {
            continue;
        }
        if !PHASES.contains(&name.as_str()) {
            return Err(format!(
                "unknown enrich phase: {name} (known: {})",
                PHASES.join(", ")
            ));
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

/// Resolve the effective focus list from an `--only` and a `--skip` set.
pub fn resolve_focus(only: &[String], skip: &[String]) -> Result<Vec<String>, String> {
    let only = validate_phases(only)?;
    let skip = validate_phases(skip)?;
    if !only.is_empty() {
        return Ok(only.iter().filter(|p| !skip.contains(p)).cloned().collect());
    }
    Ok(PHASES
        .iter()
        .map(|p| p.to_string())
        .filter(|p| !skip.contains(p))
        .collect())
}

/// One task directory's listing row.
#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: String,
    pub dir: PathBuf,
    pub priority: String,
    pub area: String,
    pub enriched: bool,
    pub has_system: bool,
}

impl TaskInfo {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("id", Json::str(self.id.clone())),
            ("dir", Json::str(self.dir.display().to_string())),
            ("priority", Json::str(self.priority.clone())),
            ("area", Json::str(self.area.clone())),
            ("enriched", Json::Bool(self.enriched)),
            ("has_system", Json::Bool(self.has_system)),
        ])
    }
}

fn header_field(system_md: &str, key: &str) -> String {
    for line in system_md.lines() {
        if let Some(start) = line.find("**") {
            let rest = &line[start + 2..];
            if let Some((k, v)) = rest.split_once(":**") {
                if k.trim() == key {
                    return v.trim().to_string();
                }
            }
        }
    }
    String::new()
}

/// List task directories under `tasks_dir` (sorted by id). When `only` is
/// given, only that task id is listed.
pub fn list_tasks(tasks_dir: &Path, only: Option<&str>) -> Vec<TaskInfo> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(tasks_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if let Some(want) = only {
            if id != want {
                continue;
            }
        }
        let system = dir.join("SYSTEM.md");
        let text = fs::read_to_string(&system).unwrap_or_default();
        out.push(TaskInfo {
            priority: header_field(&text, "Priority"),
            area: header_field(&text, "Area"),
            has_system: system.exists(),
            enriched: dir.join("ENRICHMENT.md").exists(),
            id,
            dir,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Options for one enrichment run.
#[derive(Debug, Clone)]
pub struct EnrichOptions {
    pub tasks_dir: PathBuf,
    pub task: Option<String>,
    pub post: Option<String>,
    pub dir: Option<PathBuf>,
    pub focus: Vec<String>,
    pub dry_run: bool,
    pub config: Option<PathBuf>,
    pub enricher: PathBuf,
    pub timeout_secs: u64,
}

impl Default for EnrichOptions {
    fn default() -> Self {
        EnrichOptions {
            tasks_dir: default_tasks_dir(),
            task: None,
            post: None,
            dir: None,
            focus: PHASES.iter().map(|p| p.to_string()).collect(),
            dry_run: false,
            config: None,
            enricher: default_enricher(),
            timeout_secs: 900,
        }
    }
}

/// Seed a task dir from a post body. Pure file writing, so tests and the
/// tile can seed without shelling out. Idempotent: an existing SYSTEM.md
/// is never overwritten.
pub fn create_post_task(tasks_dir: &Path, post_id: &str, body: &str) -> Result<PathBuf, String> {
    if !safe_id(post_id) {
        return Err(format!("unsafe post id: {post_id}"));
    }
    let dir = tasks_dir.join(format!("post-{post_id}"));
    let system = dir.join("SYSTEM.md");
    if system.exists() {
        return Ok(dir);
    }
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let text = format!(
        "# Task\n\n- **Name:** post-{post_id}\n- **Priority:** P2\n- **Area:** from-post\n- **Depends on:** \n- **Status:** Spawned from post {post_id}\n\n# Role\n\nAgent executor\n\n# Post {post_id}\n\n{body}\n"
    );
    fs::write(&system, text).map_err(|e| format!("write {}: {e}", system.display()))?;
    Ok(dir)
}

fn post_task_dir(tasks_dir: &Path, post_id: &str) -> Result<PathBuf, String> {
    if !safe_id(post_id) {
        return Err(format!("unsafe post id: {post_id}"));
    }
    let dir = tasks_dir.join(format!("post-{post_id}"));
    if dir.join("SYSTEM.md").exists() {
        return Ok(dir);
    }
    let body = crate::rebuild::paste_get(post_id)
        .ok_or_else(|| format!("no such post (zos paste get failed): {post_id}"))?;
    create_post_task(tasks_dir, post_id, &body)
}

/// Resolve which directory an enrichment targets: an explicit `--dir`,
/// a task id under the tasks dir, a post id (seeded if needed), or the
/// whole tasks dir when nothing is named.
pub fn resolve_enrich_dir(opts: &EnrichOptions) -> Result<PathBuf, String> {
    if let Some(dir) = &opts.dir {
        if dir.is_dir() {
            return Ok(dir.clone());
        }
        return Err(format!("task dir does not exist: {}", dir.display()));
    }
    if let Some(task) = &opts.task {
        if !safe_id(task) {
            return Err(format!("unsafe task id: {task}"));
        }
        let dir = opts.tasks_dir.join(task);
        if dir.is_dir() {
            return Ok(dir);
        }
        return Err(format!("no such task: {task} (looked in {})", opts.tasks_dir.display()));
    }
    if let Some(post) = &opts.post {
        return post_task_dir(&opts.tasks_dir, post);
    }
    Ok(opts.tasks_dir.clone())
}

fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let start = text.len() - max;
    let mut at = start;
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    text[at..].to_string()
}

/// Run one enrichment through the binary and report what happened.
///
/// The binary does the work (`enrich --dir … --focus …`); this wrapper
/// adds child timeout handling the binary does not expose, and returns a
/// JSON receipt the verbs and the tile can both render.
pub fn run_enrich(opts: &EnrichOptions) -> Result<Json, String> {
    let focus = validate_phases(&opts.focus)?;
    let target = resolve_enrich_dir(opts)?;
    let specific = opts.dir.is_some() || opts.task.is_some() || opts.post.is_some();

    let mut cmd = Command::new(&opts.enricher);
    cmd.arg("enrich");
    cmd.arg("--tasks-dir").arg(&opts.tasks_dir);
    if specific {
        cmd.arg("--dir").arg(&target);
    }
    if !focus.is_empty() && focus.len() < PHASES.len() {
        cmd.arg("--focus").arg(focus.join(","));
    }
    if opts.dry_run {
        cmd.arg("--dry-run");
    }
    if let Some(config) = &opts.config {
        cmd.arg("--config").arg(config);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    crate::debug_log!(
        "run_enrich: target={} focus={} dry_run={} enricher={}",
        target.display(),
        focus.join(","),
        opts.dry_run,
        opts.enricher.display()
    );

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("spawn {}: {e}", opts.enricher.display()))?;
    let started = Instant::now();
    let timeout = Duration::from_secs(opts.timeout_secs.max(1));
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
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(format!("wait for enricher: {e}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("collect enricher output: {e}"))?;
    let rc = if timed_out {
        -1
    } else {
        output.status.code().unwrap_or(-1)
    };
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    let enriched = specific && target.join("ENRICHMENT.md").exists();

    Ok(Json::obj([
        ("tile", Json::str("tasks")),
        ("task", Json::str(
            target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "all".to_string()),
        )),
        ("dir", Json::str(target.display().to_string())),
        ("phases", Json::arr(focus.iter().map(|p| Json::str(p.clone())).collect())),
        ("dry_run", Json::Bool(opts.dry_run)),
        ("rc", Json::Num(rc as f64)),
        ("timed_out", Json::Bool(timed_out)),
        ("enriched", Json::Bool(enriched)),
        ("stdout_tail", Json::str(tail(&stdout, 2000))),
        ("stderr_tail", Json::str(tail(&stderr, 1000))),
    ]))
}

/// Options for publishing one task as a post.
#[derive(Debug, Clone)]
pub struct DocumentOptions {
    pub tasks_dir: PathBuf,
    pub task: Option<String>,
    pub dir: Option<PathBuf>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub keywords: Option<String>,
    pub reply_to: Option<String>,
    /// Paste to aggregate into the webpage (tasks/code/chat refs).
    pub paste: Option<String>,
    /// Pattern paste id applied when merging into the pastebin.
    pub pattern: Option<String>,
    pub publish: bool,
    pub zos: PathBuf,
}

impl Default for DocumentOptions {
    fn default() -> Self {
        DocumentOptions {
            tasks_dir: default_tasks_dir(),
            task: None,
            dir: None,
            title: None,
            description: None,
            keywords: None,
            reply_to: None,
            paste: None,
            pattern: None,
            publish: false,
            zos: PathBuf::from("zos"),
        }
    }
}

fn humanize(id: &str) -> String {
    let bytes = id.as_bytes();
    let dated = bytes.len() > 11
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
        && bytes[10] == b'-';
    let rest = if dated { &id[11..] } else { id };
    let words: String = rest.chars().map(|c| if c == '-' || c == '_' { ' ' } else { c }).collect();
    words.trim().to_string()
}

fn resolve_document_dir(opts: &DocumentOptions) -> Result<PathBuf, String> {
    if let Some(dir) = &opts.dir {
        if dir.is_dir() {
            return Ok(dir.clone());
        }
        return Err(format!("task dir does not exist: {}", dir.display()));
    }
    if let Some(task) = &opts.task {
        if !safe_id(task) {
            return Err(format!("unsafe task id: {task}"));
        }
        let dir = opts.tasks_dir.join(task);
        if dir.is_dir() {
            return Ok(dir);
        }
        return Err(format!("no such task: {task} (looked in {})", opts.tasks_dir.display()));
    }
    Err("document needs --task or --dir".to_string())
}

/// Publish one task directory as a post: SYSTEM.md becomes the body, with
/// the enrichment summary appended when present. Previewed unless
/// `publish` is set; publishing shells out to `zos paste post` and
/// parses the returned id/cid/url receipt.
pub fn document_task(opts: &DocumentOptions) -> Result<Json, String> {
    let dir = resolve_document_dir(opts)?;
    let id = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "task".to_string());
    let system_path = dir.join("SYSTEM.md");
    let system = fs::read_to_string(&system_path)
        .map_err(|e| format!("read {}: {e}", system_path.display()))?;
    let enriched = dir.join("ENRICHMENT.md").exists();
    let mut body = system;
    if enriched {
        if let Ok(enrichment) = fs::read_to_string(dir.join("ENRICHMENT.md")) {
            body.push_str("\n\n# Enrichment\n\n");
            body.push_str(&tail(&enrichment, 8000));
            body.push('\n');
        }
    }
    if let Some(paste_id) = &opts.paste {
        let mut mopts = crate::pasteagg::MergeOptions::default();
        mopts.paste = paste_id.clone();
        mopts.tasks_dir = opts.tasks_dir.clone();
        match crate::pasteagg::aggregate_paste(&mopts) {
            Ok(agg_json) => {
                let agg = agg_json.get("aggregate").cloned().unwrap_or(Json::Null);
                body.push_str("\n\n# Linked paste\n\n");
                body.push_str(&format!("Source paste: `{paste_id}`"));
                if let Some(pat) = &opts.pattern {
                    body.push_str(&format!(" (pattern: `{pat}`)"));
                }
                body.push_str("\n");
                for key in ["tasks", "code", "chat", "pastes"] {
                    if let Some(Json::Arr(items)) = agg.get(key) {
                        body.push_str(&format!("\n## {key}\n\n"));
                        if items.is_empty() {
                            body.push_str("- (none)\n");
                        }
                        for it in items {
                            if let Some(s) = it.as_str() {
                                body.push_str(&format!("- {s}\n"));
                            }
                        }
                    }
                }
            }
            Err(e) => {
                body.push_str(&format!("\n\n# Linked paste\n\nSource paste `{paste_id}` could not be aggregated: {e}\n"));
            }
        }
    }
    let title = opts
        .title
        .clone()
        .unwrap_or_else(|| format!("Task: {}", humanize(&id)));
    let description = opts
        .description
        .clone()
        .unwrap_or_else(|| format!("Task {id} (enriched: {enriched}) documented from the task store"));
    let keywords = opts.keywords.clone().unwrap_or_else(|| "zos,tasks,enrichment".to_string());

    let docs_dir = opts.tasks_dir.join(".documents");
    fs::create_dir_all(&docs_dir).map_err(|e| format!("create {}: {e}", docs_dir.display()))?;
    let body_file = docs_dir.join(format!("{id}.md"));
    fs::write(&body_file, &body).map_err(|e| format!("write {}: {e}", body_file.display()))?;

    let would_post = Json::obj([
        ("title", Json::str(title.clone())),
        ("description", Json::str(description.clone())),
        ("keywords", Json::str(keywords.clone())),
        ("reply_to", Json::str(opts.reply_to.clone().unwrap_or_default())),
        ("body_len", Json::Num(body.len() as f64)),
        ("body_file", Json::str(body_file.display().to_string())),
    ]);
    if !opts.publish {
        return Ok(Json::obj([
            ("tile", Json::str("tasks")),
            ("documented", Json::Bool(false)),
            ("task", Json::str(id)),
            ("would_post", would_post),
            ("preview", Json::str(tail(&body, 800))),
        ]));
    }

    let mut cmd = Command::new(&opts.zos);
    cmd.arg("paste").arg("post")
        .arg("--title").arg(&title)
        .arg("--description").arg(&description)
        .arg("--keywords").arg(&keywords)
        .arg("--file").arg(&body_file);
    if let Some(reply_to) = &opts.reply_to {
        cmd.arg("--reply-to").arg(reply_to);
    }
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("run {} paste post: {e}", opts.zos.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(format!(
            "zos paste post failed rc={}: {}",
            output.status.code().unwrap_or(-1),
            tail(&stderr, 500)
        ));
    }
    let receipt = tile_core::json::parse(&stdout).unwrap_or(Json::Null);
    Ok(Json::obj([
        ("tile", Json::str("tasks")),
        ("documented", Json::Bool(true)),
        ("task", Json::str(id)),
        ("post_id", receipt.get("id").cloned().unwrap_or(Json::Null)),
        ("cid", receipt.get("cid").cloned().unwrap_or(Json::Null)),
        ("url", receipt.get("url").cloned().unwrap_or(Json::Null)),
        ("would_post", would_post),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_validate_and_resolve() {
        assert_eq!(validate_phases(&["Git".to_string(), "git".to_string()]).unwrap(), vec!["git".to_string()]);
        assert!(validate_phases(&["nope".to_string()]).is_err());
        let skips = resolve_focus(&[], &["rag".to_string()]).unwrap();
        assert_eq!(skips.len(), PHASES.len() - 1);
        assert!(!skips.contains(&"rag".to_string()));
        let only = resolve_focus(&["git".to_string(), "local".to_string()], &["local".to_string()]).unwrap();
        assert_eq!(only, vec!["git".to_string()]);
    }

    #[test]
    fn ids_are_validated() {
        assert!(safe_id("2026-12-13-rebuild-x-from-posts"));
        assert!(safe_id("20261211_182846_some_post_abcd"));
        assert!(!safe_id("../etc"));
        assert!(!safe_id("a/b"));
        assert!(!safe_id(""));
        assert!(!safe_id(".."));
    }

    #[test]
    fn post_task_seeds_system_md_once() {
        let base = std::env::temp_dir().join(format!("tilefw-taskenrich-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = create_post_task(&base, "20261211_120000_a_post_xyz", "hello body").unwrap();
        let text = fs::read_to_string(dir.join("SYSTEM.md")).unwrap();
        assert!(text.contains("post-20261211_120000_a_post_xyz"));
        assert!(text.contains("hello body"));
        // second seed is a no-op and never overwrites
        fs::write(dir.join("SYSTEM.md"), "changed").unwrap();
        create_post_task(&base, "20261211_120000_a_post_xyz", "other").unwrap();
        assert_eq!(fs::read_to_string(dir.join("SYSTEM.md")).unwrap(), "changed");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn list_tasks_reads_headers() {
        let base = std::env::temp_dir().join(format!("tilefw-taskenrich-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("2026-01-01-alpha");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SYSTEM.md"), "# Task\n\n- **Priority:** P1\n- **Area:** zos, plugins\n").unwrap();
        fs::write(dir.join("ENRICHMENT.md"), "x").unwrap();
        let tasks = list_tasks(&base, None);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].priority, "P1");
        assert_eq!(tasks[0].area, "zos, plugins");
        assert!(tasks[0].enriched);
        let filtered = list_tasks(&base, Some("nope"));
        assert!(filtered.is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
