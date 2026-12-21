//! The tile service: `kant-tile/1` over HTTP, plus the p2p block router.
//!
//! The same fragment the `.so` returns is served here, so a paste view, a
//! standalone page at `/tiles/<name>`, and the browser app at `/app/` all show
//! one implementation. Two rules carried over from the pastebin's tile service:
//!
//!   * a tile spawns nothing — the buttons post to `/plugin/<name>` and get a
//!     described refusal, because the process allowed to start work is the
//!     pipeline API, not the renderer;
//!   * a tile is pure — one body in, one fragment out, no state survives a
//!     request. The blocks the p2p router stores are content, not state.
//!
//! std's `TcpListener` rather than axum/actix because this workspace has no
//! crates: the server has to build in the same chroot the `.so` and the wasm
//! module build in, and a plugin host is not where a 300-crate tree belongs.

mod http;
mod p2p;

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::fs;

use tile_core::{detect_answer, json, tiles, PROTOCOL, VERSION};

use http::{Request, Response};

/// Debug logging, enabled by the `TILE_DEBUG` environment variable.
/// Every tile render, page request, and p2p operation records a line when on.
macro_rules! debug_log {
    ($($arg:tt)*) => {{
        if std::env::var("TILE_DEBUG").is_ok() {
            eprintln!("[TILE-DEBUG] {}", format_args!($($arg)*));
        }
    }};
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub port: u16,
    /// Upstream peers for `/p2p/route/<name>`, in priority order.
    pub peers: Vec<String>,
    pub blocks_dir: PathBuf,
    /// The browser app: `index.html`, the wasm module, and nothing else.
    pub web_dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bind: std::env::var("TILE_SERVICE_BIND").unwrap_or_else(|_| "127.0.0.1".to_string()),
            port: std::env::var("TILE_SERVICE_PORT")
                .ok()
                .and_then(|p| p.parse().ok())
                .unwrap_or(8870),
            peers: std::env::var("P2P_PEERS")
                .ok()
                .map(|list| {
                    list.split(',')
                        .map(str::trim)
                        .filter(|p| !p.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            blocks_dir: std::env::var("P2P_BLOCKS_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("blocks")),
            web_dir: std::env::var("TILE_WEB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("web")),
        }
    }
}

struct State {
    p2p: p2p::Router,
    web_dir: PathBuf,
    /// The shmem control plane's object store: every object edited through
    /// the `shmem` tile, each carrying its framework version tree.
    shmem: std::sync::Mutex<Vec<tile_framework::ShmemObject>>,
}

/// Bind and serve forever. Returns only on a bind or accept error.
pub fn run(config: Config) -> std::io::Result<()> {
    let address = format!("{}:{}", config.bind, config.port);
    let listener = TcpListener::bind(&address)?;
    let state = Arc::new(State {
        p2p: p2p::Router::new(config.peers.clone(), config.blocks_dir.clone()),
        web_dir: config.web_dir.clone(),
        shmem: std::sync::Mutex::new(Vec::new()),
    });

    eprintln!("🧩 tile-service {VERSION} — http://{address}");
    eprintln!("   tiles:  {}", tile_names().join(", "));
    eprintln!("   p2p:    {} peer(s) · blocks {}", state.p2p.len(), state.p2p.blocks_dir().display());
    eprintln!("   app:    http://{address}/app/ · {}", state.web_dir.display());

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    if let Err(error) = handle(stream, &state) {
                        eprintln!("tile-server: {error}");
                    }
                });
            }
            Err(error) => eprintln!("tile-server: accept: {error}"),
        }
    }
    Ok(())
}

fn handle(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    let request = match http::read_request(&mut stream) {
        Ok(Some(request)) => request,
        Ok(None) => return Ok(()),
        Err(error) => {
            let response = Response::text(400, format!("bad request: {error}"));
            return http::write_response(&mut stream, &response);
        }
    };

    debug_log!("request: method={} path={} query={} body_len={}", request.method, request.path, request.query_string, request.body.len());

    let response = route(&request, state);
    http::write_response(&mut stream, &response)?;
    stream.flush()
}

fn route(request: &Request, state: &State) -> Response {
    let segments: Vec<&str> = request
        .path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    match (request.method.as_str(), segments.as_slice()) {
        ("GET", ["health"]) => Response::json(
            200,
            json::Json::obj([
                ("status", json::Json::str("up")),
                ("service", json::Json::str("tile-service")),
                ("version", json::Json::str(VERSION)),
                ("protocol", json::Json::str(PROTOCOL)),
                ("tiles", json::Json::arr(tile_names().iter().map(|n| json::Json::str(*n)).collect())),
            ]),
        ),
        ("GET", ["api", "status"]) => Response::json(200, service_status(state)),
        ("GET", ["api", "tiles"]) => Response::json(200, tiles::manifest()),
        ("GET", ["api", "tiles", "detail"]) => Response::json(200, tiles_detail()),
        ("GET", ["api", "tiles", name]) => tile_detail(name),
        ("GET", ["api", "tiles", name, "telemetry"]) => Response::json(200, tile_telemetry_summary(name)),
        ("GET", ["api", "telemetry"]) => Response::json(200, telemetry_aggregate()),
        ("GET", ["api", "zos", "verbs"]) => Response::json(200, zos_verbs()),
        ("GET", ["api", "zos", "agent-logs"]) => agent_logs(request),
        ("GET", ["api", "zos", "agent-logs"]) => agent_logs(request),
        ("GET", ["api", "side-panel"]) => side_panel(request),
        ("GET", ["api", "side-panel", section]) => side_panel_section(request, section),
        ("POST", ["interp"]) => interp_eval(request),
        ("GET", ["tiles"]) => Response::html(200, index_page()),
        ("GET", ["actions"]) => {
            let base = "/mnt/data3/kant/tile-actions";
            if std::path::Path::new(base).exists() {
                Response::html(200, actions_page(base.into()))
            } else {
                Response::html(200, format!("<!DOCTYPE html><html><body><h1>🔧 Tile Actions</h1><p>Queue directory not found: {}</p></body></html>", base))
            }
        }
        // `/app` gets a redirect, not the page: the app fetches the wasm module
        // relative to its own URL, and `/app` has no directory to resolve
        // against while `/app/` does.
        ("GET", ["app"]) if request.path == "/app" => {
            Response::bytes(302, "text/plain; charset=utf-8", Vec::new())
                .with_header("Location", "/app/")
        }
        ("GET", ["app"]) => static_app(state, ""),
        ("GET", ["app", rest @ ..]) => static_app(state, &rest.join("/")),
        ("GET", ["tiles", name]) | ("POST", ["tiles", name]) => tile_fragment(request, name),
        ("GET", ["plugin", name]) | ("POST", ["plugin", name]) => plugin(request, state, name, ""),
        ("GET", ["plugin", name, id]) | ("POST", ["plugin", name, id]) => plugin(request, state, name, id),
        ("GET", ["tile", name]) | ("POST", ["tile", name]) => mount(request, name, ""),
        ("GET", ["tile", name, ..]) | ("POST", ["tile", name, ..]) => {
            let rest = segments[2..].join("/");
            mount(request, name, &rest)
        }
        ("GET", ["p2p", "peers"]) => Response::json(200, state.p2p.peers_json()),
        ("POST", ["p2p", "peers"]) => state.p2p.add_peer(request),
        ("GET", ["p2p", "route", name]) => state.p2p.route(name),
        ("GET", ["p2p", "block", cid]) => state.p2p.get_block(cid),
        // IPFS gateway path: /ipfs/{cid} serves the same block as /p2p/block/{cid}
        // so standard IPFS gateways can use this host as their relay.
        ("GET", ["ipfs", cid]) => state.p2p.get_block(cid),
        ("PUT", ["p2p", "block", cid]) => state.p2p.put_block(cid, request),
        ("GET", ["rehost", cid]) => match tile_framework::rehost_system(cid, &format!("/tmp/rehost_{cid}")) {
            Ok(manifest) => Response::json(200, manifest),
            Err(e) => Response::json(404, tile_core::json::Json::str(&format!("rehost error: {e}"))),
        },
        ("GET", []) => Response::html(200, index_page()),
        _ => Response::text(404, format!("no route: {} {}", request.method, request.path)),
    }
}

