//! Pastes as aggregates: many tasks, code and chat references in one paste,
//! enrichment patterns stored and shared as pastes, and a SPARQL virtual
//! query model as the metadata guidance.
//!
//! A paste is the unit of sharing: its body references task ids, code
//! paths, chat/session refs and other pastes. `extract_aggregate` pulls
//! those references out of a body (explicit `key: value` header lines,
//! `[[kind:value]]` wikilinks, known task ids, existing code paths,
//! spool-shaped paste ids). An *enrichment pattern* is itself a paste:
//! a `Pattern:`/`Params:` header plus a template with `{{param}}`
//! placeholders and `{{tasks}}`/`{{code}}`/`{{chat}}`/`{{pastes}}`/
//! `{{title}}`/`{{paste_id}}`/`{{body}}` builtins filled from the source
//! aggregate. Applying a pattern interactively (pattern paste + params)
//! merges source + pattern + canonical sections + a metadata block into
//! a new paste via `zos paste post` — patterns are stored with
//! `write_pattern_paste` and referenced by paste id, so they are shared
//! exactly like any other paste.
//!
//! Metadata guidance is a SPARQL virtual graph (prefixes `p:` paste,
//! `t:` task, `c:` code, `x:` chat, `m:` meta): no triple store is
//! materialized — the queries in `GUIDANCE_QUERIES` describe the graph
//! the aggregates project into, and `metadata_json` emits the block
//! each merged paste carries so the graph can be queried virtually
//! (e.g. through the tile-sparql-gui `/api/sparql` endpoint).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use tile_core::json::Json;

use crate::taskenrich::{TaskInfo, list_tasks};

/// Everything one paste references: tasks, code, chat, other pastes.
#[derive(Debug, Clone, Default)]
pub struct Aggregate {
    pub paste_id: String,
    pub title: String,
    pub keywords: String,
    pub tasks: Vec<String>,
    pub code: Vec<String>,
    pub chat: Vec<String>,
    pub pastes: Vec<String>,
}

impl Aggregate {
    pub fn to_json(&self) -> Json {
        let arr = |v: &Vec<String>| Json::arr(v.iter().map(|s| Json::str(s.clone())).collect());
        Json::obj([
            ("paste_id", Json::str(self.paste_id.clone())),
            ("title", Json::str(self.title.clone())),
            ("keywords", Json::str(self.keywords.clone())),
            ("tasks", arr(&self.tasks)),
            ("code", arr(&self.code)),
            ("chat", arr(&self.chat)),
            ("pastes", arr(&self.pastes)),
        ])
    }
}

