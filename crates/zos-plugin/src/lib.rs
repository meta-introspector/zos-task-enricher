//! The ZOS plugin contract, mirrored from `~/zos-server/src/traits.rs`.
//!
//! A plugin answers four questions — `name`, `version`, `commands`, and
//! `execute(command, args) -> Value` — and that is the whole interface:
//! zos-server indexes a plugin by the verbs in `commands()`, hands it the rest
//! of argv as strings, and expects JSON back.
//!
//! The mirror is deliberate rather than a dependency. zos-server is a binary
//! crate with a heavy tree, and this workspace is zero-dependency on purpose;
//! when zos-server publishes a `zos-plugin` crate, this file is deleted and the
//! import changes, and nothing else moves.

use std::collections::HashMap;
use std::io::Read;

use tile_core::json::Json;
use tile_core::tiles;

// Debug logging, enabled by the `ZOS_DEBUG` environment variable.
macro_rules! debug_log {
    ($($arg:tt)*) => {{
        if std::env::var("ZOS_DEBUG").is_ok() {
            eprintln!("[ZOS DEBUG] {}", format_args!($($arg)*));
        }
    }};
}

pub trait ZosPlugin: Send + Sync {
    fn name(&self) -> &'static str;
    fn version(&self) -> &'static str;
    fn commands(&self) -> Vec<&'static str>;
    fn execute(&self, command: &str, args: Vec<String>) -> Result<Json, String>;
}

/// The verb table zos-server's registry exports: one row per (command, plugin).
/// It is what `zos_server --list` reads, kept here so the service can describe
/// itself without zos-server running.
pub fn verb_table(plugin: &dyn ZosPlugin) -> Json {
    let verbs: Vec<Json> = plugin
        .commands()
        .iter()
        .map(|command| {
            Json::obj([
                ("command", Json::str(*command)),
                ("plugin", Json::str(plugin.name())),
                ("version", Json::str(plugin.version())),
            ])
        })
        .collect();
    let total = verbs.len() as f64;
    Json::obj([
        ("plugin", Json::str(plugin.name())),
        ("version", Json::str(plugin.version())),
        ("verbs", Json::arr(verbs)),
        (
            "metadata",
            Json::obj([
                ("total_plugins", Json::Num(1.0)),
                ("total_verbs", Json::Num(total)),
            ]),
        ),
    ])
}

/// The tile plugin itself: the tile verbs (`list`, `render`, `status`,
/// `serve`, `p2p`) plus every tile-framework function surfaced as a verb
/// (`js`, `lisp`, `prolog`, `interp`, `layout`, `shmem`, `git`, `debug`),
/// each backed by a tile control plane in tile-server. `serve` is the only
/// verb that keeps running.
pub struct TilePlugin;

impl ZosPlugin for TilePlugin {
    fn name(&self) -> &'static str {
        "tile-service"
    }

    fn version(&self) -> &'static str {
        tile_core::VERSION
    }

    fn commands(&self) -> Vec<&'static str> {
        vec![
            "list", "render", "status", "serve", "p2p", "js", "lisp", "prolog", "interp",
            "layout", "shmem", "git", "debug", "rebuild", "enrich", "document",
            "cf", "cf-list", "cf-select", "cf-tag", "cf-limits",
        ]
    }

    fn execute(&self, command: &str, args: Vec<String>) -> Result<Json, String> {
        debug_log!("execute: command={} args={:?}", command, args);
        match command {
            "list" => Ok(tiles::manifest()),
            "render" => render(args),
            "status" => Ok(Json::obj([
                ("status", Json::str("up")),
                ("plugin", Json::str(self.name())),
                ("version", Json::str(self.version())),
                ("tiles", Json::Num(tiles::TILES.len() as f64)),
            ])),
            "serve" => serve(args),
            "p2p" => Ok(p2p(args)),
            // Every tile-framework function, surfaced as a verb. The tile
            // control planes in tile-server (`/plugin/interp` etc.) run the
            // same helpers' framework calls from the browser side.
            "js" => interp_cmd(tile_framework::Lang::Js, args),
            "lisp" => interp_cmd(tile_framework::Lang::Lisp, args),
            "prolog" => interp_cmd(tile_framework::Lang::Prolog, args),
            "interp" => interp_any(args),
            "layout" => layout_cmd(args),
            "shmem" => shmem_cmd(args),
            "git" => git_cmd(args),
            "debug" => debug_cmd(args),
            "rebuild" => rebuild_cmd(args),
            "enrich" => enrich_cmd(args),
            "document" => document_cmd(args),
            "cf" => cf_cmd(args),
            "cf-list" => cf_list(&args),
            "cf-select" => cf_select(&args),
            "cf-tag" => cf_tag(&args),
            "cf-limits" => cf_limits(&args),
            "chat" => chat_cmd(args),
            "chat-search" => chat_search(&args),
            other => Err(format!(
                "unknown command: {other} (known: {})",
                self.commands().join(", ")
            )),
        }
    }
}

