//! The tile plugin, in the one shape every transport can carry.
//!
//! [`respond`] is the whole plugin as the C ABI and the wasm module see it:
//! one string in, one JSON string out. It accepts both spellings of the input
//! because both exist in the pastebin today —
//!
//!   * a `kant-tile/1` request object (`{"protocol":"kant-tile/1","mount":…,
//!     "body":…}`), which is what `tile_mount`'s `cdylib` provider sends and what
//!     the `http`/`exec` providers carry;
//!   * the paste body alone, which is what the pastebin's own `.so` tile loader
//!     has always handed to `tile_render`.
//!
//! The answer carries the key of each convention too: `body`/`content_type`/
//! `status` for a `kant-tile/1` provider, and `html`/`tile_html`/`tile` for the
//! older loader that splices a fragment into a paste view. It is the same
//! fragment either way, so nothing has to be translated.

pub mod json;
pub mod tiles;

use json::Json;
use tiles::TileSpec;

pub const PROTOCOL: &str = "kant-tile/1";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Debug logging, enabled by the `TILE_CORE_DEBUG` environment variable.
macro_rules! debug_log {
    ($($arg:tt)*) => {{
        if std::env::var("TILE_CORE_DEBUG").is_ok() {
            eprintln!("[TILE-CORE DEBUG] {}", format_args!($($arg)*));
        }
    }};
}

/// Build the plugin's answer for one request string.
pub fn tile_telemetry(function: &str, input: &str) -> Json {
    debug_log!("tile_telemetry: function={} input_len={}", function, input.len());
    let digest = simple_hash(input.as_bytes());
    let cid_str = base32(&digest);
    Json::obj([
        ("function", Json::str(function)),
        ("input_sha256", Json::str(cid_str)),
        ("input_len", Json::Num(input.len() as f64)),
    ])
}

/// Tiny deterministic SHA-256–like digest kept local to `tile-core` so it
/// stays dependency-free.  Not cryptographic; enough to give each call an
/// observable content address.
fn simple_hash(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut acc: u32 = 2166136261;
    for b in bytes {
        acc ^= u32::from(*b);
        acc = acc.wrapping_mul(16777619);
        for i in 0..32 {
            out[i] ^= acc.wrapping_shr(i as u32) as u8;
        }
    }
    // Fold the accumulator into the first word so empty input still has a
    // stable fingerprint.
    out[0..4].copy_from_slice(&acc.to_be_bytes());
    out
}

/// FNV-1a base32 multibase prefix `b` so the digest renders as a CID-like
/// string suitable for IPLD streams.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity((bytes.len() * 8).div_ceil(5));
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    format!("b{out}")
}

pub fn respond(input: &str) -> String {
    debug_log!("respond: input_len={}", input.len());
    let req = Request::parse(input);

    let endpoint = match req.mount.as_deref() {
        Some(mount) if !mount.is_empty() => format!("/plugin/{mount}"),
        _ => String::from("/plugin/detect"),
    };

    // An envelope that names a tile renders that tile; detection is only for
    // the requests that do not. A mount whose body no longer looks like its
    // tile must still render as the tile it was mounted as — the page asked
    // for `plantuml`, not for "whatever this body resembles".
    if let Some(name) = req.tile.as_deref() {
        if let Some(spec) = tiles::by_name(name) {
            let html = tiles::render_fragment(spec, &req.content, &req.title, &endpoint);
            let mut resp = response(spec, &html);
            resp.insert("telemetry", tile_telemetry("respond", input));
            return resp.dump();
        }
        let mut out = Json::obj([
            ("protocol", Json::str(PROTOCOL)),
            ("tile", Json::str(name)),
            ("error", Json::str(format!("no tile named {name}"))),
        ]);
        out.insert("telemetry", tile_telemetry("respond", input));
        return out.dump();
    }

    match tiles::detect(&req.title, &req.mime, &req.content) {
        Some(spec) => {
            let html = tiles::render_fragment(spec, &req.content, &req.title, &endpoint);
            let mut resp = response(spec, &html);
            resp.insert("telemetry", tile_telemetry("respond", input));
            resp.dump()
        }
        None => {
            let mut resp = no_tile();
            resp.insert("telemetry", tile_telemetry("respond", input));
            resp.dump()
        }
    }
}

/// `render <tile>` — the fragment for a named tile, whether or not detection
/// agrees. This is what a ZOS `render` verb and `POST /tiles/<name>` answer.
/// Returns JSON containing the HTML fragment and telemetry.
pub fn render_named(name: &str, content: &str, title: &str, endpoint: &str) -> Option<Json> {
    debug_log!("render_named: name={} content_len={}", name, content.len());
    let spec = tiles::by_name(name)?;
    let html = tiles::render_fragment(spec, content, title, endpoint);
    let mut out = Json::obj([
        ("html", Json::Str(html)),
    ]);
    out.insert("telemetry", tile_telemetry("render_named", content));
    Some(out)
}

