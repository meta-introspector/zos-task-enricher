//! The tiles: what a paste body is, and the fragment it becomes.
//!
//! This is the whole of the plugin — the five kinds the pastebin detects
//! (PlantUML, Graphviz DOT, MiniZinc, Lean 4, Tulip). Everything else in this
//! workspace is a transport for this file: a `.so`, a wasm module, an FFI
//! caller, a ZOS verb, an HTTP service, a systemd unit, a browser page, a p2p
//! block. Adding a tile is one row in [`TILES`].

use crate::json::Json;

pub struct TileSpec {
    pub name: &'static str,
    pub icon: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    /// MIME types the tile claims, checked first.
    pub mimes: &'static [&'static str],
    /// Extensions of the paste title, checked second.
    pub extensions: &'static [&'static str],
    /// Content prefixes, checked third.
    pub prefixes: &'static [&'static str],
    /// Content substrings, checked last.
    pub contains: &'static [&'static str],
    /// The button's verb, and the JS function the fragment calls.
    pub action: &'static str,
    pub js: &'static str,
}

pub const TILES: &[TileSpec] = &[
    TileSpec {
        name: "plantuml",
        icon: "📐",
        version: "0.1.0",
        description: "PlantUML sequence/class/component diagrams.",
        mimes: &["text/vnd.plantuml"],
        extensions: &[".puml", ".plantuml", ".pu"],
        prefixes: &["@startuml", "@startdot"],
        contains: &[],
        action: "render",
        js: "renderPlantUML",
    },
    TileSpec {
        name: "graphviz",
        icon: "📊",
        version: "0.1.0",
        description: "Graphviz DOT graphs.",
        mimes: &["text/vnd.graphviz"],
        extensions: &[".dot", ".gv"],
        prefixes: &["digraph", "graph "],
        contains: &["->"],
        action: "render",
        js: "renderGraphViz",
    },
    TileSpec {
        name: "minizinc",
        icon: "🧮",
        version: "0.1.0",
        description: "MiniZinc constraint models.",
        mimes: &["text/x-minizinc"],
        extensions: &[".mzn", ".dzn"],
        prefixes: &[],
        contains: &["constraint ", "solve satisfy", "solve minimize", "solve maximize"],
        action: "solve",
        js: "solveMiniZinc",
    },
    TileSpec {
        name: "lean",
        icon: "🏛️",
        version: "0.1.0",
        description: "Lean 4 theorems and definitions.",
        mimes: &["text/x-lean"],
        extensions: &[".lean"],
        prefixes: &["theorem", "lemma", "def ", "import Mathlib"],
        contains: &["by\n", ":= by"],
        action: "verify",
        js: "verifyLean",
    },
    TileSpec {
        name: "tulip",
        icon: "🔗",
        version: "0.1.0",
        description: "Tulip (.tlp) graph files.",
        mimes: &["text/x-tulip"],
        extensions: &[".tlp"],
        prefixes: &["(nodes ", "(TLP"],
        contains: &["(edges "],
        action: "analyze",
        js: "analyzeTulip",
    },
];

pub fn by_name(name: &str) -> Option<&'static TileSpec> {
    TILES.iter().find(|t| t.name == name)
}

/// Detection in the order the pastebin documents it: MIME, then the title's
/// extension, then a content prefix, then a substring. First match wins, so a
/// `.lean` file that also mentions `constraint` stays Lean.
pub fn detect(title: &str, mime: &str, content: &str) -> Option<&'static TileSpec> {
    let mime = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !mime.is_empty() {
        if let Some(t) = TILES.iter().find(|t| t.mimes.iter().any(|m| *m == mime)) {
            return Some(t);
        }
    }

    let lowered = title.to_ascii_lowercase();
    if let Some(t) = TILES
        .iter()
        .find(|t| t.extensions.iter().any(|ext| lowered.ends_with(ext)))
    {
        return Some(t);
    }

    let head = content.trim_start();
    if let Some(t) = TILES
        .iter()
        .find(|t| t.prefixes.iter().any(|p| head.starts_with(p)))
    {
        return Some(t);
    }

    TILES
        .iter()
        .find(|t| t.contains.iter().any(|needle| content.contains(needle)))
}