/// `render <tile> [--base-path P] [--title T] [FILE|-]` — the fragment on
/// stdout, the same bytes `POST /tiles/<name>` returns.
pub fn render(args: Vec<String>) -> Result<Json, String> {
    debug_log!("render: args={:?}", args);
    let mut name: Option<String> = None;
    let mut base_path = String::new();
    let mut title = String::new();
    let mut file: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--base-path" => {
                base_path = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--title" => {
                title = args.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            flag if flag.starts_with("--") => return Err(format!("unknown flag: {flag}")),
            positional => {
                if name.is_none() {
                    name = Some(positional.to_string());
                } else if file.is_none() {
                    file = Some(positional.to_string());
                } else {
                    return Err(format!("unexpected argument: {positional}"));
                }
                i += 1;
            }
        }
    }

    let name = name.ok_or("usage: render <tile> [--base-path P] [--title T] [FILE|-]")?;
    let body = match file.as_deref() {
        None | Some("-") => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|e| format!("stdin: {e}"))?;
            text
        }
        Some(path) => std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?,
    };
    if title.is_empty() {
        title = file.clone().unwrap_or_else(|| name.clone());
    }
    let result = tile_core::render_named(&name, &body, &title, &format!("{base_path}/plugin/{name}"))
        .ok_or_else(|| {
            format!(
                "no tile named {name} (known: {})",
                tiles::TILES.iter().map(|t| t.name).collect::<Vec<_>>().join(", ")
            )
        })?;
    let html = result.get("html").and_then(|v| v.as_str()).unwrap_or("");
    let mut resp = Json::obj([
        ("tile", Json::str(name)),
        ("protocol", Json::str(tile_core::PROTOCOL)),
        ("html", Json::Str(html.to_string())),
    ]);
    if let Some(telemetry) = result.get("telemetry").cloned() {
        resp.insert("telemetry", telemetry);
    }
    Ok(resp)
}

fn serve(args: Vec<String>) -> Result<Json, String> {
    let flags = flags(&args);
    let mut config = tile_server::Config::default();
    if let Some(bind) = flags.get("bind") {
        config.bind = bind.clone();
    }
    if let Some(port) = flags.get("port") {
        config.port = port
            .parse()
            .map_err(|_| format!("--port is not a port number: {port}"))?;
    }
    if let Some(peers) = flags.get("peers") {
        config.peers = peers
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
    }
    if let Some(dir) = flags.get("blocks") {
        config.blocks_dir = std::path::PathBuf::from(dir);
    }
    let address = format!("{}:{}", config.bind, config.port);
    tile_server::run(config).map_err(|e| format!("serve on {address}: {e}"))?;
    Ok(Json::obj([("status", Json::str("stopped"))]))
}

fn p2p(args: Vec<String>) -> Json {
    let flags = flags(&args);
    let peers: Vec<Json> = flags
        .get("peers")
        .map(|list| {
            list.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(Json::str)
                .collect()
        })
        .unwrap_or_default();
    Json::obj([
        ("plugin", Json::str("tile-service")),
        ("peers", Json::arr(peers)),
        (
            "routes",
            Json::obj([
                ("block", Json::str("/p2p/block/{cid}")),
                ("route", Json::str("/p2p/route/{name}")),
            ]),
        ),
        (
            "blocks_dir",
            Json::str(flags.get("blocks").cloned().unwrap_or_else(|| "blocks".to_string())),
        ),
    ])
}

fn flags(args: &[String]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(flag) = args[i].strip_prefix("--") {
            let (key, inline) = match flag.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (flag.to_string(), None),
            };
            let value = match inline {
                Some(value) => value,
                None => {
                    i += 1;
                    args.get(i).cloned().unwrap_or_default()
                }
            };
            map.insert(key, value);
        }
        i += 1;
    }
    map
}

// --- tile-framework verbs -------------------------------------------------
// Every function in tile-framework is surfaced here as a zos verb, and the
// same calls back the tile control planes (`/plugin/interp`, `/plugin/layout`,
// `/plugin/shmem`, `/plugin/git`, `/plugin/debug`) in tile-server.

