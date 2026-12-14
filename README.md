# tile-service

One tile plugin, delivered seven ways — all of them Rust, all of them this tree.

The plugin itself is small: given a paste body, decide whether it is a PlantUML
diagram, a Graphviz graph, a MiniZinc model, a Lean 4 proof or a Tulip graph,
and render the fragment that shows it. That logic lives once, in
`crates/tile-core`, and every other file here is a transport for it — a `.so`
the pastebin can `dlopen`, a wasm module, an FFI host, a ZOS verb table, an
HTTP service with a browser app, a systemd unit, and a p2p block router.

```
crates/tile-core            the tiles, the fragments, the JSON codec
crates/tile-plugin-cdylib   .so   tile_ping / tile_render / tile_free_result
crates/tile-plugin-wasm     .wasm tile_alloc / tile_render / tile_result_* …
crates/tile-webapp          wasm32 the browser app — the UI is Rust
crates/tile-cas             CIDv1 blocks, DAG-CBOR tree, CARv1 — the app's files
crates/tile-ffi             native dlopen host — calls the .so
crates/tile-server          HTTP: /tiles /plugin /tile /app /p2p
crates/zos-plugin           ZOS verbs: list render status serve p2p
web/                        index.html (a mount point) + app.js (the loader)
web/cas/                    build output: one file per block, named by its CID
vendor/                     wasm-bindgen and web-sys, vendored for the app
systemd/                    the unit and its env file
flake.nix                   every artifact as a store path
```

There is no JavaScript toolchain, no bundler and no `wrangler`, and no
application JavaScript anywhere: the browser UI is `crates/tile-webapp`, a Rust
crate compiled to wasm32 that builds every element on the page and wires every
button. `web/index.html` is a stylesheet and an empty `<div id="app">`;
`web/app.js` is a short loader that fetches the module's blocks and hands the
bytes to wasm-bindgen's glue.

## Build

```bash
nix develop                 # cargo + rustc + lld + wasm-bindgen + wasm-opt
./scripts/build.sh          # dist/: .so, wasm ABI, app wasm + cas/, tile-server, zos-plugin, tile-ffi
```

or, entirely through nix:

```bash
nix build .#all             # /nix/store/…-tile-service-all/{bin,lib,share}
nix build .#tile-plugin     # just the .so
nix build .#tile-plugin-wasm  # the dependency-free tile ABI module
nix build .#tile-webapp       # the app: wasm + wasm-bindgen output + web/
nix build .#checks.x86_64-linux.tests
```

There are **no external crates anywhere except the browser app**, deliberately.
The `.so`, the tile ABI module and the binaries all have to build in a chroot
with nothing but `rustc` and `lld`, and the ABI between them is a string, so
`tile-core` carries its own ~200-line JSON codec rather than serde. The app is
the exception because a browser cannot be reached from wasm without
`wasm-bindgen` (the calling convention) and `web-sys` (the DOM, generated from
Web IDL); both are vendored under `vendor/`, so the build still needs no
network and no registry, and `tile-core` stays dependency-free.

## Run

```bash
dist/tile-server serve --port 8870
# index:   http://127.0.0.1:8870/
# app:     http://127.0.0.1:8870/app/
curl -s localhost:8870/health
curl -s -X POST localhost:8870/tiles/plantuml --data-binary @diagram.puml
```

Routes: `/health`, `/api/tiles`, `/api/zos/verbs`, `/tiles`, `/tiles/<name>`,
`/plugin/<name>[/<id>]`, `/tile/<name>[/<path>]`, `/app/` + `/app/<file>`,
`/p2p/peers`, `/p2p/route/<name>`, `/p2p/block/<cid>` (GET and PUT).

`/app/` is served out of `--web DIR` (default `web/`, or `TILE_WEB_DIR`), which
is why a deployment only has to ship `tile-server` and the contents of
`result/share/tile-service/web/`: `index.html`, `app.js`, `tile_webapp.js`,
`tile_webapp_bg.wasm`, `tile_cas.js`, `app.car`, `cas/` (plus
`tile_plugin_wasm.wasm` if you also serve the raw ABI module).

## The app on the wire: optimized, and split by content

`wasm-opt -Oz` runs on the module after wasm-bindgen, so the browser downloads
the compressed-in-spirit code rather than the debug-friendly wasm-bindgen output:

| step | bytes | gzip -9 |
|---|---|---|
| `tile_webapp_bg.wasm` as wasm-bindgen wrote it | 53 795 | 23 680 |
| after `wasm-opt -Oz` | **35 089** | **17 963** |

That module is then split by `tile-cas` into 8 KiB blocks, and every block is
written under its CID:

```
web/index.html            the page (a mount point)
web/app.js                the loader
tile_cas.js               generated: the module's block list + root CID
app.car                   CARv1: root DAG-CBOR node, one node per file, chunks
cas/bafkrei…              one raw block, 8 KiB, content-addressed
```

```
root  (dag-cbor)  { name: "tile-webapp", version: 1, files: { <path>: link } }
file  (dag-cbor)  { size: N, chunks: [ link, … ] }
chunk (raw)       <= 8192 bytes, sha2-256
```

CIDs are CIDv1 (`raw` or `dag-cbor` codec, multihash sha2-256), base32. They
agree with a real IPLD implementation — the chunks of the app module are exactly
what `ipfs block put --cid-codec=raw` returns for the same bytes, and
`ipfs dag import` on `app.car` resolves the root and reports the same block
count — so the page could be loaded from any block exchange, not only from this
server. The loader fetches `module_blocks` in parallel, concatenates them, and
compiles the result with `WebAssembly`; `/app/cas/<cid>` is answered with
`Cache-Control: immutable`, so a redeploy only re-downloads the blocks that
changed.

## The two protocols it speaks

**`kant-tile/1`** — the pastebin's mount protocol. A request is one object:

```json
{"protocol":"kant-tile/1","mount":"plantuml","path":"","query":{},"body":"@startuml\nA->B\n@enduml"}
```

and the answer is `{status, content_type, headers, body}`. The `.so` accepts
that object *or* the bare paste body, because the pastebin's older `.so` loader
hands `tile_render` the body alone; the answer carries `body` for a mount and
`html`/`tile_html` for the loader that splices a fragment into a paste view.

**ZOS verbs** — `name`, `version`, `commands`, `execute(command, args) -> JSON`,
mirrored from `~/zos-server/src/traits.rs`. This plugin answers `list`,
`render`, `status`, `serve`, `p2p`, and `--verbs` prints the table
`zos_server --list` reads.

## Where this came from

The shapes are not invented here. They were read off the implementations that
already run:

| Reference | Taken from it |
|---|---|
| `~/pastebin/src/tiles.rs`, `tile_mount.rs` | the `.so` symbol trio, `kant-tile/1`, provider kinds |
| `~/pastebin/docs/TILE_MOUNT_PROTOCOL.md` | the request/response object, path-safety rule |
| `~/pastebin/src/plugin.rs` | the ZOS-compatible `Plugin` trait and refusal behaviour |
| `~/pastebin/kant-p2p-wasm/` | the wasm ABI shape and the content-addressed block store |
| `~/projects/fast/crates/tile-service` | the ZOS verb table, `serve/list/render/status` |
| `~/zos-server` | the plugin contract and layer vocabulary |

A tile spawns nothing and keeps no state: its buttons post to
`/plugin/<name>/<id>` and get a described refusal, because the process allowed
to run a tool is the pipeline API, which re-checks every id itself. The only
thing written to disk is a p2p block, and that is content.

## Deploy

```bash
./scripts/build.sh
sudo install -m 0644 systemd/tile-service.service /etc/systemd/system/
sudo install -m 0644 systemd/tile-service.env.example /etc/tile-service.env
sudo systemctl enable --now tile-service
```

See `docs/FORMS.md` for what each of the seven forms is responsible for, and
what it deliberately is not.

## Uncommitted work, reviewed and branched

The tile-framework work that lived uncommitted in the tree is reviewed in
`docs/review-uncommitted-work.md` and committed on two stacked branches:

- `feat/tile-framework` — the framework crate + control-plane tiles
- `feat/tile-framework-rebuild-enrich` — rebuild/taskenrich modules and the
  tasks control plane

`python3 scripts/build_review_tile.py` regenerates the review tile served by
the tile API at `http://127.0.0.1:18099/tiles/task-enricher-review/`.
Per-crate notes live in `crates/tile-framework/README.md`.