pub fn manifest() -> Json {
    let rows: Vec<Json> = TILES
        .iter()
        .map(|t| {
            Json::obj([
                ("name", Json::str(t.name)),
                ("icon", Json::str(t.icon)),
                ("version", Json::str(t.version)),
                ("description", Json::str(t.description)),
                ("action", Json::str(t.action)),
                ("mimes", Json::arr(t.mimes.iter().map(|m| Json::str(*m)).collect())),
                (
                    "extensions",
                    Json::arr(t.extensions.iter().map(|e| Json::str(*e)).collect()),
                ),
            ])
        })
        .collect();
    Json::obj([
        ("protocol", Json::str(crate::PROTOCOL)),
        ("tiles", Json::arr(rows)),
        ("count", Json::Num(TILES.len() as f64)),
    ])
}

/// The fragment a paste view splices in.
///
/// `endpoint` is where the button posts (`<base>/plugin/<name>`). It is passed
/// in rather than built here because the same tile is served on loopback, behind
/// an nginx prefix, and from a Worker at a different origin.
pub fn render_fragment(spec: &'static TileSpec, content: &str, title: &str, endpoint: &str) -> String {
    let name = spec.name;
    let js = spec.js;
    format!(
        r#"<div class="tile" data-tile="{name}" data-title="{title_attr}" data-endpoint="{endpoint}">
<h3>{icon} {name}: {title_text}</h3>
<pre class="tile-source">{source}</pre>
<button type="button" class="tile-run" onclick="{js}(this)">▶ {action}</button>
<div class="tile-output" aria-live="polite"></div>
<script>
(function () {{
  if (window.tileRun) return;
  window.tileRun = function (btn, action) {{
    var tile = btn.closest('.tile');
    var out = tile.querySelector('.tile-output');
    var payload = {{
      action: action,
      title: tile.getAttribute('data-title') || '',
      content: tile.querySelector('.tile-source').textContent
    }};
    btn.disabled = true;
    out.textContent = '⏳ ' + action;
    fetch(tile.getAttribute('data-endpoint'), {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify(payload)
    }}).then(function (r) {{ return r.text(); }})
      .then(function (t) {{ out.textContent = t; }})
      .catch(function (e) {{ out.textContent = '❌ ' + e; }})
      .then(function () {{ btn.disabled = false; }});
  }};
}})();
</script>
</div>"#,
        icon = spec.icon,
        title_attr = html_escape(title),
        title_text = html_escape(if title.is_empty() { name } else { title }),
        source = html_escape(content),
        action = spec.action,
    )
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_by_extension_mime_and_content() {
        assert_eq!(detect("a.puml", "", "").unwrap().name, "plantuml");
        assert_eq!(detect("x", "text/x-minizinc", "").unwrap().name, "minizinc");
        assert_eq!(detect("x", "", "digraph G {}").unwrap().name, "graphviz");
        assert_eq!(detect("x", "", "theorem t : True := trivial").unwrap().name, "lean");
        assert_eq!(detect("x", "", "(nodes 0 1)").unwrap().name, "tulip");
        assert_eq!(
            detect("x", "", "int: n;\nconstraint n > 0;\nsolve satisfy;").unwrap().name,
            "minizinc"
        );
    }

    #[test]
    fn detects_nothing_for_plain_text() {
        assert!(detect("notes.txt", "text/plain", "hello there").is_none());
    }

    #[test]
    fn extension_wins_over_content() {
        assert_eq!(
            detect("model.mzn", "", "theorem x : True").unwrap().name,
            "minizinc"
        );
    }

    #[test]
    fn fragment_is_escaped_and_carries_its_endpoint() {
        let spec = by_name("plantuml").unwrap();
        let html = render_fragment(spec, "@startuml\nA < B\n@enduml", "a<b>.puml", "/base/plugin/plantuml");
        assert!(html.contains("A &lt; B"), "{html}");
        assert!(html.contains("data-endpoint=\"/base/plugin/plantuml\""));
        assert!(html.contains("renderPlantUML(this)"));
        assert!(html.contains(r#"<h3>📐 plantuml: a&lt;b&gt;.puml</h3>"#));
    }

    #[test]
    fn manifest_names_every_tile() {
        let m = manifest();
        assert_eq!(m.get("count").unwrap().as_f64(), Some(5.0));
        assert_eq!(m.get("protocol").unwrap().as_str(), Some("kant-tile/1"));
    }
}
