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

/// The tile plugin itself. Five verbs, and `serve` is the only one that keeps
/// running.
pub struct TilePlugin;

impl ZosPlugin for TilePlugin {
    fn name(&self) -> &'static str {
        "tile-service"
    }

    fn version(&self) -> &'static str {
        tile_core::VERSION
    }

    fn commands(&self) -> Vec<&'static str> {
        vec!["list", "render", "status", "serve", "p2p"]
    }

    fn execute(&self, command: &str, args: Vec<String>) -> Result<Json, String> {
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