/// First `Key: value` line (case-insensitive key) in the first 40 lines.
fn plain_field(body: &str, key: &str) -> String {
    for line in body.lines().take(40) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case(key) {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

fn dedupe_sort(v: &mut Vec<String>) {
    v.sort();
    v.dedup();
}

fn trim_token(t: &str) -> &str {
    let t = t.trim_matches(|c: char| {
        matches!(c, '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | ':' | '*' | '#' | '`' | '|')
    });
    t.trim_end_matches('.')
}

/// Spool paste ids look like `20261206_094155_unttitled_ab12cd`: a long
/// digit run, an underscore, then slug/hash. Loose on purpose — explicit
/// `paste:`/`[[paste:…]]` refs are recorded regardless of shape.
fn paste_shaped(tok: &str) -> bool {
    if tok.len() < 18 || !tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    match tok.split_once('_') {
        Some((digits, _)) => digits.len() >= 8 && digits.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

fn contains_bounded(body: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let mut from = 0;
    while let Some(i) = body[from..].find(needle) {
        let start = from + i;
        let end = start + needle.len();
        let before_ok = body[..start].chars().next_back().map(|c| !word(c)).unwrap_or(true);
        let after_ok = body[end..].chars().next().map(|c| !word(c)).unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

fn has_code_ext(tok: &str) -> bool {
    [".rs", ".py", ".nix", ".toml", ".md", ".sh", ".txt", ".json"]
        .iter()
        .any(|e| tok.ends_with(e))
}

/// Extract every reference a paste body makes. Explicit header lines and
/// wikilinks are recorded as written; bare code paths are recorded only
/// when `exists` accepts them; known task ids match on word boundaries.
pub fn extract_aggregate(
    paste_id: &str,
    body: &str,
    known_tasks: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Aggregate {
    let mut agg = Aggregate { paste_id: paste_id.to_string(), ..Default::default() };
    agg.title = plain_field(body, "Title");
    if agg.title.is_empty() {
        agg.title = body
            .lines()
            .find_map(|l| l.trim().strip_prefix("# "))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| paste_id.to_string());
    }
    agg.keywords = plain_field(body, "Keywords");
    for line in body.lines().take(40) {
        let Some((k, v)) = line.split_once(':') else { continue };
        let vals: Vec<String> = v.split(',').map(|s| trim_token(s.trim()).to_string()).filter(|s| !s.is_empty()).collect();
        match k.trim().to_ascii_lowercase().as_str() {
            "task" | "tasks" => agg.tasks.extend(vals),
            "code" => agg.code.extend(vals),
            "chat" => agg.chat.extend(vals),
            "paste" | "pastes" => agg.pastes.extend(vals),
            _ => {}
        }
    }
    let mut rest = body;
    while let Some(s) = rest.find("[[") {
        let after = &rest[s + 2..];
        let Some(e) = after.find("]]") else { break };
        if let Some((kind, val)) = after[..e].split_once(':') {
            let val = trim_token(val.trim());
            if !val.is_empty() {
                match kind.trim().to_ascii_lowercase().as_str() {
                    "task" | "tasks" => agg.tasks.push(val.to_string()),
                    "code" => agg.code.push(val.to_string()),
                    "chat" => agg.chat.push(val.to_string()),
                    "paste" | "pastes" => agg.pastes.push(val.to_string()),
                    _ => {}
                }
            }
        }
        rest = &after[e + 2..];
    }
    for id in known_tasks {
        if contains_bounded(body, id) {
            agg.tasks.push(id.clone());
        }
    }
    for raw in body.split_whitespace() {
        let tok = trim_token(raw);
        if tok.contains('/') && has_code_ext(tok) && exists(tok) {
            agg.code.push(tok.to_string());
        }
        if tok.contains("pi-session-") && tok.ends_with(".html") {
            agg.chat.push(tok.to_string());
        }
        if paste_shaped(tok) && tok != paste_id {
            agg.pastes.push(tok.to_string());
        }
    }
    dedupe_sort(&mut agg.tasks);
    dedupe_sort(&mut agg.code);
    dedupe_sort(&mut agg.chat);
    dedupe_sort(&mut agg.pastes);
    agg
}

/// Resolve aggregate task ids against the task store.
pub fn resolve_tasks(agg: &Aggregate, tasks_dir: &Path) -> Vec<TaskInfo> {
    list_tasks(tasks_dir, None).into_iter().filter(|t| agg.tasks.contains(&t.id)).collect()
}

/// An enrichment pattern parsed from a paste: declared parameters plus a
/// template with `{{param}}` placeholders and aggregate builtins.
#[derive(Debug, Clone)]
pub struct Pattern {
    pub name: String,
    pub params: Vec<String>,
    pub template: String,
    pub source_paste: String,
}

/// The built-in merge template used when no pattern paste is given.
pub const DEFAULT_PATTERN_TEMPLATE: &str = "# Merged paste {{paste_id}}\n\n{{body}}\n";

pub fn default_pattern() -> Pattern {
    Pattern {
        name: "default-merge".to_string(),
        params: Vec::new(),
        template: DEFAULT_PATTERN_TEMPLATE.to_string(),
        source_paste: String::new(),
    }
}

/// Parse a pattern paste body. Leading `Pattern:` / `Params:` / `Title:`
/// lines form the header; everything after the first blank line (or after
/// the header lines) is the template. Name falls back to Title, then id.
pub fn parse_pattern(paste_id: &str, body: &str) -> Pattern {
    let mut name = String::new();
    let mut title = String::new();
    let mut params: Vec<String> = Vec::new();
    let mut idx = 0usize;
    let lines: Vec<&str> = body.lines().collect();
    while idx < lines.len() {
        let line = lines[idx].trim();
        if line.is_empty() {
            idx += 1;
            break;
        }
        let Some((k, v)) = line.split_once(':') else { break };
        match k.trim().to_ascii_lowercase().as_str() {
            "pattern" => { name = v.trim().to_string(); idx += 1; }
            "params" => {
                params = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                idx += 1;
            }
            "title" => { title = v.trim().to_string(); idx += 1; }
            _ => break,
        }
    }
    if name.is_empty() {
        name = if !title.is_empty() { title } else { paste_id.to_string() };
    }
    Pattern {
        name,
        params,
        template: lines[idx..].join("\n"),
        source_paste: paste_id.to_string(),
    }
}

fn dash_list(v: &[String]) -> String {
    if v.is_empty() {
        return "(none)".to_string();
    }
    v.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n")
}

fn builtin_value(name: &str, agg: &Aggregate, body: &str) -> Option<String> {
    match name {
        "tasks" => Some(dash_list(&agg.tasks)),
        "code" => Some(dash_list(&agg.code)),
        "chat" => Some(dash_list(&agg.chat)),
        "pastes" => Some(dash_list(&agg.pastes)),
        "title" => Some(agg.title.clone()),
        "paste_id" => Some(agg.paste_id.clone()),
        "body" => Some(body.trim_end_matches('\n').to_string()),
        _ => None,
    }
}

/// Apply a pattern to a source paste aggregate. Declared params must be
/// supplied exactly (missing or undeclared is an error — patterns are
/// shareable contracts); builtins win over params; an unknown or
/// unclosed placeholder is an error, never silently left in the output.
pub fn apply_pattern(
    pat: &Pattern,
    agg: &Aggregate,
    body: &str,
    params: &BTreeMap<String, String>,
) -> Result<String, String> {
    let missing: Vec<&str> = pat.params.iter().filter(|p| !params.contains_key(p.as_str())).map(|p| p.as_str()).collect();
    if !missing.is_empty() {
        return Err(format!("missing params: {}", missing.join(", ")));
    }
    let extra: Vec<&String> = params.keys().filter(|k| !pat.params.contains(k)).collect();
    if !extra.is_empty() {
        let names: Vec<&str> = extra.iter().map(|s| s.as_str()).collect();
        return Err(format!("undeclared params: {}", names.join(", ")));
    }
    let mut out = String::new();
    let mut rest = pat.template.as_str();
    while let Some(s) = rest.find("{{") {
        out.push_str(&rest[..s]);
        let after = &rest[s + 2..];
        let Some(e) = after.find("}}") else {
            return Err("unclosed placeholder in pattern".to_string());
        };
        let name = after[..e].trim();
        let val = match builtin_value(name, agg, body) {
            Some(v) => v,
            None => match params.get(name) {
                Some(v) => v.clone(),
                None => return Err(format!("unknown placeholder: {name}")),
            },
        };
        out.push_str(&val);
        rest = &after[e + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Namespaces of the paste virtual graph used as metadata guidance.
pub const GUIDANCE_PREFIXES: &[(&str, &str)] = &[
    ("p", "https://pastebin.local/paste/"),
    ("t", "https://pastebin.local/task/"),
    ("c", "https://pastebin.local/code/"),
    ("x", "https://pastebin.local/chat/"),
    ("m", "https://pastebin.local/meta/"),
];

/// (name, describes, SPARQL) guidance queries over the virtual graph.
/// The graph is never materialized: aggregates project pastes into
/// triples on read, and these queries are the contract that projection
/// must satisfy (run them via the tile-sparql-gui `/api/sparql`).
pub const GUIDANCE_QUERIES: &[(&str, &str, &str)] = &[
    ("tasks_in_paste", "tasks referenced by a paste", "SELECT ?paste ?task WHERE { ?paste a p:Paste ; p:containsTask ?task }"),
    ("code_for_paste", "code paths referenced by a paste", "SELECT ?paste ?code WHERE { ?paste a p:Paste ; p:referencesCode ?code }"),
    ("chat_for_paste", "chat/session references of a paste", "SELECT ?paste ?chat WHERE { ?paste a p:Paste ; p:referencesChat ?chat }"),
    ("pastes_linked", "paste-to-paste references", "SELECT ?paste ?other WHERE { ?paste a p:Paste ; p:referencesPaste ?other }"),
    ("pattern_parameters", "parameters a pattern paste declares", "SELECT ?pattern ?param WHERE { ?pattern a p:Pattern ; p:param ?param }"),
    ("pastes_without_pattern", "pastes with no enrichment pattern applied", "SELECT ?paste WHERE { ?paste a p:Paste . FILTER NOT EXISTS { ?paste m:appliedPattern ?pattern } }"),
];

/// The metadata guidance document: prefixes, predicates, endpoint and
/// the guidance queries. Served by the tasks control plane (`guidance`
/// action) and the zos `paste guidance` verb.
pub fn sparql_guidance() -> Json {
    Json::obj([
        ("model", Json::str("SPARQL virtual graph over pastes: aggregates project p:Paste nodes with p:containsTask / p:referencesCode / p:referencesChat / p:referencesPaste triples on read; nothing is materialized")),
        ("endpoint", Json::str("http://127.0.0.1:8088/api/sparql")),
        ("prefixes", Json::arr(GUIDANCE_PREFIXES.iter().map(|(p, iri)| Json::obj([("prefix", Json::str(p.to_string())), ("iri", Json::str(iri.to_string()))])).collect())),
        ("predicates", Json::arr(["p:containsTask", "p:referencesCode", "p:referencesChat", "p:referencesPaste", "p:param", "m:appliedPattern"].iter().map(|s| Json::str(s.to_string())).collect())),
        ("queries", Json::arr(GUIDANCE_QUERIES.iter().map(|(n, d, q)| Json::obj([("name", Json::str(n.to_string())), ("describes", Json::str(d.to_string())), ("query", Json::str(q.to_string()))])).collect())),
    ])
}

/// The guidance-conformant metadata block embedded in every merged
/// paste: the triples the virtual graph projects for this paste.
pub fn metadata_json(agg: &Aggregate, pattern_name: &str) -> Json {
    let urls = |base: &str, v: &[String]| Json::arr(v.iter().map(|s| Json::str(format!("{base}{s}"))).collect());
    Json::obj([
        ("type", Json::str("p:Paste")),
        ("id", Json::str(format!("https://pastebin.local/paste/{}", agg.paste_id))),
        ("title", Json::str(agg.title.clone())),
        ("namespaces", Json::arr(GUIDANCE_PREFIXES.iter().map(|(p, iri)| Json::str(format!("{p}={iri}"))).collect())),
        ("tasks", urls("https://pastebin.local/task/", &agg.tasks)),
        ("code", urls("https://pastebin.local/code/", &agg.code)),
        ("chat", urls("https://pastebin.local/chat/", &agg.chat)),
        ("pastes", urls("https://pastebin.local/paste/", &agg.pastes)),
        ("appliedPattern", Json::str(pattern_name.to_string())),
    ])
}

/// Options for aggregating or merging one paste.
#[derive(Debug, Clone)]
pub struct MergeOptions {
    pub paste: String,
    pub pattern_paste: Option<String>,
    pub params: BTreeMap<String, String>,
    pub title: Option<String>,
    pub publish: bool,
    pub zos: PathBuf,
    pub spool: Option<PathBuf>,
    pub tasks_dir: PathBuf,
}

impl Default for MergeOptions {
    fn default() -> Self {
        MergeOptions {
            paste: String::new(),
            pattern_paste: None,
            params: BTreeMap::new(),
            title: None,
            publish: false,
            zos: PathBuf::from("zos"),
            spool: None,
            tasks_dir: crate::taskenrich::default_tasks_dir(),
        }
    }
}

/// Load a paste body: spool file first (`ZOS_SPOOL` or an explicit dir),
/// header/footer stripped, then `zos paste get` as fallback.
pub fn load_paste_body(id: &str, spool: Option<&Path>) -> Result<String, String> {
    let from_spool = match spool {
        Some(dir) => [".txt", ""].iter().find_map(|ext| fs::read(dir.join(format!("{id}{ext}"))).ok()),
        None => crate::rebuild::spool_read(id),
    };
    if let Some(bytes) = from_spool {
        return Ok(crate::rebuild::spool_text_body(&bytes));
    }
    match crate::rebuild::paste_get(id) {
        Some(text) => Ok(crate::rebuild::spool_text_body(text.as_bytes())),
        None => Err(format!("paste not found in spool or via zos: {id}")),
    }
}

fn known_task_ids(tasks_dir: &Path) -> Vec<String> {
    list_tasks(tasks_dir, None).iter().map(|t| t.id.clone()).collect()
}

/// Load a paste and return its full aggregate (tasks resolved against
/// the task store when found).
pub fn aggregate_paste(opts: &MergeOptions) -> Result<Json, String> {
    let body = load_paste_body(&opts.paste, opts.spool.as_deref())?;
    let agg = extract_aggregate(&opts.paste, &body, &known_task_ids(&opts.tasks_dir), &|p: &str| Path::new(p).exists());
    let infos: Vec<Json> = resolve_tasks(&agg, &opts.tasks_dir).iter().map(|t| t.to_json()).collect();
    Ok(Json::obj([
        ("tile", Json::str("tasks")),
        ("paste", Json::str(opts.paste.clone())),
        ("aggregate", agg.to_json()),
        ("task_infos", Json::arr(infos)),
    ]))
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    let t = out.trim_matches('_');
    if t.is_empty() { "paste".to_string() } else { t[..t.len().min(48)].to_string() }
}

/// Publish a body file as a paste via `zos paste post`; returns the
/// receipt JSON (`id`/`cid`/`url` when the CLI prints one).
fn paste_post(zos: &Path, title: &str, description: &str, keywords: &str, file: &Path, reply_to: Option<&str>) -> Result<Json, String> {
    let mut cmd = Command::new(zos);
    cmd.arg("paste").arg("post")
        .arg("--title").arg(title)
        .arg("--description").arg(description)
        .arg("--keywords").arg(keywords)
        .arg("--file").arg(file);
    if let Some(rt) = reply_to {
        cmd.arg("--reply-to").arg(rt);
    }
    let output = cmd.stdin(Stdio::null()).output().map_err(|e| format!("run {} paste post: {e}", zos.display()))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("zos paste post failed rc={}: {err}", output.status.code().unwrap_or(-1)));
    }
    Ok(tile_core::json::parse(&String::from_utf8_lossy(&output.stdout)).unwrap_or(Json::Null))
}

/// Merge one paste with an enrichment pattern (a pattern paste id, or
/// the default merge template) and interactive params, producing a new
/// paste body: rendered template + canonical Tasks/Code/Chat/Pastes
/// sections + the SPARQL-guidance metadata block. Previewed unless
/// `publish` is set, in which case it posts via `zos paste post`.
pub fn merge_paste(opts: &MergeOptions) -> Result<Json, String> {
    let body = load_paste_body(&opts.paste, opts.spool.as_deref())?;
    let agg = extract_aggregate(&opts.paste, &body, &known_task_ids(&opts.tasks_dir), &|p: &str| Path::new(p).exists());
    let pat = match &opts.pattern_paste {
        Some(pid) => parse_pattern(pid, &load_paste_body(pid, opts.spool.as_deref())?),
        None => default_pattern(),
    };
    let mut merged = apply_pattern(&pat, &agg, &body, &opts.params)?;
    let section = |name: &str, v: &[String]| format!("\n\n## {name}\n\n{}\n", dash_list(v));
    merged.push_str(&section("Linked tasks", &agg.tasks));
    merged.push_str(&section("Code", &agg.code));
    merged.push_str(&section("Chat references", &agg.chat));
    merged.push_str(&section("Linked pastes", &agg.pastes));
    merged.push_str("\n\n## Metadata\n\n```json\n");
    merged.push_str(&metadata_json(&agg, &pat.name).dump());
    merged.push_str("\n```\n");
    let docs_dir = opts.tasks_dir.join(".documents");
    fs::create_dir_all(&docs_dir).map_err(|e| format!("create {}: {e}", docs_dir.display()))?;
    let body_file = docs_dir.join(format!("paste-{}.md", slugify(&agg.paste_id)));
    fs::write(&body_file, &merged).map_err(|e| format!("write {}: {e}", body_file.display()))?;
    let pattern_paste = if pat.source_paste.is_empty() { Json::Null } else { Json::str(pat.source_paste.clone()) };
    let total = merged.chars().count();
    let preview: String = merged.chars().skip(total.saturating_sub(800)).collect();
    let mut out = Json::obj([
        ("tile", Json::str("tasks")),
        ("paste", Json::str(agg.paste_id.clone())),
        ("pattern", Json::str(pat.name.clone())),
        ("pattern_paste", pattern_paste),
        ("merged", Json::Bool(false)),
        ("body_file", Json::str(body_file.display().to_string())),
        ("counts", Json::obj([
            ("tasks", Json::Num(agg.tasks.len() as f64)),
            ("code", Json::Num(agg.code.len() as f64)),
            ("chat", Json::Num(agg.chat.len() as f64)),
            ("pastes", Json::Num(agg.pastes.len() as f64)),
        ])),
        ("preview", Json::str(preview)),
    ]);
    if !opts.publish {
        return Ok(out);
    }
    let title = opts.title.clone().unwrap_or_else(|| format!("Merged paste {} ({})", agg.paste_id, pat.name));
    let desc = format!("Paste {} merged with pattern {}", agg.paste_id, pat.name);
    let receipt = paste_post(&opts.zos, &title, &desc, "zos,pastes,enrichment", &body_file, None)?;
    if let (Json::Obj(dst), Json::Obj(src)) = (&mut out, &receipt) {
        for (k, v) in src.clone() {
            dst.insert(k, v);
        }
    }
    if let Json::Obj(map) = &mut out {
        map.insert("merged".to_string(), Json::Bool(true));
    }
    Ok(out)
}

/// Store a pattern as a paste in the spool and return its new paste id.
/// The stored body is a normal paste (spool header + `Pattern:`/`Params:`
/// header + template), so patterns are loaded and shared exactly like
/// any other paste.
pub fn write_pattern_paste(name: &str, params: &[String], template: &str, spool: &Path) -> Result<String, String> {
    fs::create_dir_all(spool).map_err(|e| format!("create {}: {e}", spool.display()))?;
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let hash = crate::rebuild::sha256_hex(template.as_bytes());
    let id = format!("{secs}_pattern_{}_{}", slugify(name), &hash[..8]);
    let text = format!("--- {id} ---\nTitle: Pattern: {name}\nKeywords: pattern,zos,enrichment\n\nPattern: {name}\nParams: {}\n\n{template}\n", params.join(", "));
    let path = spool.join(format!("{id}.txt"));
    fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "Title: Demo paste\nKeywords: demo\nTasks: 2026-01-01-alpha\nSee [[task:2026-01-02-beta]] and [[code:crates/x.rs]] and [[paste:20260101_120000_other_paste]] and [[chat:pi-session-2026-01-01-x.html]]\nBare code crates/missing.rs here, session file pi-session-2026-01-02-y.html mentioned.\n";

    fn fixture_agg() -> Aggregate {
        extract_aggregate("src1", BODY, &["2026-01-01-alpha".to_string(), "2026-01-02-beta".to_string()], &|p: &str| p == "crates/x.rs")
    }

    #[test]
    fn extract_finds_all_ref_kinds() {
        let agg = fixture_agg();
        assert_eq!(agg.title, "Demo paste");
        assert!(agg.tasks.contains(&"2026-01-01-alpha".to_string()), "{:?}", agg.tasks);
        assert!(agg.tasks.contains(&"2026-01-02-beta".to_string()), "{:?}", agg.tasks);
        assert!(agg.code.contains(&"crates/x.rs".to_string()), "{:?}", agg.code);
        assert!(!agg.code.iter().any(|c| c.contains("missing")), "{:?}", agg.code);
        assert!(agg.chat.contains(&"pi-session-2026-01-01-x.html".to_string()), "{:?}", agg.chat);
        assert!(agg.chat.contains(&"pi-session-2026-01-02-y.html".to_string()), "{:?}", agg.chat);
        assert!(agg.pastes.contains(&"20260101_120000_other_paste".to_string()), "{:?}", agg.pastes);
    }

    #[test]
    fn pattern_apply_and_param_strictness() {
        let pat = parse_pattern("pat1", "Pattern: greet\nParams: who, punct\n\nHello {{who}}{{punct}}\nTasks:\n{{tasks}}");
        assert_eq!(pat.name, "greet");
        assert_eq!(pat.params, vec!["who".to_string(), "punct".to_string()]);
        let agg = fixture_agg();
        let mut params = BTreeMap::new();
        params.insert("who".to_string(), "world".to_string());
        let err = apply_pattern(&pat, &agg, BODY, &params).unwrap_err();
        assert!(err.contains("missing params"), "{err}");
        params.insert("punct".to_string(), "!".to_string());
        params.insert("extra".to_string(), "x".to_string());
        let err = apply_pattern(&pat, &agg, BODY, &params).unwrap_err();
        assert!(err.contains("undeclared params"), "{err}");
        params.remove("extra");
        let out = apply_pattern(&pat, &agg, BODY, &params).unwrap();
        assert!(out.contains("Hello world!"), "{out}");
        assert!(out.contains("- 2026-01-01-alpha"), "{out}");
        let bad = parse_pattern("bad1", "Pattern: bad\n\n{{nope}}");
        let err = apply_pattern(&bad, &agg, BODY, &BTreeMap::new()).unwrap_err();
        assert!(err.contains("unknown placeholder"), "{err}");
    }

    #[test]
    fn guidance_and_metadata_shape() {
        let g = sparql_guidance().dump();
        assert!(g.contains("p:containsTask"), "{g}");
        assert!(g.contains("SELECT ?paste ?task"), "{g}");
        assert!(g.contains("pattern_parameters"), "{g}");
        let m = metadata_json(&fixture_agg(), "greet").dump();
        assert!(m.contains("\"appliedPattern\":\"greet\""), "{m}");
        assert!(m.contains("https://pastebin.local/task/2026-01-01-alpha"), "{m}");
    }

    #[test]
    fn write_pattern_and_merge_roundtrip() {
        let base = std::env::temp_dir().join(format!("pasteagg-test-{}", std::process::id()));
        let spool = base.join("spool");
        let tasks = base.join("tasks");
        let taskdir = tasks.join("2026-01-01-alpha");
        fs::create_dir_all(&taskdir).unwrap();
        fs::write(taskdir.join("SYSTEM.md"), "**Priority:** P1\n**Area:** demo\n").unwrap();
        let pat_id = write_pattern_paste("demo", &["who".to_string()], "Hi {{who}}\n{{body}}", &spool).unwrap();
        let loaded = load_paste_body(&pat_id, Some(&spool)).unwrap();
        let pat = parse_pattern(&pat_id, &loaded);
        assert_eq!(pat.name, "demo");
        assert_eq!(pat.params, vec!["who".to_string()]);
        fs::write(spool.join("srcpaste.txt"), "--- srcpaste ---\nTitle: Src\n\nBody linking [[task:2026-01-01-alpha]]\n").unwrap();
        let mut opts = MergeOptions::default();
        opts.paste = "srcpaste".to_string();
        opts.pattern_paste = Some(pat_id);
        opts.params.insert("who".to_string(), "world".to_string());
        opts.spool = Some(spool.clone());
        opts.tasks_dir = tasks.clone();
        let out = merge_paste(&opts).unwrap().dump();
        assert!(out.contains("\"merged\":false"), "{out}");
        assert!(out.contains("2026-01-01-alpha"), "{out}");
        let merged = fs::read_to_string(tasks.join(".documents").join("paste-srcpaste.md")).unwrap();
        assert!(merged.contains("Hi world"), "{merged}");
        assert!(merged.contains("## Linked tasks"), "{merged}");
        assert!(merged.contains("## Metadata"), "{merged}");
        let _ = fs::remove_dir_all(&base);
    }
}