/// `POST /interp?lang=js|lisp|prolog` — run a small program inlined in a
/// tile fragment (the tile-framework interpreters) and return its result
/// as JSON. The body is the source; `lang` defaults to `js`.
fn interp_eval(request: &Request) -> Response {
    let lang_name = request.query("lang").unwrap_or_else(|| "js".to_string());
    let lang = match lang_name.as_str() {
        "js" | "javascript" => tile_framework::Lang::Js,
        "lisp" => tile_framework::Lang::Lisp,
        "prolog" => tile_framework::Lang::Prolog,
        other => {
            return Response::json(
                400,
                json::Json::obj([
                    ("error", json::Json::str(format!("unknown lang: {other} (known: js, lisp, prolog)"))),
                ]),
            )
        }
    };
    if request.body.trim().is_empty() {
        return Response::json(
            400,
            json::Json::obj([("error", json::Json::str("empty source"))]),
        );
    }
    debug_log!("interp_eval: lang={} source_len={}", lang_name, request.body.len());
    match tile_framework::eval_inline(lang, &request.body) {
        Ok(result) => Response::json(
            200,
            json::Json::obj([
                ("lang", json::Json::str(lang.name())),
                ("result", json::Json::str(result)),
                ("source_len", json::Json::Num(request.body.len() as f64)),
            ]),
        ),
        Err(error) => Response::json(
            400,
            json::Json::obj([
                ("lang", json::Json::str(lang.name())),
                ("error", json::Json::str(error)),
            ]),
        ),
    }
}

/// `GET /app/...` — the browser app and the wasm it instantiates, from
/// `web_dir`. Only the directory is exposed, one path segment at a time, and a
/// segment that could climb out (`..`, `.`, a backslash, anything empty) is
/// refused before a path is built, the same rule the mount and the block store
/// follow.
fn static_app(state: &State, relative: &str) -> Response {
    let relative = if relative.is_empty() { "index.html" } else { relative };
    let Some(relative) = safe_relative(relative) else {
        return Response::text(404, "not a static path".to_string());
    };
    let file = state.web_dir.join(relative);
    // `/app/cas/<cid>` is addressed by the hash of its bytes, so a client that
    // has a block never needs to ask for it again — only `app.car` (which names
    // the root) has to be revalidated, and the html/js do not cache at all.
    let immutable = relative.starts_with("cas/");
    match std::fs::read(&file) {
        Ok(bytes) => {
            let mut response = Response::bytes(200, content_type(Path::new(relative)), bytes);
            if immutable {
                response = response
                    .with_header("Cache-Control", "public, max-age=31536000, immutable")
                    .with_header("ETag", &format!("\"{relative}\""));
            }
            response
        }
        Err(error) => Response::text(
            404,
            format!("no static file {relative} in {}: {error}", state.web_dir.display()),
        ),
    }
}

/// A relative path that stays under the web directory: no empty, `.` or `..`
/// segment, no backslash, no absolute path.
fn safe_relative(relative: &str) -> Option<&str> {
    if relative.starts_with('/') {
        return None;
    }
    if relative
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == ".." || segment.contains('\\'))
    {
        return None;
    }
    Some(relative)
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        // `instantiateStreaming` refuses anything but this for a wasm body.
        Some("wasm") => "application/wasm",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("car") => "application/vnd.ipld.car",
        Some("dag-cbor") => "application/vnd.ipld.dag-cbor",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    }
}

fn tile_names() -> Vec<&'static str> {
    tiles::TILES.iter().map(|t| t.name).collect()
}



/// GET /api/zos/agent-logs?task=<id>
fn agent_logs(request: &Request) -> Response {
    let task = request.query("task").unwrap_or_else(|| "global".to_string());
    let _ = task;
    let dirs = [
        "/home/mdupont/projects/nora/logs",
        "/home/mdupont/vendormod-split/tools/cargo-vendormod/logs",
        "/home/mdupont/projects/tmux/logs",
        "/home/mdupont/.pi/agent/sessions",
        "/home/mdupont/.pi/agent/logs",
        "/home/mdupont/.qoder/logs",
        "/home/mdupont/.config/freebuff/logs",
        "/home/mdupont/.codebuff",
        "/home/mdupont/.claude",
        "/home/mdupont/.claude/projects",
        "/home/mdupont/.kilo",
        "/home/mdupont/.aider",
        "/home/mdupont/.gemini",
        "/home/mdupont/.gemini/tmp",
        "/home/mdupont/.local/share/kiro-chat-snapshot",
        "/mnt/data1/.emacs.d.kiro/chats",
        "/mnt/data1/.emacs.d.kiro/kiro.el/chats",
    ];
    let arr = json::Json::arr(dirs.iter().map(|d| json::Json::str(*d)).collect());
    Response::json(200, json::Json::obj([
        ("verb", json::Json::str("agent-logs")),
        ("task", json::Json::str(task)),
        ("dirs", arr),
    ]))
}