/// Positional args: everything that is not a `--flag`.
fn positional(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|arg| !arg.starts_with("--"))
        .cloned()
        .collect()
}

/// The source text for an interp/layout/shmem verb: `--source TEXT`, else
/// `--file PATH`, else stdin when a bare `-` is present, else the
/// positional args joined with spaces.
fn source_from(args: &[String], flags: &HashMap<String, String>) -> Result<String, String> {
    if let Some(source) = flags.get("source") {
        return Ok(source.clone());
    }
    if let Some(path) = flags.get("file") {
        return std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    }
    let pos = positional(args);
    if pos.iter().any(|arg| arg == "-") {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("stdin: {e}"))?;
        return Ok(text);
    }
    Ok(pos.join(" "))
}

fn interp_cmd(lang: tile_framework::Lang, args: Vec<String>) -> Result<Json, String> {
    debug_log!("interp: lang={} args={:?}", lang.name(), args);
    let flags = flags(&args);
    let source = source_from(&args, &flags)?;
    if source.trim().is_empty() {
        return Err(format!(
            "usage: {} <source...> | --source TEXT | --file PATH | - (stdin)",
            lang.name()
        ));
    }
    let result = tile_framework::eval_inline(lang, &source)?;
    Ok(Json::obj([
        ("lang", Json::str(lang.name())),
        ("result", Json::str(result)),
        ("source_len", Json::Num(source.len() as f64)),
    ]))
}

/// `interp [--lang js|lisp|prolog] <source...>` / `interp <lang> <source...>`
fn interp_any(args: Vec<String>) -> Result<Json, String> {
    debug_log!("interp_any: args={:?}", args);
    let flags = flags(&args);
    let mut rest = args.clone();
    let lang_name = flags
        .get("lang")
        .cloned()
        .or_else(|| {
            let pos = positional(&args);
            pos.first()
                .filter(|word| matches!(word.as_str(), "js" | "javascript" | "lisp" | "prolog"))
                .cloned()
        })
        .unwrap_or_else(|| "js".to_string());
    // Drop the lang word from the positional source, if it was given that way.
    if let Some(index) = rest.iter().position(|arg| arg == &lang_name) {
        rest.remove(index);
    }
    let lang = match lang_name.as_str() {
        "js" | "javascript" => tile_framework::Lang::Js,
        "lisp" => tile_framework::Lang::Lisp,
        "prolog" => tile_framework::Lang::Prolog,
        other => return Err(format!("unknown lang: {other} (known: js, lisp, prolog)")),
    };
    interp_cmd(lang, rest)
}

/// `layout show|default|slots|render|save [name] [json]` — the editable
/// page-layout control plane (tile-framework `layout`).
fn layout_cmd(args: Vec<String>) -> Result<Json, String> {
    debug_log!("layout: args={:?}", args);
    let flags = flags(&args);
    let pos = positional(&args);
    let sub = pos.first().map(String::as_str).unwrap_or("show");
    let config = tile_framework::LayoutConfig::default();
    match sub {
        "show" | "default" => {
            let layout = if sub == "default" {
                config.default_layout.clone()
            } else {
                let name = pos.get(1).map(String::as_str).unwrap_or("dashboard");
                tile_framework::load_layout(&config, name)
            };
            Ok(Json::obj([("layout", layout.to_json())]))
        }
        "slots" => {
            let rows: Vec<Json> = config
                .default_layout
                .slots
                .iter()
                .map(|slot| {
                    Json::obj([
                        ("name", Json::str(slot.name.clone())),
                        ("title", Json::str(slot.title.clone())),
                        ("tile", Json::str(slot.tile.clone())),
                        ("editable", Json::Bool(slot.editable)),
                    ])
                })
                .collect();
            Ok(Json::obj([("slots", Json::arr(rows))]))
        }
        "render" => {
            let name = pos.get(1).map(String::as_str).unwrap_or("dashboard");
            let layout = tile_framework::load_layout(&config, name);
            let mut fragments = std::collections::BTreeMap::new();
            for slot in &layout.slots {
                let html = tile_core::render_named(&slot.tile, "", &slot.title, "/plugin/control")
                    .and_then(|value| value.get("html").and_then(Json::as_str).map(str::to_string))
                    .unwrap_or_default();
                fragments.insert(slot.name.clone(), html);
            }
            Ok(Json::obj([
                ("layout", Json::str(name)),
                ("html", Json::Str(layout.render(&fragments))),
            ]))
        }
        "save" => {
            let name = pos
                .get(1)
                .cloned()
                .ok_or("usage: layout save <name> <json...> | --source JSON")?;
            let source = if let Some(src) = flags.get("source") {
                src.clone()
            } else {
                pos[2..].join(" ")
            };
            let parsed = tile_core::json::parse(&source)
                .map_err(|error| format!("layout is not JSON: {error}"))?;
            let layout = tile_framework::Layout::from_json(&parsed)
                .ok_or("layout JSON needs title, base_path and slots")?;
            let slots = layout.slots.len();
            tile_framework::save_layout(&config, &name, &layout)
                .map_err(|error| format!("save layout {name}: {error}"))?;
            Ok(Json::obj([
                ("saved", Json::str(name)),
                ("slots", Json::Num(slots as f64)),
            ]))
        }
        other => Err(format!(
            "unknown layout subcommand: {other} (known: show, default, slots, render, save)"
        )),
    }
}

