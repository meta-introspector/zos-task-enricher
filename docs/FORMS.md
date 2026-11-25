# The seven forms

The plugin is `crates/tile-core`. Everything below is how the same fragment
reaches a caller; none of them re-implements a tile, and all of them are Rust in
this tree — the browser app is a Rust crate compiled to wasm, with no
JS toolchain in between.

| # | Form | Artifact | Entry point |
|---|---|---|---|
| 1 | `.so` | `libtile_plugin.so` | `tile_ping`, `tile_render`, `tile_free_result` |
| 2 | `.wasm` | `tile_plugin_wasm.wasm` | `tile_alloc`, `tile_render`, `tile_result_ptr/len`, `tile_free_result` |
| 3 | FFI | `tile-ffi` | `dlopen` + the three `.so` symbols |
| 4 | ZOS plugin | `zos-plugin` | `list`, `render`, `status`, `serve`, `p2p` |
| 5 | web tile server | `tile-server` + `tile-webapp` | `/tiles`, `/plugin`, `/tile`, `/app/`, `/api/*` |
| 6 | systemd service | `systemd/tile-service.service` | `tile-server serve` under DynamicUser |
| 7 | p2p router | `tile-server` `/p2p/*` | peer table, block store, 307 route |

## 1 — the `.so` the pastebin dlopens

```bash
cargo build --release -p tile-plugin-cdylib
# → target/release/libtile_plugin.so
```

The ABI is the one both pastebin loaders look for:

```
tile_ping()             -> i32     1 = alive
tile_render(input)      -> char*   JSON, free with tile_free_result
tile_free_result(ptr)   -> void
tile_version()          -> char*   (extra, harmless to old loaders)
```

A library missing `tile_free_result` is refused by the host, because the answer
would leak on every render — which is why this one exports it and tests the
free path (`tile-plugin-wasm` runs the same sequence on the host target).

`tile_render` accepts a `kant-tile/1` request object **or** a bare paste body.
The old loader sends the body; `tile_mount`'s `cdylib` provider sends the
object. The answer carries both spellings (`body` + `html`/`tile_html`), so a
tile drops into either host unchanged.

## 2 — the wasm module

```bash
cargo build --release --target wasm32-unknown-unknown -p tile-plugin-wasm
```

No wasm-bindgen, no imports, `memory` exported:

```
tile_ping() -> i32
tile_alloc(len) -> ptr            caller writes its request here
tile_render(ptr, len) -> i32      0 ok
tile_result_ptr() / tile_result_len()
tile_free_result(ptr)
tile_free(ptr, len)
tile_manifest() -> i32            the manifest, through the result buffer
```

Strings travel as pointer/length pairs, so any host can call it with no
generated glue — `dist/tile_plugin_wasm.wasm` is the module to hand a host that
has no JavaScript bridge at all.

## 2b — the browser app

```bash
cargo build --release --target wasm32-unknown-unknown -p tile-webapp
wasm-bindgen --target web --no-typescript --out-dir web --out-name tile_webapp \
  target/wasm32-unknown-unknown/release/tile_webapp.wasm
```

The app is Rust, not the ABI module: it links `tile-core` directly and calls
`detect` / `render_fragment`, then builds the heading, the paste box, the tile
buttons, the status line and the fragment as DOM nodes. `web/index.html` holds
the stylesheet and an empty `<div id="app">`; `web/app.js` is
`import init; init();` and nothing else. `wasm-bindgen` and `web-sys` are the
only dependencies in the workspace, vendored in `vendor/` so nothing is fetched.

FerroUI — the recent-star cross-platform Rust UI framework — also targets the
browser, but through `wasm32-unknown-emscripten` with an Emscripten SDK and a
Skia build; this host has neither, and a plugin host is the wrong place for that
toolchain. The DOM is the surface a tile fragment needs anyway.

## 3 — the FFI host

```bash
dist/tile-ffi dist/libtile_plugin.so diagram.puml
echo '@startuml
A -> B
@enduml' | dist/tile-ffi dist/libtile_plugin.so -
```

Declares `dlopen`/`dlsym`/`dlclose`/`dlerror` itself (no `libc` crate), checks
`tile_ping`, calls `tile_render`, frees with `tile_free_result`. If this works,
the `.so` is a plugin rather than a private implementation detail.

## 4 — the ZOS plugin

```bash
dist/zos-plugin --verbs      # the table zos_server --list reads
dist/zos-plugin list
dist/zos-plugin status
dist/zos-plugin render plantuml --title a.puml a.puml
dist/zos-plugin serve --port 8870
```