/// The ZOS verb table, identical in shape to `~/zos-server`'s registry export,
/// so this service describes itself without zos-server running.
fn zos_verbs() -> json::Json {
    let verbs: Vec<json::Json> = ["list", "render", "status", "serve", "p2p", "agent-logs"]
        .iter()
        .map(|command| {
            json::Json::obj([
                ("command", json::Json::str(*command)),
                ("plugin", json::Json::str("tile-service")),
                ("version", json::Json::str(VERSION)),
            ])
        })
        .collect();
    json::Json::obj([
        ("plugin", json::Json::str("tile-service")),
        ("version", json::Json::str(VERSION)),
        ("verbs", json::Json::arr(verbs)),
        (
            "metadata",
            json::Json::obj([
                ("total_plugins", json::Json::Num(1.0)),
                ("total_verbs", json::Json::Num(5.0)),
            ]),
        ),
    ])
}

/// Per-tile detail with detection rules (mimes, extensions, prefixes, contains).
/// Tile view: everything a client needs to decide whether a paste body matches.
fn tiles_detail() -> json::Json {
    let rows: Vec<json::Json> = tiles::TILES
        .iter()
        .map(|t| {
            json::Json::obj([
                ("name", json::Json::str(t.name)),
                ("icon", json::Json::str(t.icon)),
                ("version", json::Json::str(t.version)),
                ("description", json::Json::str(t.description)),
                ("action", json::Json::str(t.action)),
                ("mimes", json::Json::arr(t.mimes.iter().map(|m| json::Json::str(*m)).collect())),
                ("extensions", json::Json::arr(t.extensions.iter().map(|e| json::Json::str(*e)).collect())),
                ("prefixes", json::Json::arr(t.prefixes.iter().map(|p| json::Json::str(*p)).collect())),
                ("contains", json::Json::arr(t.contains.iter().map(|c| json::Json::str(*c)).collect())),
            ])
        })
        .collect();
    json::Json::obj([
        ("protocol", json::Json::str(PROTOCOL)),
        ("tiles", json::Json::arr(rows)),
        ("count", json::Json::Num(tiles::TILES.len() as f64)),
    ])
}

/// Single-tile detail for a named tile.
fn tile_detail(name: &str) -> Response {
    let Some(spec) = tiles::by_name(name) else {
        return Response::text(
            404,
            format!("no tile named {name} (known: {})", tile_names().join(", ")),
        );
    };
    Response::json(
        200,
        json::Json::obj([
            ("name", json::Json::str(spec.name)),
            ("icon", json::Json::str(spec.icon)),
            ("version", json::Json::str(spec.version)),
            ("description", json::Json::str(spec.description)),
            ("action", json::Json::str(spec.action)),
            (
                "mimes",
                json::Json::arr(spec.mimes.iter().map(|m| json::Json::str(*m)).collect()),
            ),
            (
                "extensions",
                json::Json::arr(spec.extensions.iter().map(|e| json::Json::str(*e)).collect()),
            ),
            (
                "prefixes",
                json::Json::arr(spec.prefixes.iter().map(|p| json::Json::str(*p)).collect()),
            ),
            (
                "contains",
                json::Json::arr(spec.contains.iter().map(|c| json::Json::str(*c)).collect()),
            ),
        ]),
    )
}

/// Control-plane telemetry summary for a named tile. Returns the deterministic
/// telemetry CID for the tile's detection content shape, suitable for IPLD
/// content addressing.
fn tile_telemetry_summary(name: &str) -> json::Json {
    let spec = match tiles::by_name(name) {
        Some(spec) => spec,
        None => return json::Json::obj([
            ("tile", json::Json::str(name)),
            ("error", json::Json::str(format!("no tile named {name}"))),
        ]),
    };
    let detection_shape = spec.name.to_string();
    let telemetry = tile_core::tile_telemetry("tile_view", &detection_shape);
    json::Json::obj([
        ("tile", json::Json::str(name)),
        ("telemetry", telemetry),
    ])
}

/// Control-plane service status: tile count, peer count, protocol version.
fn service_status(state: &State) -> json::Json {
    let peers: Vec<String> = state
        .p2p
        .peers_json()
        .get("peers")
        .and_then(|v| v.as_arr())
        .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
        .unwrap_or_default();
    json::Json::obj([
        ("status", json::Json::str("up")),
        ("service", json::Json::str("tile-service")),
        ("version", json::Json::str(VERSION)),
        ("protocol", json::Json::str(PROTOCOL)),
        ("tiles", json::Json::arr(tile_names().iter().map(|n| json::Json::str(*n)).collect())),
        ("tile_count", json::Json::Num(tiles::TILES.len() as f64)),
        ("peers", json::Json::arr(peers.iter().map(|p| json::Json::str(p.clone())).collect())),
        ("p2p_blocks_dir", json::Json::str(state.p2p.blocks_dir().display().to_string())),
    ])
}

/// Aggregate telemetry across all tiles: one deterministic telemetry object per
/// tile name, content-addressed by the function call that produced it.
fn telemetry_aggregate() -> json::Json {
    let rows: Vec<json::Json> = tiles::TILES
        .iter()
        .map(|t| {
            json::Json::obj([
                ("tile", json::Json::str(t.name)),
                ("telemetry", tile_core::tile_telemetry("tile_view", t.name)),
            ])
        })
        .collect();
    json::Json::obj([
        ("protocol", json::Json::str(PROTOCOL)),
        ("telemetry", json::Json::arr(rows)),
        ("count", json::Json::Num(tiles::TILES.len() as f64)),
    ])
}

/// `GET|POST /tiles/<name>` — the fragment, from the request body or `?body=`.
fn tile_fragment(request: &Request, name: &str) -> Response {
    let Some(spec) = tiles::by_name(name) else {
        return Response::text(
            404,
            format!("no tile named {name} (known: {})", tile_names().join(", ")),
        );
    };
    let body = if request.body.is_empty() {
        request.query("body").unwrap_or_default()
    } else {
        request.body.clone()
    };
    let paste_id = request.query("paste_id").unwrap_or_default();
    let title = request
        .query("title")
        .unwrap_or_else(|| name.to_string());
    let base = request.query("base_path").unwrap_or_default();
    let endpoint = format!("{base}/plugin/{name}");
    // The tasks tile is a control-plane view, not a paste fragment: with
    // no body to render it serves the live task-enrichment page instead.
    if name == "tasks" && body.is_empty() {
        return Response::html(200, tasks_page(&base));
    }
    let html = tiles::render_fragment(spec, &body, &title, &endpoint);
    let paste_label = if paste_id.is_empty() { "-" } else { paste_id.as_str() };
    Response::html(200, html)
        .with_header("x-tile", spec.name)
        .with_header("x-tile-paste-id", paste_label)
}