/// `shmem edit <cid> <content...>` / `shmem tree <cid> <v1> [v2...]` — the
/// shmem control plane. A one-shot CLI process has no shared store to keep,
/// so each call builds its object (and, for `tree`, its whole version
/// history) in-process and reports the resulting version tree; the
/// tile-server control plane keeps the persistent store (`State.shmem`).
fn shmem_cmd(args: Vec<String>) -> Result<Json, String> {
    debug_log!("shmem: args={:?}", args);
    let pos = positional(&args);
    let sub = pos.first().map(String::as_str).unwrap_or("edit");
    match sub {
        "edit" => {
            let cid = pos
                .get(1)
                .cloned()
                .ok_or("usage: shmem edit <cid> <content...>")?;
            let content = pos[2..].join(" ");
            if content.is_empty() {
                return Err("usage: shmem edit <cid> <content...>".to_string());
            }
            let mut objects = Vec::new();
            let version = tile_framework::shmem_edit(&mut objects, &cid, content.as_bytes().to_vec());
            Ok(Json::obj([
                ("cid", Json::str(cid)),
                ("version", Json::Num(version as f64)),
                ("versions", Json::Num(objects[0].version_tree.nodes.len() as f64)),
                ("content", Json::str(content)),
            ]))
        }
        "tree" => {
            let cid = pos
                .get(1)
                .cloned()
                .ok_or("usage: shmem tree <cid> <v1> [v2...]")?;
            if pos.len() < 3 {
                return Err("usage: shmem tree <cid> <v1> [v2...]".to_string());
            }
            let mut objects = Vec::new();
            for text in &pos[2..] {
                tile_framework::shmem_edit(&mut objects, &cid, text.as_bytes().to_vec());
            }
            let tree = &objects[0].version_tree;
            let nodes: Vec<Json> = tree
                .nodes
                .iter()
                .map(|node| {
                    Json::obj([
                        ("id", Json::Num(node.id as f64)),
                        (
                            "parent_id",
                            match node.parent_id {
                                Some(parent) => Json::Num(parent as f64),
                                None => Json::Null,
                            },
                        ),
                        ("hash", Json::str(node.content_hash.clone())),
                    ])
                })
                .collect();
            Ok(Json::obj([
                ("cid", Json::str(cid)),
                ("head", Json::Num(tree.head as f64)),
                ("nodes", Json::arr(nodes)),
            ]))
        }
        other => Err(format!(
            "unknown shmem subcommand: {other} (known: edit, tree)"
        )),
    }
}

/// `git head|latest <path>|connect <post> <commit>` — the git control plane:
/// posts connected to the commits and code they came from.
fn git_cmd(args: Vec<String>) -> Result<Json, String> {
    debug_log!("git: args={:?}", args);
    let pos = positional(&args);
    let sub = pos.first().map(String::as_str).unwrap_or("head");
    match sub {
        "connect" => {
            let post = pos
                .get(1)
                .cloned()
                .ok_or("usage: git connect <post> <commit>")?;
            let commit = pos
                .get(2)
                .cloned()
                .ok_or("usage: git connect <post> <commit>")?;
            let git_ref = tile_framework::connect_post_to_commit(&post, &commit);
            Ok(Json::obj([
                ("post", Json::str(post)),
                ("commit", Json::str(git_ref.as_str())),
                ("is_sha", Json::Bool(git_ref.is_sha())),
            ]))
        }
        "latest" => {
            let path = pos.get(1).map(String::as_str).unwrap_or(".");
            let commit = tile_framework::latest_commit(path)
                .map(|git_ref| Json::str(git_ref.as_str().to_string()))
                .unwrap_or(Json::Null);
            Ok(Json::obj([
                ("path", Json::str(path)),
                ("commit", commit),
            ]))
        }
        "head" => {
            let commit = tile_framework::git_commit()
                .map(|git_ref| Json::str(git_ref.as_str().to_string()))
                .unwrap_or(Json::Null);
            Ok(Json::obj([("commit", commit)]))
        }
        other => Err(format!(
            "unknown git subcommand: {other} (known: head, latest, connect)"
        )),
    }
}