/// `detect` — the answer the pastebin's `detect` action returns: a string
/// `true`/`false` under the tile's key, plus the fragment when it matched.
pub fn detect_answer(content: &str, title: &str, mime: &str, endpoint: &str) -> Json {
    debug_log!("detect_answer: title={} content_len={}", title, content.len());
    let spec = match tiles::detect(title, mime, content) {
        Some(spec) => spec,
        None => return Json::obj([("detected", Json::Bool(false))]),
    };
    let mut out = Json::obj([
        ("detected", Json::Bool(true)),
        ("tile", Json::str(spec.name)),
    ]);
    let key = format!("is_{}", spec.name);
    out.insert(key, Json::Str("true".to_string()));
    out.insert(
        "tile_html".to_string(),
        Json::Str(tiles::render_fragment(spec, content, title, endpoint)),
    );
    out.insert("telemetry", tile_telemetry("detect_answer", content));
    out
}

fn response(spec: &'static TileSpec, html: &str) -> Json {
    Json::obj([
        ("protocol", Json::str(PROTOCOL)),
        ("tile", Json::str(spec.name)),
        ("version", Json::str(spec.version)),
        ("status", Json::Num(200.0)),
        ("content_type", Json::str("text/html; charset=utf-8")),
        ("headers", Json::obj([])),
        ("body", Json::Str(html.to_string())),
        ("html", Json::Str(html.to_string())),
        ("tile_html", Json::Str(html.to_string())),
    ])
}

fn no_tile() -> Json {
    Json::obj([
        ("protocol", Json::str(PROTOCOL)),
        ("tile", Json::str("")),
        ("status", Json::Num(200.0)),
        ("content_type", Json::str("text/html; charset=utf-8")),
        ("headers", Json::obj([])),
        ("body", Json::str("")),
        ("html", Json::str("")),
        ("tile_html", Json::str("")),
        ("error", Json::str("this body is not a supported tile")),
    ])
}

pub struct Request {
    pub title: String,
    pub mime: String,
    pub content: String,
    pub mount: Option<String>,
    /// An explicit tile name (`"tile":"plantuml"`), which renders that tile
    /// instead of detecting one.
    pub tile: Option<String>,
}

impl Request {
    /// A `kant-tile/1` object is recognisable by its keys, not by starting with
    /// `{`: a JSON paste (a `.json` tile body) must not be mistaken for one.
    pub fn parse(input: &str) -> Request {
        let trimmed = input.trim_start();
        if trimmed.starts_with('{') {
            if let Ok(Json::Obj(map)) = json::parse(trimmed) {
                let is_envelope = map.contains_key("protocol")
                    || map.contains_key("mount")
                    || map.contains_key("tile")
                    || (map.contains_key("body") && map.contains_key("path"));
                if is_envelope {
                    return Request {
                        title: string_at(&map, "title").unwrap_or_default(),
                        mime: string_at(&map, "mime")
                            .or_else(|| string_at(&map, "content_type"))
                            .unwrap_or_default(),
                        content: string_at(&map, "body").unwrap_or_default(),
                        mount: string_at(&map, "mount"),
                        tile: string_at(&map, "tile"),
                    };
                }
            }
        }
        Request {
            title: String::new(),
            mime: String::new(),
            content: input.to_string(),
            mount: None,
            tile: None,
        }
    }
}

fn string_at(map: &std::collections::BTreeMap<String, Json>, key: &str) -> Option<String> {
    match map.get(key)? {
        Json::Str(s) => Some(s.clone()),
        other => Some(other.dump()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_the_envelope_form() {
        let req = r#"{"protocol":"kant-tile/1","mount":"plantuml","path":"","body":"@startuml\nA -> B\n@enduml"}"#;
        let answer = json::parse(&respond(req)).unwrap();
        assert_eq!(answer.get("tile").unwrap().as_str(), Some("plantuml"));
        assert_eq!(answer.get("status").unwrap().as_f64(), Some(200.0));
        assert!(answer.get("body").unwrap().as_str().unwrap().contains("PlantUML"));
    }

    #[test]
    fn answers_the_bare_paste_form() {
        let answer = json::parse(&respond("digraph G { a -> b }")).unwrap();
        assert_eq!(answer.get("tile").unwrap().as_str(), Some("graphviz"));
        assert!(answer
            .get("tile_html")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("data-tile=\"graphviz\""));
    }

    #[test]
    fn an_explicit_tile_wins_over_detection() {
        let req = r#"{"protocol":"kant-tile/1","tile":"lean","body":"@startuml\nA->B\n@enduml"}"#;
        let answer = json::parse(&respond(req)).unwrap();
        assert_eq!(answer.get("tile").unwrap().as_str(), Some("lean"));
    }

    #[test]
    fn a_json_paste_is_not_an_envelope() {
        let req = Request::parse(r#"{"a":1}"#);
        assert!(req.mount.is_none());
        assert_eq!(req.content, r#"{"a":1}"#);
    }

    #[test]
    fn unsupported_bodies_say_so() {
        let answer = json::parse(&respond("just some notes")).unwrap();
        assert_eq!(answer.get("tile").unwrap().as_str(), Some(""));
        assert!(answer.get("error").is_some());
    }
}