/// `POST /plugin/<name>[/<id>]` — the action a fragment's button posts.
fn plugin(request: &Request, state: &State, name: &str, paste_id: &str) -> Response {
    let Some(spec) = tiles::by_name(name) else {
        return Response::json(
            404,
            json::Json::obj([("error", json::Json::str(format!("plugin '{name}' not found")))]),
        );
    };
    let payload = if request.body.trim().is_empty() {
        json::Json::obj([("action", json::Json::str("detect"))])
    } else {
        match json::parse(&request.body) {
            Ok(value) => value,
            Err(error) => {
                return Response::text(
                    400,
                    format!("body is not JSON: {error}"),
                )
            }
        }
    };
    let action = payload
        .get("action")
        .and_then(json::Json::as_str)
        .unwrap_or("detect")
        .to_string();
    let content = payload
        .get("content")
        .and_then(json::Json::as_str)
        .map(str::to_string)
        .or_else(|| request.query("body"))
        .unwrap_or_default();
    let title = payload
        .get("title")
        .and_then(json::Json::as_str)
        .unwrap_or("");
    let base = request.query("base_path").unwrap_or_default();
    let endpoint = format!("{base}/plugin/{name}");

    // Control-plane tiles are operated, not merely rendered: their actions
    // dispatch straight to the tile-framework functions (the same verbs the
    // zos plugin surfaces), instead of the detect/refusal path below.
    if matches!(name, "interp" | "layout" | "shmem" | "git" | "debug" | "tasks") {
        return control_plane(request, state, name, paste_id, &action, &content, title, &payload);
    }

    if action == "detect" {
        return Response::json(
            200,
            detect_answer(&content, title, &request.content_type(), &endpoint),
        );
    }

    // Every other action is a refusal, and the refusal is the behaviour: the
    // tile is a renderer, and the process allowed to run a tool is the
    // pipeline API, which re-checks every id and name itself.
    let output = format!(
        "{name} {action}: this tile only renders; run it through the pipeline API (paste {paste_id})"
    );
    Response::json(
        200,
        json::Json::obj([
            ("status", json::Json::str("error")),
            ("tile", json::Json::str(spec.name)),
            ("output", json::Json::Str(output)),
        ]),
    )
}