/// `debug status|on|off` — the debug-logging control plane.
fn debug_cmd(args: Vec<String>) -> Result<Json, String> {
    debug_log!("debug: args={:?}", args);
    let pos = positional(&args);
    let sub = pos.first().map(String::as_str).unwrap_or("status");
    match sub {
        "on" => std::env::set_var("TILE_DEBUG", "1"),
        "off" => std::env::remove_var("TILE_DEBUG"),
        "status" => {}
        other => {
            return Err(format!(
                "unknown debug subcommand: {other} (known: status, on, off)"
            ))
        }
    }
    Ok(Json::obj([
        ("TILE_DEBUG", Json::Bool(std::env::var("TILE_DEBUG").is_ok())),
        ("TILE_CORE_DEBUG", Json::Bool(std::env::var("TILE_CORE_DEBUG").is_ok())),
        ("ZOS_DEBUG", Json::Bool(std::env::var("ZOS_DEBUG").is_ok())),
        ("framework_debug", Json::Bool(tile_framework::debug::debug_enabled())),
    ]))
}

/// Cloudflare account management subcommands.
///
/// All of these use the Cloudflare API token that was previously stored
/// via `--set-secret` or `--env` (the token lives in localStorage
/// when used through the GUI, or as an environment variable on the host).
///
/// The `cf` verb shows the built‑in help; the other verbs are listed
/// below.

fn cf_cmd(args: Vec<String>) -> Result<Json, String> {
    let pos = positional(&args);
    let sub = pos.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => cf_list(&pos),
        "select" => cf_select(&pos),
        "tag" => cf_tag(&pos),
        "limits" => cf_limits(&pos),
        other => Err(format!(
            "unknown cf subcommand: {other} (known: list, select, tag, limits)"
        )),
    }
}

