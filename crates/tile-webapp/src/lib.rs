//! The browser app, in Rust.
//!
//! `web/index.html` is a mount point: a stylesheet, an empty `<div id="app">`
//! and one `<script type="module">` that loads the wasm-bindgen glue. Every
//! element on the page — the heading, the paste box, the tile buttons, the
//! status line, the fragment — is created here by [`start`], and every
//! behaviour is a Rust closure. There is no application JavaScript left to
//! drift away from [`tile_core`]: the page calls exactly the same
//! `detect`/`render_fragment` the `.so`, the wasm ABI and `tile-server` call.
//!
//! Rendering is DOM construction, not a canvas, so the app stays a tile
//! renderer seen through a second transport rather than a second renderer.

use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlTextAreaElement, Window};

use tile_core::tiles;

/// The element `index.html` leaves for this module to fill.
const MOUNT: &str = "app";
const DEFAULT_BODY: &str = "@startuml\nAlice -> Bob: hello\nBob --> Alice: hi\n@enduml";
/// Detection follows typing, so it is debounced instead of run per keystroke.
const DETECT_DELAY_MS: i32 = 150;

fn element(document: &Document, tag: &str) -> Element {
    document
        .create_element(tag)
        .expect("the document creates every element the app needs")
}

fn text_element(document: &Document, tag: &str, text: &str) -> Element {
    let node = element(document, tag);
    node.set_text_content(Some(text));
    node
}

struct App {
    window: Window,
    body: HtmlTextAreaElement,
    badge: Element,
    message: Element,
    out: Element,
    /// The pending debounce timer, so a newer keystroke can cancel it.
    pending: Cell<Option<i32>>,
}

impl App {
    /// `detect` over the paste body, with no title and no MIME type — the same
    /// inference a paste of unknown type gets.
    fn detect(&self) {
        let body = self.body.value();
        match tiles::detect("", "", &body) {
            Some(spec) => {
                let fragment = tiles::render_fragment(
                    spec,
                    &body,
                    spec.name,
                    &format!("/plugin/{}", spec.name),
                );
                self.show_badge(spec.name);
                self.message.set_text_content(Some(&format!(
                    " {} {} — detected, {} byte fragment",
                    spec.icon,
                    spec.version,
                    fragment.len()
                )));
            }
            None => {
                self.badge.set_text_content(Some(""));
                self.badge.set_class_name("badge hidden");
                self.message
                    .set_text_content(Some("no tile detected for this text"));
            }
        }
    }

    /// `render <tile>` for the button that was pressed. A tile renders whether
    /// or not detection agrees, which is the same rule `respond` follows for an
    /// envelope that names its tile.
    fn render(&self, name: &str) {
        let Some(spec) = tiles::by_name(name) else {
            self.message
                .set_text_content(Some(&format!(" no tile named {name}")));
            return;
        };
        let body = self.body.value();
        let title = format!("{name}.txt");
        let fragment =
            tiles::render_fragment(spec, &body, &title, &format!("/plugin/{name}"));
        self.show_badge(spec.name);
        self.message.set_text_content(Some(&format!(
            " {} {} — rendered, {} byte fragment",
            spec.icon,
            spec.version,
            fragment.len()
        )));
        self.out.set_text_content(Some(&fragment));
    }

    fn show_badge(&self, name: &str) {
        self.badge.set_text_content(Some(name));
        self.badge.set_class_name("badge");
    }
}

fn schedule_detect(app: &Rc<App>) {
    if let Some(handle) = app.pending.replace(None) {
        app.window.clear_timeout_with_handle(handle);
    }
    let later = Rc::clone(app);
    let callback = Closure::<dyn FnMut()>::new(move || {
        later.pending.set(None);
        later.detect();
    });
    if let Ok(handle) = app.window.set_timeout_with_callback_and_timeout_and_arguments_0(
        callback.as_ref().unchecked_ref(),
        DETECT_DELAY_MS,
    ) {
        app.pending.set(Some(handle));
    }
    // The timer owns the closure until it fires; the browser drops a fired
    // timer, so the closure is the only reference and `forget` leaks nothing
    // that outlives the page.
    callback.forget();
}

/// The module's entry point. `#[wasm_bindgen(start)]` means the glue calls it
/// as soon as the module is instantiated, so the page's one line of JavaScript
/// is `import init from "./tile_webapp.js"; init();`.
#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let mount = document
        .get_element_by_id(MOUNT)
        .ok_or_else(|| JsValue::from_str("the page has no #app to mount into"))?;
    mount.set_inner_html("");

    let heading = text_element(&document, "h1", "🧩 tile-service");
    let lede = text_element(
        &document,
        "p",
        "This page is built by the wasm module beside it — the heading, the box, \
         the buttons and this line are Rust. Detection follows the text; a button \
         renders the tile you name, out of the same tile-core the .so exports.",
    );
    lede.set_class_name("lede");

    let body: HtmlTextAreaElement = element(&document, "textarea").dyn_into()?;
    body.set_id("body");
    body.set_value(DEFAULT_BODY);
    body.set_attribute("spellcheck", "false")?;

    let row = element(&document, "div");
    row.set_class_name("row");

    let status = element(&document, "p");
    status.set_id("status");
    let badge = element(&document, "span");
    badge.set_class_name("badge hidden");
    let message = text_element(&document, "span", " starting wasm…");
    status.append_child(&badge)?;
    status.append_child(&message)?;

    let out = element(&document, "pre");
    out.set_id("out");

    for node in [
        heading.as_ref(),
        lede.as_ref(),
        body.as_ref(),
        row.as_ref(),
        status.as_ref(),
        out.as_ref(),
    ] {
        mount.append_child(node)?;
    }

    let app = Rc::new(App {
        window,
        body,
        badge,
        message,
        out,
        pending: Cell::new(None),
    });

    for tile in tiles::TILES {
        let name = tile.name;
        let button = text_element(&document, "button", &format!("{} {name}", tile.icon));
        button.set_attribute("data-tile", name)?;
        let app = Rc::clone(&app);
        let click = Closure::<dyn FnMut()>::new(move || app.render(name));
        button.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
        click.forget();
        row.append_child(&button)?;
    }

    let typed = Rc::clone(&app);
    let input = Closure::<dyn FnMut()>::new(move || schedule_detect(&typed));
    app.body
        .add_event_listener_with_callback("input", input.as_ref().unchecked_ref())?;
    input.forget();

    // The paste box already holds a diagram, so the badge is live before the
    // first keystroke.
    app.detect();
    Ok(())
}