/// `GET /tile/<name>/<path>` — the `kant-tile/1` mount. The renderer is the
/// `builtin` provider: this process, serving the fragment it renders.
fn mount(request: &Request, name: &str, path: &str) -> Response {
    if path.split('/').any(|segment| segment == ".." || segment.contains('\\')) {
        return Response::text(404, "path escapes the mount".to_string());
    }
    let Some(spec) = tiles::by_name(name) else {
        return Response::json(
            404,
            json::Json::obj([
                ("protocol", json::Json::str(PROTOCOL)),
                ("error", json::Json::str(format!("no mount named {name}"))),
            ]),
        );
    };
    let body = request
        .query("body")
        .unwrap_or_else(|| request.body.clone());
    let base = request.query("base_path").unwrap_or_default();
    let title = request.query("title").unwrap_or_else(|| name.to_string());
    let html = tiles::render_fragment(
        spec,
        &body,
        &title,
        &format!("{base}/plugin/{name}"),
    );
    Response::json(
        200,
        json::Json::obj([
            ("protocol", json::Json::str(PROTOCOL)),
            ("mount", json::Json::str(spec.name)),
            ("path", json::Json::str(path)),
            ("status", json::Json::Num(200.0)),
            ("content_type", json::Json::str("text/html; charset=utf-8")),
            ("headers", json::Json::obj([])),
            ("body", json::Json::Str(html)),
        ]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_page_renders_controls() {
        let page = tasks_page("/base");
        assert!(page.contains("/base/plugin/tasks"), "page posts to the tasks endpoint");
        assert!(page.contains("enrichTask"), "page carries per-task enrich controls");
        assert!(page.contains("docTask"), "page carries per-task document controls");
        for phase in tile_framework::taskenrich::PHASES {
            assert!(page.contains(phase), "page offers phase {phase}");
        }
        assert!(page.contains("Tasks dir"), "page names the tasks dir");
    }

    #[test]
    fn refuses_a_path_that_climbs_out() {
        assert_eq!(safe_relative("index.html"), Some("index.html"));
        assert_eq!(safe_relative("tile_plugin_wasm.wasm"), Some("tile_plugin_wasm.wasm"));
        assert_eq!(safe_relative("../Cargo.toml"), None);
        assert_eq!(safe_relative("a/../../b"), None);
        assert_eq!(safe_relative("/etc/passwd"), None);
        assert_eq!(safe_relative("a//b"), None);
        assert_eq!(safe_relative("a\\b"), None);
    }

    #[test]
    fn serves_wasm_as_wasm() {
        assert_eq!(content_type(Path::new("x.wasm")), "application/wasm");
        assert_eq!(content_type(Path::new("index.html")), "text/html; charset=utf-8");
        assert_eq!(content_type(Path::new("app.car")), "application/vnd.ipld.car");
        assert_eq!(content_type(Path::new("blob")), "application/octet-stream");
    }

    fn web_fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tile-server-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cas")).unwrap();
        std::fs::write(dir.join("index.html"), "<div id=app></div>").unwrap();
        std::fs::write(dir.join("cas").join("bafkreiabc"), [0u8, 1, 2]).unwrap();
        dir
    }

    fn state_for(web_dir: PathBuf) -> State {
        State {
            p2p: p2p::Router::new(Vec::new(), web_dir.join("blocks")),
            web_dir,
            shmem: std::sync::Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn a_content_addressed_block_is_immutable_but_the_page_is_not() {
        let state = state_for(web_fixture("cas"));
        let page = static_app(&state, "");
        assert_eq!(page.status, 200);
        assert!(!page.headers.iter().any(|(name, _)| name == "Cache-Control"));

        let block = static_app(&state, "cas/bafkreiabc");
        assert_eq!(block.status, 200);
        assert_eq!(block.body, vec![0u8, 1, 2]);
        assert!(block
            .headers
            .iter()
            .any(|(name, value)| name == "Cache-Control" && value.contains("immutable")));

        // The CID is still only a file name under the web directory.
        assert_eq!(static_app(&state, "cas/../../Cargo.toml").status, 404);
    }

    #[test]
    fn control_planes_run_the_framework_functions() {
        let state = state_for(web_fixture("control"));
        let request = Request {
            method: "POST".to_string(),
            path: "/plugin/x".to_string(),
            query_string: String::new(),
            headers: std::collections::BTreeMap::new(),
            body: String::new(),
        };
        let empty = json::Json::obj([]);
        let body_of = |response: &Response| String::from_utf8_lossy(&response.body).to_string();

        // interp: JS evaluated by the framework, through the tile control plane.
        let js_payload = json::Json::obj([("lang", json::Json::str("js"))]);
        let response = control_plane(&request, &state, "interp", "", "run", "1 + 2", "", &js_payload);
        assert_eq!(response.status, 200);
        assert!(body_of(&response).contains("\"result\":\"3\""), "{}", body_of(&response));

        // shmem: edit creates version 1 in the State store; version reads it back.
        let response = control_plane(&request, &state, "shmem", "post/1", "edit", "hello", "", &empty);
        assert_eq!(response.status, 200);
        assert!(body_of(&response).contains("\"version\":1"), "{}", body_of(&response));
        let response = control_plane(&request, &state, "shmem", "post/1", "version", "", "", &empty);
        assert_eq!(response.status, 200);
        assert!(body_of(&response).contains("\"head\":1"), "{}", body_of(&response));

        // git: connect a post to a commit SHA.
        let sha = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2";
        let git_payload = json::Json::obj([("commit", json::Json::str(sha))]);
        let response = control_plane(&request, &state, "git", "paste/9", "connect", "", "", &git_payload);
        assert_eq!(response.status, 200);
        assert!(body_of(&response).contains("\"is_sha\":true"), "{}", body_of(&response));

        // layout: the default layout is shown as its tile-slot configuration.
        let response = control_plane(&request, &state, "layout", "", "show", "", "", &empty);
        assert_eq!(response.status, 200);
        assert!(body_of(&response).contains("slot-1"), "{}", body_of(&response));

        // debug: status reports the logging gates (never toggled here: env is process-wide).
        let response = control_plane(&request, &state, "debug", "", "status", "", "", &empty);
        assert_eq!(response.status, 200);
        assert!(body_of(&response).contains("TILE_DEBUG"), "{}", body_of(&response));
    }
}

fn index_page() -> String {
    let mut rows = String::new();
    for tile in tiles::TILES {
        rows.push_str(&format!(
            "<tr><td><a href=\"/tiles/{name}\">{icon} {name}</a></td><td>{version}</td><td>{description}</td></tr>\n",
            name = tile.name,
            icon = tile.icon,
            version = tile.version,
            description = tiles::html_escape(tile.description),
        ));
    }
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>tile-service</title>
<style>body{{font-family:system-ui,sans-serif;background:#0d0d1a;color:#eee;max-width:900px;margin:40px auto;padding:0 16px}}
td{{padding:6px 14px;border-bottom:1px solid #262633}}a{{color:#7ea6ff}}.api{{color:#8a8a9a;font-size:13px}}</style></head><body>
<div id="side-panel"></div>
<h1>🧩 tile-service</h1>
<p>Every tile here is one fragment, served by the same <code>tile-core</code> that
the <code>.so</code> and the wasm module load.</p>
<table>{rows}</table>
<p class="api"><a href="/app/">/app/</a> · <a href="/api/tiles">/api/tiles</a> ·
<a href="/api/zos/verbs">/api/zos/verbs</a> · <a href="/health">/health</a> ·
<a href="/p2p/peers">/p2p/peers</a> · <a href="/p2p/route/tiles">/p2p/route/tiles</a>
<a href="/actions">Actions</a>
<script>fetch("/api/side-panel?page=index").then(r=>r.text()).then(d=>document.getElementById("side-panel").innerHTML=d)</script>
</body></html>"#
    )
}

/// actions_page: render the tile-action queue page for a given base directory.
fn actions_page(base: std::path::PathBuf) -> String {
    let mut rows = String::new();
    if let Ok(entries) = fs::read_dir(&base.join("queue")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.ends_with(".json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&entry.path()) else { continue };
            let Ok(v) = json::parse(&text) else { continue };
            let id = v.get("id").and_then(json::Json::as_str).unwrap_or("").to_string();
            let done_file = base.join("done").join(format!("{id}.json"));
            if let Ok(result_text) = fs::read_to_string(&done_file) {
                let Ok(result) = json::parse(&result_text) else { continue };
                let status = result.get("status").and_then(json::Json::as_str).unwrap_or("done");
                let output = result.get("output").and_then(json::Json::as_str).unwrap_or("");
                rows.push_str(&format!("<tr><td>{id}</td><td>{status}</td><td>{output}</td></tr>\n", id = id, status = status, output = output));
            } else {
                let tile = v.get("tile").and_then(json::Json::as_str).unwrap_or("");
                let action = v.get("action").and_then(json::Json::as_str).unwrap_or("");
                let title = v.get("title").and_then(json::Json::as_str).unwrap_or("");
                rows.push_str(&format!("<tr><td>{id}</td><td>queued</td><td>{tile}/{action} {title}</td></tr>\n", id = id, tile = tile, action = action, title = title));
            }
        }
    }
    let base_str = base.display().to_string();
    format!(
        r#"<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'><title>Actions — tile-action queue</title><style>body{{font-family:system-ui,sans-serif;background:#0d0d1a;color:#eee;margin:40px auto;padding:0 16px}}table{{border-collapse:collapse}}td,th{{border:1px solid #262633}}a{{color:#7ea6ff}}</style></head><body><div id="side-panel"></div><h1>🔧 Tile Actions</h1><p>Tile action queue at <code>{base}</code> — pending requests and finished results.</p><table>{rows}</table><p><a href='/'>back to tile index</a></p>
<script>fetch("/api/side-panel?page=actions").then(r=>r.text()).then(d=>document.getElementById("side-panel").innerHTML=d)</script>
</body></html>"#,
        base = base_str, rows = rows
    )
}

/// The side panel: surfaces related content (GitHub code, tasks, skills,
/// git history) for each page. Pages include a side panel div that fetches
/// from /api/side-panel, which returns JSON sections.
fn side_panel(request: &Request) -> Response {
    let _ = request;
    let panel = format!("<p>Side panel for page: index</p>");
    Response::html(200, panel)
}

fn side_panel_section(request: &Request, section: &str) -> Response {
    let page = request.query("page").unwrap_or_else(|| "index".to_string());
    let _ = page;
    let data = match section {
        "github" => {
            let out = std::process::Command::new("curl")
                .args(["-s", "-m", "10"])
                .arg(&format!("https://api.github.com/search/repositories?q={}", section))
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .unwrap_or_default();
            out
        }
        "tasks" => {
            // Use tile-framework task listing
            let tasks_dir = tile_framework::default_tasks_dir();
            let tasks = tile_framework::list_tasks(&tasks_dir, None);
            let mut out = String::new();
            for t in &tasks {
                out.push_str(&format!("{} — {}\n", t.id, t.area));
            }
            out
        }
        "skills" => "No skills found".to_string(),
        "git" => {
            let out = std::process::Command::new("git")
                .args(["-C", "/home/mdupont/projects/task-enricher", "log", "--oneline", "-n", "10"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .unwrap_or_default();
            out
        }
        _ => "Unknown section".to_string(),
    };
    Response::json(200, json::Json::obj([
        ("section", json::Json::str(section)),
        ("data", json::Json::Str(data)),
    ]))
}

/// The control planes behind the control-plane tiles (`interp`, `layout`,
/// `shmem`, `git`, `debug`): each action runs the tile-framework function
/// the tile names, with the JSON payload's `content` (or `?body=`) as its
/// input. These are the same functions the zos plugin surfaces as verbs;
/// the tile is the browser-facing control plane for them.
fn control_plane(
    request: &Request,
    state: &State,
    name: &str,
    paste_id: &str,
    action: &str,
    content: &str,
    title: &str,
    payload: &json::Json,
) -> Response {
    let _ = title;
    debug_log!("control_plane: tile={} action={} content_len={}", name, action, content.len());
    match name {
        "interp" => {
            let lang_name = payload
                .get("lang")
                .and_then(json::Json::as_str)
                .map(str::to_string)
                .or_else(|| request.query("lang"))
                .unwrap_or_else(|| "js".to_string());
            let lang = match lang_name.as_str() {
                "js" | "javascript" => tile_framework::Lang::Js,
                "lisp" => tile_framework::Lang::Lisp,
                "prolog" => tile_framework::Lang::Prolog,
                other => {
                    return Response::json(
                        400,
                        json::Json::obj([
                            ("tile", json::Json::str("interp")),
                            ("error", json::Json::str(format!("unknown lang: {other} (known: js, lisp, prolog)"))),
                        ]),
                    )
                }
            };
            match tile_framework::eval_inline(lang, content) {
                Ok(result) => Response::json(
                    200,
                    json::Json::obj([
                        ("tile", json::Json::str("interp")),
                        ("lang", json::Json::str(lang.name())),
                        ("result", json::Json::str(result)),
                    ]),
                ),
                Err(error) => Response::json(
                    400,
                    json::Json::obj([
                        ("tile", json::Json::str("interp")),
                        ("lang", json::Json::str(lang.name())),
                        ("error", json::Json::str(error)),
                    ]),
                ),
            }
        }
        "layout" => layout_control(request, action, content, payload),
        "shmem" => shmem_control(request, state, paste_id, action, content, payload),
        "git" => git_control(request, paste_id, action, content, payload),
        "debug" => debug_control(action),
        "tasks" => tasks_control(request, action, payload),
        _ => Response::json(
            404,
            json::Json::obj([
                ("error", json::Json::str(format!("no control plane named {name}"))),
            ]),
        ),
    }
}

fn payload_str(payload: &json::Json, request: &Request, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(json::Json::as_str)
        .map(str::to_string)
        .or_else(|| request.query(key))
}

fn tasks_error(status: u16, message: String) -> Response {
    Response::json(
        status,
        json::Json::obj([
            ("tile", json::Json::str("tasks")),
            ("error", json::Json::str(message)),
        ]),
    )
}

/// The tasks control plane: list/status read the task store, enrich runs
/// the enricher for one task or post with phase selection, document
/// previews or publishes a task as a post. Enrichment runs in a detached
/// thread (it takes minutes); poll `status` for the enriched flip.
fn tasks_control(request: &Request, action: &str, payload: &json::Json) -> Response {
    debug_log!("tasks_control: action={} task={:?}", action, payload.get("task"));
    let tasks_dir = payload_str(payload, request, "tasks_dir")
        .map(PathBuf::from)
        .unwrap_or_else(tile_framework::default_tasks_dir);
    match action {
        "list" => {
            let only = payload_str(payload, request, "task");
            let tasks = tile_framework::list_tasks(&tasks_dir, only.as_deref());
            let rows: Vec<json::Json> = tasks.iter().map(|t| t.to_json()).collect();
            let count = rows.len() as f64;
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("tasks")),
                    ("tasks_dir", json::Json::str(tasks_dir.display().to_string())),
                    ("count", json::Json::Num(count)),
                    ("phases", json::Json::arr(tile_framework::taskenrich::PHASES.iter().map(|p| json::Json::str(p.to_string())).collect())),
                    ("tasks", json::Json::arr(rows)),
                ]),
            )
        }
        "status" => {
            let Some(task) = payload_str(payload, request, "task") else {
                return tasks_error(400, "status needs task".to_string());
            };
            let tasks = tile_framework::list_tasks(&tasks_dir, Some(&task));
            match tasks.first() {
                Some(info) => Response::json(200, info.to_json()),
                None => tasks_error(404, format!("no such task: {task}")),
            }
        }
        "enrich" => tasks_enrich(request, payload, &tasks_dir),
        "document" => {
            let mut opts = tile_framework::DocumentOptions::default();
            opts.tasks_dir = tasks_dir;
            opts.task = payload_str(payload, request, "task");
            opts.dir = payload_str(payload, request, "dir").map(PathBuf::from);
            opts.title = payload_str(payload, request, "title");
            opts.description = payload_str(payload, request, "description");
            opts.keywords = payload_str(payload, request, "keywords");
            opts.reply_to = payload_str(payload, request, "reply_to");
            opts.publish = matches!(payload.get("publish"), Some(json::Json::Bool(true)));
            match tile_framework::document_task(&opts) {
                Ok(v) => Response::json(200, v),
                Err(e) => tasks_error(500, e),
            }
        }
        _ => tasks_error(400, format!("unknown tasks action: {action} (known: list, status, enrich, document)")),
    }
}

fn tasks_enrich(request: &Request, payload: &json::Json, tasks_dir: &Path) -> Response {
    let mut opts = tile_framework::EnrichOptions::default();
    opts.tasks_dir = tasks_dir.to_path_buf();
    opts.task = payload_str(payload, request, "task");
    opts.post = payload_str(payload, request, "post");
    opts.dir = payload_str(payload, request, "dir").map(PathBuf::from);
    opts.dry_run = matches!(payload.get("dry_run"), Some(json::Json::Bool(true)));
    let mut only: Vec<String> = Vec::new();
    if let Some(json::Json::Arr(items)) = payload.get("phases") {
        for v in items {
            if let Some(s) = v.as_str() {
                only.push(s.to_string());
            }
        }
    }
    if only.is_empty() {
        if let Some(csv) = payload_str(payload, request, "phases") {
            only = csv.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        }
    }
    let mut skip: Vec<String> = Vec::new();
    if let Some(csv) = payload_str(payload, request, "skip") {
        skip = csv.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    }
    let focus = match tile_framework::resolve_focus(&only, &skip) {
        Ok(f) => f,
        Err(e) => return tasks_error(400, e),
    };
    opts.focus = focus.clone();
    debug_log!("tasks_enrich: task={:?} post={:?} phases={:?} dry_run={}", opts.task, opts.post, focus, opts.dry_run);
    if opts.dry_run {
        return match tile_framework::run_enrich(&opts) {
            Ok(v) => Response::json(200, v),
            Err(e) => tasks_error(500, e),
        };
    }
    let label = opts.task.clone().or_else(|| opts.post.clone()).unwrap_or_else(|| "all".to_string());
    std::thread::spawn(move || {
        match tile_framework::run_enrich(&opts) {
            Ok(v) => debug_log!("tasks_enrich done: {}", v.dump()),
            Err(e) => debug_log!("tasks_enrich failed: {}", e),
        }
    });
    Response::json(
        202,
        json::Json::obj([
            ("tile", json::Json::str("tasks")),
            ("status", json::Json::str("started")),
            ("task", json::Json::str(label)),
            ("phases", json::Json::arr(focus.iter().map(|p| json::Json::str(p.clone())).collect())),
            ("hint", json::Json::str("poll action=status until enriched flips true")),
        ]),
    )
}

/// The tasks tile page: every task in the store with its enrichment
/// state, phase checkboxes for fine control, and per-task Enrich /
/// Document buttons posting to the tasks control plane.
fn tasks_page(base: &str) -> String {
    let tasks_dir = tile_framework::default_tasks_dir();
    let tasks = tile_framework::list_tasks(&tasks_dir, None);
    let mut rows = String::new();
    for t in &tasks {
        let id = tiles::html_escape(&t.id);
        let state = if t.enriched { "enriched" } else { "pending" };
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td id=\"st-{}\">{}</td><td><button type=\"button\" onclick=\"enrichTask('{}')\">Enrich</button> <button type=\"button\" onclick=\"docTask('{}')\">Document</button></td></tr>\n",
            id,
            tiles::html_escape(&t.priority),
            tiles::html_escape(&t.area),
            id,
            state,
            id,
            id
        ));
    }
    let mut checks = String::new();
    for p in tile_framework::taskenrich::PHASES {
        checks.push_str(&format!("<label><input type=\"checkbox\" class=\"phase\" value=\"{}\" checked> {}</label> ", p, p));
    }
    let endpoint = tiles::html_escape(&format!("{base}/plugin/tasks"));
    let mut page = String::new();
    page.push_str("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>Tasks — task-enricher tile</title>");
    page.push_str("<style>body{font-family:system-ui,sans-serif;margin:2em}table{border-collapse:collapse}td,th{border:1px solid #999;padding:.3em .6em}pre{background:#111;color:#eee;padding:1em;overflow:auto}</style></head><body>\n");
    page.push_str("<div id=\"side-panel\"></div>");
    page.push_str("<script>fetch('/api/side-panel?page=tasks').then(r=>r.text()).then(d=>document.getElementById('side-panel').innerHTML=d)</script>");
    page.push_str("<h1>🧭 Tasks — task-enricher tile</h1>\n");
    page.push_str(&format!("<p>Tasks dir: <code>{}</code> — {} tasks. Phases: {}</p>\n", tiles::html_escape(&tasks_dir.display().to_string()), tasks.len(), checks));
    page.push_str("<table><tr><th>Task</th><th>Priority</th><th>Area</th><th>Enrichment</th><th>Actions</th></tr>\n");
    page.push_str(&rows);
    page.push_str("</table>\n<pre id=\"out\" aria-live=\"polite\"></pre>\n");
    page.push_str("<script>\n");
    page.push_str(&format!("var ENDPOINT = '{}';\n", endpoint));
    page.push_str(concat!(
        "function selectedPhases(){var o=[];document.querySelectorAll('.phase').forEach(function(c){if(c.checked)o.push(c.value);});return o;}\n",
        "function post(payload){return fetch(ENDPOINT,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(payload)}).then(function(r){return r.json();});}\n",
        "function show(v){document.getElementById('out').textContent=JSON.stringify(v,null,2);}\n",
        "function pollStatus(id,tries){post({action:'status',task:id}).then(function(v){var c=document.getElementById('st-'+id);if(c)c.textContent=v.enriched?'enriched':'pending';show(v);if(!v.enriched&&tries>0)setTimeout(function(){pollStatus(id,tries-1);},5000);});}\n",
        "function enrichTask(id){show({enriching:id,phases:selectedPhases()});post({action:'enrich',task:id,phases:selectedPhases()}).then(function(v){show(v);pollStatus(id,36);});}\n",
        "function docTask(id){post({action:'document',task:id}).then(show);}\n"
    ));
    page.push_str("</script>\n</body></html>\n");
    page
}

fn layout_control(request: &Request, action: &str, content: &str, payload: &json::Json) -> Response {
    let layout_name = payload
        .get("layout")
        .and_then(json::Json::as_str)
        .map(str::to_string)
        .or_else(|| request.query("layout"))
        .unwrap_or_else(|| "dashboard".to_string());
    let config = tile_framework::LayoutConfig::default();
    match action {
        "save" => {
            let parsed = match json::parse(content) {
                Ok(value) => value,
                Err(error) => {
                    return Response::json(
                        400,
                        json::Json::obj([
                            ("tile", json::Json::str("layout")),
                            ("error", json::Json::str(format!("layout is not JSON: {error}"))),
                        ]),
                    )
                }
            };
            let Some(layout) = tile_framework::Layout::from_json(&parsed) else {
                return Response::json(
                    400,
                    json::Json::obj([
                        ("tile", json::Json::str("layout")),
                        ("error", json::Json::str("content is not a layout (title/base_path/slots)")),
                    ]),
                );
            };
            match tile_framework::save_layout(&config, &layout_name, &layout) {
                Ok(()) => Response::json(
                    200,
                    json::Json::obj([
                        ("tile", json::Json::str("layout")),
                        ("saved", json::Json::str(layout_name)),
                        ("slots", json::Json::Num(layout.slots.len() as f64)),
                    ]),
                ),
                Err(error) => Response::json(
                    500,
                    json::Json::obj([
                        ("tile", json::Json::str("layout")),
                        ("error", json::Json::str(format!("save layout: {error}"))),
                    ]),
                ),
            }
        }
        "render" => {
            let layout = tile_framework::load_layout(&config, &layout_name);
            let mut fragments = std::collections::BTreeMap::new();
            for slot in &layout.slots {
                let html = tile_core::render_named(&slot.tile, "", &slot.title, "/plugin/control")
                    .and_then(|value| value.get("html").and_then(json::Json::as_str).map(str::to_string))
                    .unwrap_or_default();
                fragments.insert(slot.name.clone(), html);
            }
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("layout")),
                    ("layout", json::Json::str(layout_name)),
                    ("html", json::Json::Str(layout.render(&fragments))),
                ]),
            )
        }
        _ => {
            let layout = tile_framework::load_layout(&config, &layout_name);
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("layout")),
                    ("layout", layout.to_json()),
                ]),
            )
        }
    }
}

