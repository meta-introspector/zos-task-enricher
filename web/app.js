// The loader, and the only JavaScript in the app.
//
// A wasm module cannot be fetched and instantiated by the page itself, so this
// fetches the module's blocks, concatenates them, and hands the bytes to
// wasm-bindgen's init; `#[wasm_bindgen(start)]` in `crates/tile-webapp/src/lib.rs`
// then builds the whole UI.
//
// The module does not ship as one file: `tile-cas` split it into 8 KiB raw IPLD
// blocks, each stored under its CID in `cas/` and linked from `app.car`. The
// block list is generated data (`tile_cas.js`), not logic — every file fetched
// here is immutable, so a redeploy only re-downloads the blocks that changed.
import init from "./tile_webapp.js";
import { module_blocks, module_size } from "./tile_cas.js";

const parts = await Promise.all(
  module_blocks.map((cid) => fetch(`./cas/${cid}`).then((answer) => answer.arrayBuffer())),
);
const bytes = new Uint8Array(module_size);
let offset = 0;
for (const part of parts) {
  bytes.set(new Uint8Array(part), offset);
  offset += part.byteLength;
}

await init(bytes);
