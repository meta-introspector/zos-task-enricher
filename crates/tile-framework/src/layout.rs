//! Editable page layouts: a page is a JSON configuration that references tiles,
//! and tiles can be added/removed/reordered via tile POST handlers.
//!
//! The layout itself is addressable as a tile (`tiles/config`) so it can be
//! edited through the same interface as any other tile content.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use tile_core::json::{Json, parse};

/// A page layout: an ordered list of tile slots plus page-level metadata.
#[derive(Clone, Debug)]
pub struct Layout {
    pub title: String,
    pub base_path: String,
    pub slots: Vec<LayoutSlot>,
}

/// A single tile slot inside a page layout.
#[derive(Clone, Debug)]
pub struct LayoutSlot {
    pub name: String,
    pub title: String,
    pub tile: String,
    pub editable: bool,
}

/// Configuration loaded from disk (or embedded default).
#[derive(Clone, Debug)]
pub struct LayoutConfig {
    pub default_layout: Layout,
    pub layouts_dir: PathBuf,
}

impl Layout {
    /// Create a new empty layout.
    pub fn new(title: &str, base_path: &str) -> Self {
        Layout {
            title: title.to_string(),
            base_path: base_path.to_string(),
            slots: Vec::new(),
        }
    }

    /// Add a tile slot to this layout.
    pub fn add_slot(&mut self, tile: &str, title: &str, editable: bool) {
        self.slots.push(LayoutSlot {
            name: format!("slot-{}", self.slots.len() + 1),
            title: title.to_string(),
            tile: tile.to_string(),
            editable,
        });
    }

    /// Render the layout as an HTML page with each slot as a tile fragment.
    pub fn render(&self, fragments: &BTreeMap<String, String>) -> String {
        let mut out = String::new();
        out.push_str("<!DOCTYPE html>\n<html>\n<head>\n");
        out.push_str(&format!("<title>{}</title>\n", self.title));
        out.push_str(
            "<style>\nbody { font-family: system-ui, sans-serif; margin: 2rem; }\n.tile { border: 1px solid #ccc; margin: 1rem 0; padding: 1rem; border-radius: 6px; }\n.tile-header { font-size: 1.25rem; margin-bottom: 0.5rem; }\n.tile-source { font-family: monospace; white-space: pre-wrap; background: #f5f5f5; padding: 0.5rem; }\nbutton { cursor: pointer; padding: 0.5rem 1rem; }\n.editable { border-left: 4px solid #4caf50; }\n</style>\n",
        );
        out.push_str("</head>\n<body>\n");
        out.push_str(&format!("<h1>{}</h1>\n", self.title));
        for slot in &self.slots {
            let fragment = fragments.get(&slot.name).map(String::as_str).unwrap_or("");
            out.push_str(&format!(
                "<div class=\"tile {}\" data-tile=\"{}\" data-slot=\"{}\">\n",
                if slot.editable { "editable" } else { "" },
                slot.tile, slot.name
            ));
            out.push_str(&format!("<div class=\"tile-header\">{}</div>\n", slot.title));
            out.push_str(&format!("<div class=\"tile-source\">{}</div>\n", fragment));
            if slot.editable {
                out.push_str(
                    "<button onclick=\"editTile(this)\">✏️ Edit Tile</button>\n"
                );
            }
            out.push_str("</div>\n");
        }
        out.push_str("</body>\n</html>\n");
        out
    }

    /// Serialize this layout to JSON using tile_core's Json.
    pub fn to_json(&self) -> Json {
        let slots: Vec<Json> = self.slots.iter().map(|s| {
            Json::obj([
                ("name", Json::str(&s.name)),
                ("title", Json::str(&s.title)),
                ("tile", Json::str(&s.tile)),
                ("editable", Json::Bool(s.editable)),
            ])
        }).collect();
        Json::obj([
            ("title", Json::str(&self.title)),
            ("base_path", Json::str(&self.base_path)),
            ("slots", Json::arr(slots)),
        ])
    }

    /// Deserialize from tile_core Json.
    pub fn from_json(j: &Json) -> Option<Self> {
        let title = j.get("title").and_then(|v| v.as_str())?.to_string();
        let base_path = j.get("base_path").and_then(|v| v.as_str())?.to_string();
        let mut slots = Vec::new();
        if let Some(arr) = j.get("slots").and_then(|v| v.as_arr()) {
            for item in arr {
                let name = item.get("name").and_then(|v| v.as_str())?.to_string();
                let title = item.get("title").and_then(|v| v.as_str())?.to_string();
                let tile = item.get("tile").and_then(|v| v.as_str())?.to_string();
                let editable = item.get("editable").and_then(|v| v.as_bool()).unwrap_or(false);
                slots.push(LayoutSlot { name, title, tile, editable });
            }
        }
        Some(Layout { title, base_path, slots })
    }
}

impl Default for LayoutConfig {
    fn default() -> Self {
        LayoutConfig {
            default_layout: {
                let mut l = Layout::new("Tile Dashboard", "/");
                l.add_slot("config", "ZOS Configuration", true);
                l.add_slot("telemetry", "Telemetry Dashboard", true);
                l.add_slot("visualize", "Visualization", true);
                l.add_slot("model", "Model Results", true);
                l
            },
            layouts_dir: PathBuf::from("layouts"),
        }
    }
}

/// Load a layout by name from `layouts_dir/<name>.json`, falling back to the
/// default layout if the file does not exist.
pub fn load_layout(config: &LayoutConfig, name: &str) -> Layout {
    let path = config.layouts_dir.join(format!("{name}.json"));
    if let Ok(text) = fs::read_to_string(&path) {
        if let Ok(j) = parse(&text) {
            if let Some(layout) = Layout::from_json(&j) {
                return layout;
            }
        }
    }
    config.default_layout.clone()
}

/// Save a layout to `layouts_dir/<name>.json`.
pub fn save_layout(config: &LayoutConfig, name: &str, layout: &Layout) -> std::io::Result<()> {
    fs::create_dir_all(&config.layouts_dir)?;
    let path = config.layouts_dir.join(format!("{name}.json"));
    let text = layout.to_json().dump();
    fs::write(&path, text)
}