fn shmem_control(
    request: &Request,
    state: &State,
    paste_id: &str,
    action: &str,
    content: &str,
    payload: &json::Json,
) -> Response {
    let cid = payload
        .get("cid")
        .and_then(json::Json::as_str)
        .map(str::to_string)
        .or_else(|| request.query("cid"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if paste_id.is_empty() {
                "tile/shmem".to_string()
            } else {
                paste_id.to_string()
            }
        });
    match action {
        "version" => {
            let guard = state.shmem.lock().unwrap_or_else(|e| e.into_inner());
            match tile_framework::shmem_version(&guard, &cid) {
                Some(tree) => {
                    let nodes: Vec<json::Json> = tree
                        .nodes
                        .iter()
                        .map(|node| {
                            json::Json::obj([
                                ("id", json::Json::Num(node.id as f64)),
                                (
                                    "parent_id",
                                    match node.parent_id {
                                        Some(parent) => json::Json::Num(parent as f64),
                                        None => json::Json::Null,
                                    },
                                ),
                                ("hash", json::Json::str(node.content_hash.clone())),
                            ])
                        })
                        .collect();
                    Response::json(
                        200,
                        json::Json::obj([
                            ("tile", json::Json::str("shmem")),
                            ("cid", json::Json::str(cid)),
                            ("head", json::Json::Num(tree.head as f64)),
                            ("nodes", json::Json::arr(nodes)),
                        ]),
                    )
                }
                None => Response::json(
                    404,
                    json::Json::obj([
                        ("tile", json::Json::str("shmem")),
                        ("error", json::Json::str(format!("no shmem object {cid}"))),
                    ]),
                ),
            }
        }
        _ => {
            if content.is_empty() {
                return Response::json(
                    400,
                    json::Json::obj([
                        ("tile", json::Json::str("shmem")),
                        ("error", json::Json::str("empty content")),
                    ]),
                );
            }
            let mut guard = state.shmem.lock().unwrap_or_else(|e| e.into_inner());
            let version = tile_framework::shmem_edit(&mut guard, &cid, content.as_bytes().to_vec());
            let versions = guard
                .iter()
                .find(|object| object.cid == cid)
                .map(|object| object.version_tree.nodes.len())
                .unwrap_or(0);
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("shmem")),
                    ("cid", json::Json::str(cid)),
                    ("version", json::Json::Num(version as f64)),
                    ("versions", json::Json::Num(versions as f64)),
                    ("content", json::Json::str(content)),
                ]),
            )
        }
    }
}