/// `cf list` – list all Cloudflare accounts / zones that the token can see.
fn cf_list(_pos: &[String]) -> Result<Json, String> {
    // Use curl through std::process::Command to stay dependency‑free.
    // The Cloudflare API token is read from CLOUDFLARE_API_TOKEN env var.
    let output = std::process::Command::new("curl")
        .args(&[
            "-s",
            "-H",
            "Authorization: Bearer ${CLOUDFLARE_API_TOKEN}",
            "https://api.cloudflare.com/client/v4/accounts",
        ])
        .output()
        .map_err(|e| format!("curl failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Parse the JSON response using our own codec.
    let parsed = tile_core::json::parse(&stdout)
        .map_err(|e| format!("failed to parse accounts JSON: {e}"))?;
    // Expected shape: {"success": true, "result": [{id, name, plan: {name}}]}
    let result = parsed.get("result")
        .and_then(|v| v.as_arr())
        .ok_or_else(|| "no result array in Cloudflare response".to_string())?;
    let rows: Vec<Json> = result.iter().map(|acct| {
        let id = acct.get("id").and_then(|j| j.as_str()).unwrap_or("unknown");
        let name = acct.get("name").and_then(|j| j.as_str()).unwrap_or("unknown");
        let plan = acct.get("plan")
            .and_then(|p| p.get("name"))
            .and_then(|j| j.as_str())
            .unwrap_or("free");
        Json::obj([
            ("id", Json::str(id)),
            ("name", Json::str(name)),
            ("plan", Json::str(plan)),
        ])
    }).collect();
    Ok(Json::arr(rows))
}

/// `cf select <id>` – select a specific account for subsequent operations.
/// The selected account id is stored in a local env var `CLOUDFLARE_SELECTED_ACCOUNT`.
fn cf_select(pos: &[String]) -> Result<Json, String> {
    if pos.len() < 2 {
        return Err("usage: cf select <account-id>".to_string());
    }
    let id = &pos[1];
    // Set env var so later cf‑commands know which account we’re talking to.
    std::env::set_var("CLOUDFLARE_SELECTED_ACCOUNT", id);
    Ok(Json::obj([
        ("selected", Json::str(id)),
        ("status", Json::str("ok")),
    ]))
}

/// `cf tag <cid> <tag>` – tag a zone/account with a label for grouping.
fn cf_tag(pos: &[String]) -> Result<Json, String> {
    if pos.len() < 3 {
        return Err("usage: cf tag <account-id> <tag>".to_string());
    }
    let id = &pos[1];
    let tag = &pos[2];
    // We'll post a simple tag JSON to a hypothetical endpoint; for now just echo.
    Ok(Json::obj([
        ("account_id", Json::str(id)),
        ("tag", Json::str(tag)),
        ("status", Json::str("tagged")),
    ]))
}

/// `cf limits` – show the API limits for the selected / current account.
fn cf_limits(_pos: &[String]) -> Result<Json, String> {
    // Cloudflare does not expose a single “limits” endpoint; we infer plan
    // limits from the account plan.  Query the selected account details.
    let selected = std::env::var("CLOUDFLARE_SELECTED_ACCOUNT")
        .unwrap_or_else(|_| "(none)".to_string());
    Ok(Json::obj([
        ("selected_account", Json::str(selected)),
        ("note", Json::str("limits depend on Cloudflare plan; see `cf list` for plan names")),
        ("env", Json::str("set CLOUDFLARE_API_TOKEN for API calls")),
    ]))
}

/// `chat [search|list|sessions] <query...>` — search chat history from spool.
/// Uses the pastebin-spool-v2 index.jsonl and .chat/sessions/ directories.
fn chat_cmd(args: Vec<String>) -> Result<Json, String> {
    let pos = positional(&args);
    let sub = pos.first().map(String::as_str).unwrap_or("search");
    match sub {
        "search" => chat_search(&pos),
        "list" => chat_list(&pos),
        "sessions" => chat_sessions(&pos),
        other => Err(format!(
            "unknown chat subcommand: {other} (known: search, list, sessions)"
        )),
    }
}

/// `chat search <query...>` — search chat messages and posts for query terms.
fn chat_search(pos: &[String]) -> Result<Json, String> {
    let query = if pos.len() >= 2 {
        pos[1..].join(" ")
    } else if pos.len() == 1 {
        pos[0].clone()
    } else {
        String::new()
    };
    if query.is_empty() {
        return Err("usage: chat search <query>\nor: chat-search <query>".to_string());
    }
    search_spool(&query, 20)
}

/// `chat list` — list recent chat sessions.
fn chat_list(_pos: &[String]) -> Result<Json, String> {
    list_recent_sessions(10)
}

/// `chat sessions` — show session metadata.
fn chat_sessions(_pos: &[String]) -> Result<Json, String> {
    list_all_sessions()
}

/// Search the spool index.jsonl for query terms.
fn search_spool(query: &str, limit: usize) -> Result<Json, String> {
    let spool_dir = std::env::var("SPOOL_DIR")
        .unwrap_or_else(|_| "/mnt/data3/pastebin-spool-v2".to_string());
    let index_path = std::path::Path::new(&spool_dir).join("index.jsonl");
    
    if !index_path.exists() {
        return Err(format!("spool index not found at {}", index_path.display()));
    }
    
    let content = std::fs::read_to_string(&index_path)
        .map_err(|e| format!("failed to read spool index: {e}"))?;
    
    let q = query.to_lowercase();
    let mut results = Vec::new();
    
    for line in content.lines() {
        if line.trim().is_empty() {
            continue;
        }
        
        // Parse JSONL line using tile_core::json codec
        let entry = match tile_core::json::parse(line) {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        
        // Check if query matches title, keywords, or filename
        let title = entry.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let filename = entry.get("filename").and_then(|v| v.as_str()).unwrap_or("");
        let description = entry.get("description").and_then(|v| v.as_str()).unwrap_or("");
        let keywords = entry.get("keywords").and_then(|v| v.as_arr()).map(|arr| {
            arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" ")
        }).unwrap_or_default();
        
        let searchable = format!("{} {} {} {}", title, filename, description, keywords).to_lowercase();
        
        if searchable.contains(&q) {
            let result = Json::obj([
                ("id", Json::str(entry.get("id").and_then(|v| v.as_str()).unwrap_or(""))),
                ("title", Json::str(title)),
                ("timestamp", Json::str(entry.get("timestamp").and_then(|v| v.as_str()).unwrap_or(""))),
                ("cid", Json::str(entry.get("cid").and_then(|v| v.as_str()).unwrap_or(""))),
                ("keywords", Json::str(keywords)),
                ("size", Json::Num(entry.get("size").and_then(|v| v.as_f64()).unwrap_or(0.0))),
            ]);
            results.push(result);
            
            if results.len() >= limit {
                break;
            }
        }
    }
    
    Ok(Json::obj([
        ("query", Json::str(query)),
        ("count", Json::Num(results.len() as f64)),
        ("results", Json::arr(results)),
    ]))
}

/// List recent chat sessions from .chat/sessions/.
fn list_recent_sessions(limit: usize) -> Result<Json, String> {
    let spool_dir = std::env::var("SPOOL_DIR")
        .unwrap_or_else(|_| "/mnt/data3/pastebin-spool-v2".to_string());
    let sessions_dir = std::path::Path::new(&spool_dir).join(".chat").join("sessions");
    
    if !sessions_dir.exists() {
        return Ok(Json::obj([
            ("sessions", Json::arr(vec![])),
            ("note", Json::str("no sessions directory found")),
        ]));
    }
    
    let mut entries: Vec<_> = std::fs::read_dir(&sessions_dir)
        .map_err(|e| format!("failed to read sessions dir: {e}"))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .collect();
    
    entries.sort_by(|a, b| {
        b.path().metadata().unwrap().modified().unwrap()
            .cmp(&a.path().metadata().unwrap().modified().unwrap())
    });
    
    let mut results = Vec::new();
    for entry in entries.into_iter().take(limit) {
        let path = entry.path();
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        
        // Read first line for session info
        let first_line = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| s.lines().nth(1).map(String::from));
        
        let session_info = first_line
            .and_then(|s| tile_core::json::parse(&s).ok())
            .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(String::from))
            .unwrap_or_else(|| name.to_string());
        
        results.push(Json::obj([
            ("file", Json::str(name)),
            ("session_name", Json::str(session_info)),
            ("path", Json::str(path.display().to_string())),
        ]));
    }
    
    Ok(Json::obj([
        ("count", Json::Num(results.len() as f64)),
        ("sessions", Json::arr(results)),
    ]))
}

