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

use tile_core::{detect_answer, json, tiles, PROTOCOL, VERSION};

use http::{Request, Response};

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
}

/// Bind and serve forever. Returns only on a bind or accept error.
pub fn run(config: Config) -> std::io::Result<()> {
    let address = format!("{}:{}", config.bind, config.port);
    let listener = TcpListener::bind(&address)?;
    let state = Arc::new(State {
        p2p: p2p::Router::new(config.peers.clone(), config.blocks_dir.clone()),
        web_dir: config.web_dir.clone(),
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
        ("GET", ["tiles"]) => Response::html(200, index_page()),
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
        ("GET", ["plugin", name]) | ("POST", ["plugin", name]) => plugin(request, name, ""),
        ("GET", ["plugin", name, id]) | ("POST", ["plugin", name, id]) => plugin(request, name, id),
        ("GET", ["tile", name]) | ("POST", ["tile", name]) => mount(request, name, ""),
        ("GET", ["tile", name, ..]) | ("POST", ["tile", name, ..]) => {
            let rest = segments[2..].join("/");
            mount(request, name, &rest)
        }
        ("GET", ["p2p", "peers"]) => Response::json(200, state.p2p.peers_json()),
        ("POST", ["p2p", "peers"]) => state.p2p.add_peer(request),
        ("GET", ["p2p", "route", name]) => state.p2p.route(name),
        ("GET", ["p2p", "block", cid]) => state.p2p.get_block(cid),
        ("PUT", ["p2p", "block", cid]) => state.p2p.put_block(cid, request),
        ("GET", []) => Response::html(200, index_page()),
        _ => Response::text(404, format!("no route: {} {}", request.method, request.path)),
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

/// The ZOS verb table, identical in shape to `~/zos-server`'s registry export,
/// so this service describes itself without zos-server running.
fn zos_verbs() -> json::Json {
    let verbs: Vec<json::Json> = ["list", "render", "status", "serve", "p2p"]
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
    let html = tiles::render_fragment(spec, &body, &title, &endpoint);
    let paste_label = if paste_id.is_empty() { "-" } else { paste_id.as_str() };
    Response::html(200, html)
        .with_header("x-tile", spec.name)
        .with_header("x-tile-paste-id", paste_label)
}

/// `POST /plugin/<name>[/<id>]` — the action a fragment's button posts.
fn plugin(request: &Request, name: &str, paste_id: &str) -> Response {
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
<h1>🧩 tile-service</h1>
<p>Every tile here is one fragment, served by the same <code>tile-core</code> that
the <code>.so</code> and the wasm module load.</p>
<table>{rows}</table>
<p class="api"><a href="/app/">/app/</a> · <a href="/api/tiles">/api/tiles</a> ·
<a href="/api/zos/verbs">/api/zos/verbs</a> · <a href="/health">/health</a> ·
<a href="/p2p/peers">/p2p/peers</a> · <a href="/p2p/route/tiles">/p2p/route/tiles</a></p>
</body></html>"#
    )
}