fn git_control(request: &Request, paste_id: &str, action: &str, content: &str, payload: &json::Json) -> Response {
    match action {
        "connect" => {
            let post = payload
                .get("post")
                .and_then(json::Json::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| paste_id.to_string());
            let commit_text = payload
                .get("commit")
                .and_then(json::Json::as_str)
                .map(str::to_string)
                .or_else(|| request.query("commit"))
                .unwrap_or_else(|| content.trim().to_string());
            if post.is_empty() || commit_text.is_empty() {
                return Response::json(
                    400,
                    json::Json::obj([
                        ("tile", json::Json::str("git")),
                        ("error", json::Json::str("connect needs a post (payload post or paste id) and a commit (payload commit or content)")),
                    ]),
                );
            }
            let git_ref = tile_framework::connect_post_to_commit(&post, &commit_text);
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("git")),
                    ("post", json::Json::str(post)),
                    ("commit", json::Json::str(git_ref.as_str())),
                    ("is_sha", json::Json::Bool(git_ref.is_sha())),
                ]),
            )
        }
        "latest" => {
            let path = payload
                .get("path")
                .and_then(json::Json::as_str)
                .map(str::to_string)
                .or_else(|| request.query("path"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| content.to_string());
            let path = if path.is_empty() { ".".to_string() } else { path };
            let commit = tile_framework::latest_commit(&path)
                .map(|git_ref| json::Json::str(git_ref.as_str().to_string()))
                .unwrap_or(json::Json::Null);
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("git")),
                    ("path", json::Json::str(path)),
                    ("commit", commit),
                ]),
            )
        }
        _ => {
            let commit = tile_framework::git_commit()
                .map(|git_ref| json::Json::str(git_ref.as_str().to_string()))
                .unwrap_or(json::Json::Null);
            Response::json(
                200,
                json::Json::obj([
                    ("tile", json::Json::str("git")),
                    ("commit", commit),
                ]),
            )
        }
    }
}

fn debug_control(action: &str) -> Response {
    match action {
        "on" => std::env::set_var("TILE_DEBUG", "1"),
        "off" => std::env::remove_var("TILE_DEBUG"),
        _ => {}
    }
    Response::json(
        200,
        json::Json::obj([
            ("tile", json::Json::str("debug")),
            ("TILE_DEBUG", json::Json::Bool(std::env::var("TILE_DEBUG").is_ok())),
            ("TILE_CORE_DEBUG", json::Json::Bool(std::env::var("TILE_CORE_DEBUG").is_ok())),
            ("ZOS_DEBUG", json::Json::Bool(std::env::var("ZOS_DEBUG").is_ok())),
        ]),
    )
}