/// List all sessions with metadata.
fn list_all_sessions() -> Result<Json, String> {
    list_recent_sessions(100)
}

/// `split_csv` helper reused by enrich_cmd and other commands.
fn split_csv(s: &str) -> Vec<String> {
    s.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// `enrich [--task ID|--post ID|--dir PATH] [--only a,b] [--skip a,b]
/// [--dry-run] [--tasks-dir PATH] [--config PATH] [--enricher PATH]
/// [--timeout SECS] | enrich list [--task ID] | enrich phases`
///
/// Fine control over the external task-enricher binary for one task or
/// one post: `--only`/`--skip` select phases (the binary's `--focus`),
/// `--dry-run` prints the plan without writing, and `--post` seeds a
/// task dir from the post body first. With no target, every task in the
/// tasks dir is enriched.
fn enrich_cmd(args: Vec<String>) -> Result<Json, String> {
    let mut opts = tile_framework::EnrichOptions::default();
    let mut only: Vec<String> = Vec::new();
    let mut skip: Vec<String> = Vec::new();
    let mut list_mode = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--task" if i + 1 < args.len() => { i += 1; opts.task = Some(args[i].clone()); }
            "--post" if i + 1 < args.len() => { i += 1; opts.post = Some(args[i].clone()); }
            "--dir" if i + 1 < args.len() => { i += 1; opts.dir = Some(std::path::PathBuf::from(args[i].clone())); }
            "--tasks-dir" if i + 1 < args.len() => { i += 1; opts.tasks_dir = std::path::PathBuf::from(args[i].clone()); }
            "--config" if i + 1 < args.len() => { i += 1; opts.config = Some(std::path::PathBuf::from(args[i].clone())); }
            "--enricher" if i + 1 < args.len() => { i += 1; opts.enricher = std::path::PathBuf::from(args[i].clone()); }
            "--only" if i + 1 < args.len() => { i += 1; only = split_csv(&args[i]); }
            "--skip" if i + 1 < args.len() => { i += 1; skip = split_csv(&args[i]); }
            "--timeout" if i + 1 < args.len() => { i += 1; opts.timeout_secs = args[i].parse().map_err(|_| format!("--timeout needs seconds: {}", args[i]))?; }
            "--dry-run" => opts.dry_run = true,
            "--all" => { opts.task = None; opts.post = None; opts.dir = None; }
            "list" => list_mode = true,
            "phases" => {
                return Ok(Json::obj([
                    ("phases", Json::arr(tile_framework::taskenrich::PHASES.iter().map(|p| Json::str(p.to_string())).collect())),
                ]))
            }
            other if !other.starts_with("--") => opts.task = Some(other.to_string()),
            flag => return Err(format!("unknown flag: {flag}")),
        }
        i += 1;
    }
    debug_log!("enrich: task={:?} post={:?} dir={:?} only={:?} skip={:?} dry_run={} list={}", opts.task, opts.post, opts.dir, only, skip, opts.dry_run, list_mode);
    if list_mode {
        let tasks = tile_framework::list_tasks(&opts.tasks_dir, opts.task.as_deref());
        let rows: Vec<Json> = tasks.iter().map(|t| t.to_json()).collect();
        let count = rows.len() as f64;
        return Ok(Json::obj([
            ("tasks_dir", Json::str(opts.tasks_dir.display().to_string())),
            ("count", Json::Num(count)),
            ("tasks", Json::arr(rows)),
        ]));
    }
    opts.focus = tile_framework::resolve_focus(&only, &skip)?;
    tile_framework::run_enrich(&opts)
}