The trait is mirrored from `~/zos-server/src/traits.rs`: `name`, `version`,
`commands`, `execute(command, args) -> JSON`. It is a mirror, not a dependency,
because zos-server is a heavy binary crate and this workspace is zero-dep; when
zos-server publishes a `zos-plugin` crate this file is replaced and nothing else
moves.

## 5 — the web tile server, and the app it serves

```bash
dist/tile-server serve --bind 127.0.0.1 --port 8870   # --web DIR, default web/
```

| Route | Answer |
|---|---|
| `GET /health` | liveness, protocol, tile names |
| `GET /api/tiles` | the manifest |
| `GET /api/zos/verbs` | the ZOS verb table |
| `GET /tiles` | index page |
| `GET\|POST /tiles/<name>` | fragment (body from request or `?body=`) |
| `GET\|POST /plugin/<name>[/<id>]` | `detect`, or a described refusal |
| `GET\|POST /tile/<name>[/<path>]` | the `kant-tile/1` mount (`builtin` provider) |
| `GET /app/` | `web/index.html` |
| `GET /app/<file>` | anything else in `--web`, wasm as `application/wasm` |
| `GET /app/cas/<cid>` | one content-addressed block, `immutable` and cacheable forever |
| `GET /app/app.car` | the IPLD CAR over those blocks, as `application/vnd.ipld.car` |

stdlib `TcpListener`, loopback by default, `Connection: close`, 8 MiB body cap.
nginx (or any proxy) is the door; the service itself is not public.

The app is `tile-webapp` (form 2b) with a page around it: detection follows the
textarea as you type, and each button renders that tile explicitly — all of it
Rust, running in the browser. `scripts/build.sh` and the `tile-webapp` package
generate `web/tile_webapp.js` + `web/tile_webapp_bg.wasm`, and both are served
from `--web` beside `index.html` and `app.js`. Because the loader fetches the
module, the server answers `/app/*.wasm` with `application/wasm`.

### 5b — the app as IPLD blocks

```bash
./target/release/tile-cas split web web/tile_webapp_bg.wasm \
  web/index.html web/app.js web/tile_webapp.js
# → web/cas/<cid> per 8 KiB block, web/app.car, web/tile_cas.js
```

`tile-cas` is a workspace crate with no dependencies: SHA-256, CIDv1, DAG-CBOR
and CARv1 are written out in it. The tree it emits is

```
root  (dag-cbor)  { name, version, files: { <path>: link } }
file  (dag-cbor)  { size, chunks: [ link, … ] }
chunk (raw)       <= 8192 bytes, addressed by sha2-256
```

and the check that it is really IPLD rather than a lookalike is that kubo agrees
with it byte-for-byte: `ipfs block put --cid-codec=raw` on a chunk returns the
CID this tool named it, and `ipfs dag import app.car` resolves the root, lists
both DAG-CBOR layers, and reports the same 13–14 blocks. A loader can therefore
fetch the app from any block source; `web/app.js` fetches `module_blocks` from
`cas/` in parallel, concatenates them, and passes the bytes to wasm-bindgen's
`init`, while `/app/cas/<cid>` is served `Cache-Control: immutable` so changing
one string in the app only re-downloads the blocks around it.

## 6 — the systemd service

```bash
sudo install -m 0644 systemd/tile-service.service /etc/systemd/system/
sudo install -m 0644 systemd/tile-service.env.example /etc/tile-service.env
sudo systemctl enable --now tile-service
```

`DynamicUser=yes` with `StateDirectory=tile-service`; the only path it writes is
`/var/lib/tile-service/blocks`. `ExecStart` points at `dist/tile-server` and
`TILE_WEB_DIR` at `web/`; point both at the nix store paths
(`nix build .#all`, then `…/bin/tile-server --web …/share/…`) if you deploy from
the flake.

## 7 — the p2p router

```
GET  /p2p/peers          peer table, routes, count
POST /p2p/peers          add a peer (http(s) URL only)
GET  /p2p/route/<name>   307 at the next peer, round-robin, x-p2p-peer header
GET  /p2p/block/<cid>    read a block
PUT  /p2p/block/<cid>    write it through a temp file + rename, read back and compare
```

Peers come from `P2P_PEERS` or `POST /p2p/peers`; there is no invented
discovery, because a router that gossips on its own cannot be compared with
`kant-p2p`. Block ids are one path segment (`[A-Za-z0-9._-]`, ≤128 chars) — `..`
and anything with a separator is refused before a path is built. A redirect,
not a proxy: a tile's fragment builds absolute URLs from the origin that served
it, so the answer has to come from that origin.