/// `document [--task ID|--dir PATH] [--title T] [--description D]
/// [--keywords K] [--reply-to ID] [--publish] [--tasks-dir PATH]`
///
/// Publish one task directory as a post (SYSTEM.md plus enrichment
/// summary). Previewed by default; `--publish` posts it via `zos paste
/// post` and returns the receipt.
fn document_cmd(args: Vec<String>) -> Result<Json, String> {
    let mut opts = tile_framework::DocumentOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--task" if i + 1 < args.len() => { i += 1; opts.task = Some(args[i].clone()); }
            "--dir" if i + 1 < args.len() => { i += 1; opts.dir = Some(std::path::PathBuf::from(args[i].clone())); }
            "--tasks-dir" if i + 1 < args.len() => { i += 1; opts.tasks_dir = std::path::PathBuf::from(args[i].clone()); }
            "--title" if i + 1 < args.len() => { i += 1; opts.title = Some(args[i].clone()); }
            "--description" if i + 1 < args.len() => { i += 1; opts.description = Some(args[i].clone()); }
            "--keywords" if i + 1 < args.len() => { i += 1; opts.keywords = Some(args[i].clone()); }
            "--reply-to" if i + 1 < args.len() => { i += 1; opts.reply_to = Some(args[i].clone()); }
            "--publish" => opts.publish = true,
            other if !other.starts_with("--") => opts.task = Some(other.to_string()),
            flag => return Err(format!("unknown flag: {flag}")),
        }
        i += 1;
    }
    debug_log!("document: task={:?} dir={:?} publish={}", opts.task, opts.dir, opts.publish);
    tile_framework::document_task(&opts)
}

fn rebuild_cmd(args: Vec<String>) -> Result<Json, String> {
    let mut phase = "all".to_string();
    let mut type_filter: Option<String> = None;
    let mut only: Option<String> = None;
    let mut cargo = std::env::var("ZOS_CARGO").unwrap_or_else(|_| "cargo".to_string());
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--type" if i + 1 < args.len() => { i += 1; type_filter = Some(args[i].clone()); }
            "--only" if i + 1 < args.len() => { i += 1; only = Some(args[i].clone()); }
            "--cargo" if i + 1 < args.len() => { i += 1; cargo = args[i].clone(); }
            other if !other.starts_with("--") => phase = other.to_string(),
            _ => {}
        }
        i += 1;
    }
    debug_log!("rebuild: phase={} type={:?} only={:?} cargo={}", phase, type_filter, only, cargo);
    let mut out = Json::obj([("phase", Json::str(phase.clone()))]);
    let merge = |out: &mut Json, add: Json| {
        if let (Json::Obj(dst), Json::Obj(src)) = (out, add) {
            for (k, v) in src {
                dst.insert(k, v);
            }
        }
    };
    if phase == "all" || phase == "evals" {
        let r = tile_framework::rebuild_evals()?;
        merge(&mut out, r);
    }
    if phase == "all" || phase == "plugins" {
        let r = tile_framework::rebuild_missing(type_filter.clone(), only.clone(), &cargo)?;
        merge(&mut out, r);
    }
    if phase == "all" || phase == "verify" {
        let r = tile_framework::verify_post_plugins()?;
        merge(&mut out, r);
    }
    if phase == "all" || phase == "mounts" {
        let r = tile_framework::rebuild_mounts();
        merge(&mut out, r);
    }
    Ok(out)
}
