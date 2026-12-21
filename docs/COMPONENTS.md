# Component inventory – task‑enricher full‑stack

This file documents every manageable piece that is needed to run the **Cloudflare deploy**, **IPFS/relay**, **tile‑server**, and **ZOS plugin** stack that the task‑enricher workspace provides.

It is intended as the single source of truth for ops staff who need to deploy, maintain, or extend the system.

---

## 1. Cloudflare / Workers / Pages

| Item | Location | Purpose | Key commands / config |
|------|----------|---------|-----------------------|
| **wrangler** | `/home/mdupont/.nix-profile/bin/wrangler` | Deploy / version‑manage Cloudflare Workers & Pages. | `wrangler versions list`  <br>`wrangler versions upload src/entry.js --assets=./dist`  <br>`wrangler versions deploy <id> --percentage 100` |
| **cloudflared** | `~/.local/share/../bin/cloudflared` | Zero‑trust tunnel for local‑dev ingress or edge proxy. | `cloudflared tunnel login`  <br>`cloudflared tunnel create <name>`  <br>`cloudflared tunnel run <name>` |
| **cloudflare‑devops skill** | `/mnt/data1/time-2026/07-july/15/task-enricher-worktree/.dotagents/skills/cloudflare-devops/SKILL.md` | Full CI/CD reference, secret list, domain/tunnel setup, rollback procedure. | See skill file for the complete markdown reference. |
| **GitHub Actions secrets** | Settings → Secrets → Actions | `CLOUDFLARE_API_TOKEN` (Workers edit)  <br>`CLOUDFLARE_ACCOUNT_ID` (`3d7608549b2fb58c0ce446bc3c5892ed`) | Required by `deploy-web.yml` workflow. |
| **Reference deployment target** | `crates/tile-framework/src/rehost/rehost.rs:6` | Comments indicate deployment targets: **browser**, **Cloudflare**, **local**. | — |

**Operational notes**

* The Rust workspace itself does **not** call `wrangler`. The Cloudflare side lives in a separate static‑site/Worker front‑end (Astro → Workers) that is built outside this repo.
* When CI is down you can deploy manually (see the skill file).

---

## 2. IPFS / Content‑addressed storage

| Item | Location | Purpose | Key commands |
|------|----------|---------|--------------|
| **kant‑ipfs** | `/usr/local/bin/kant-ipfs` | Lightweight IPFS server (bitswap + Kademlia + HTTP gateway). | `kant-ipfs run`  <br>`kant-ipfs add <file>` |
| **IPFS RPC client (Rust)** | `crates/tile-framework/src/actionqueue.rs:561‑590` | `ipfs_execute()` builds requests to the IPFS HTTP API (`/ipfs-rpc/api/v0/…`). | Uses `http://127.0.0.1:5001` by default. |
| **IPFS gateway inside tile‑server** | `crates/tile-server/src/lib.rs:195‑197` | `GET /ipfs/{cid}` returns the same block as `GET /p2p/block/{cid}`. | `curl http://localhost:8870/ipfs/<cid>` |
| **tile‑cas crate** | `crates/tile-cas/` | CARv1 block store; splits binaries into 8 KiB CIDv1 chunks. | `nix develop -c cargo build -p tile-cas` |
| **Re‑host flow** | `crates/tile-framework/src/rehost/rehost.rs` | Checks `ipfs_block_exists`, fetches `ipfs_block_text`, then produces a manifest stored as a p2p block. | `GET /rehost/<cid>` endpoint in tile‑server. |

**Operational notes**

* `kant-ipfs` is not the full Kubo binary, but it exposes the same HTTP‑RPC endpoints needed by the Rust code.
* The tile‑server process (see § 3) doubles as an IPFS gateway, so you do not need a separate IPFS daemon for the basic tile‑network use‑case.
* CAR files produced by `tile-cas` (`web/app.car`) can be imported with `ipfs dag import app.car` or `kant-ipfs dag import app.car`.

---

## 3. tile‑server (p2p tile network + IPFS gateway)

| Item | Location | Purpose | How to run |
|------|----------|---------|------------|
| **Binary** | `crates/tile-server/` (compiled to `target/release/tile-server`) | Serves `/tiles`, `/plugin`, `/app`, `/p2p`, `/ipfs`, `/rehost` routes. Holds the in‑process shmem store. | `./target/release/tile-server serve --port 8870` |
| **Systemd unit** | `systemd/tile-service.service` | Starts the server with env from `systemd/tile-service.env.example`. | `sudo systemctl enable --now tile-service` |
| **CAS store** | `crates/tile-cas/` | Provides the block store used by the server (CARv1). | Built automatically by `./scripts/build.sh`. |
| **Routes** | See `crates/tile-server/src/lib.rs` | `/ipfs/{cid}` ↔ `/p2p/block/{cid}` – dual‑exposure relay. | — |

**Operational notes**

* The server listens on `0.0.0.0:8870` by default (`TILE_WEB_DIR` defaults to `web/`).
* It is the single point that both **stores** blocks (p2p map) **and** serves them via the IPFS‑compatible path – this is the “relay” mentioned in the architecture.
* Static hosting of IPFS content can be done by placing the built CAR / block files under `web/` and accessing them via `http://<host>:8870/app/<cid>`.

---

## 4. ZOS plugin contract

| Item | Location | Purpose |
|------|----------|---------|
| **Trait `ZosPlugin`** | `crates/zos-plugin/src/lib.rs` | `name`, `version`, `commands`, `execute(command, args) -> Json`. |
| **Concrete impl `TilePlugin`** | Same file | Name **“tile‑service”**, version from `tile_core::VERSION`. Commands: `list render status serve p2p js lisp prolog interp layout shmem git debug rebuild enrich document`. |
| **Verb table** | `verb_table()` | Exported to `zos_server --list`. |
| **Transport crates** | `crates/tile-plugin-cdylib` (.so), `crates/tile-plugin-wasm` (WASM), `crates/tile-ffi` (dlopen host) | Each implements the same C‑ABI trio `tile_ping / tile_render / tile_free_result`. |

**Operational notes**

* Any new “ZOS plugin” must implement `ZosPlugin` and register its verbs in `TilePlugin::commands()` (or a new struct that implements the trait).
* The plugin is delivered in **seven** forms (.so, wasm, FFI host, HTTP service, browser UI, CAS, ZOS verb table) – see README.md § “Seven ways”.

---

## 5. Tile‑framework (control‑plane tiles)

| Module | File | Provides |
|--------|------|----------|
| `debug` | `crates/tile-framework/src/debug.rs` | `debug_log!` macro, `init_debug_logging()`, `debug_enabled()`. |
| `git` | `crates/tile-framework/src/git.rs` | `GitRef` parsing, `connect_post_to_commit`, `latest_commit`, `git_commit`. |
| `interp` | `crates/tile-framework/src/interp/mod.rs` | JS / Lisp / Prolog interpreters (`eval_inline`). |
| `layout` | `crates/tile-framework/src/layout.rs` | `Layout` / `LayoutSlot` / `LayoutConfig` – render page layouts from tiles. |
| `shmem` | `crates/tile-framework/src/shmem.rs` | `ShmemObject` + `VersionTree` (`shmem_edit`, `shmem_version`). |
| `rebuild` | `crates/tile-framework/src/rebuild.rs` | Re‑evaluate evals, rebuild missing plugin binaries from export posts. |
| `taskenrich` | `crates/tile-framework/src/taskenrich.rs` | Phase‑validated enrich / document over task directories (13 phases). |
| `actionqueue` | `crates/tile-framework/src/actionqueue.rs` | Durable post‑based action queue; includes `ipfs_execute`. |

**Operational notes**

* All modules are re‑exported from the crate root (`tile_framework::*`).
* The framework tiles surface as ZOS verbs (`js`, `lisp`, `prolog`, `interp`, `layout`, `shmem`, `git`, `debug`, `rebuild`, `enrich`, `document`).

---

## 6. Build & deploy pipeline

| Stage | Command | Produces |
|-------|---------|----------|
| **Nix dev shell** | `nix develop` | Full toolchain (cargo, rustc, lld, wasm-bindgen, wasm-opt). |
| **Build everything** | `./scripts/build.sh` | `dist/`: `.so`, wasm ABI, app wasm + CAS, tile‑server, zos‑plugin, tile‑ffi. |
| **Nix build** | `nix build .#all` | `/nix/store/…-tile-service-all/{bin,lib,share}` |
| **Run server** | `./target/release/tile-server serve --port 8870` | HTTP API + IPFS gateway + p2p block store. |
| **Cloudflare deploy** | `wrangler versions upload ...` then `wrangler versions deploy <id> --percentage 100` | Worker/Pages front‑end on Cloudflare edge. |
| **IPFS publish** | `kant-ipfs add <file>` or `GET /ipfs/<cid>` via tile‑server | CID + block available via IPFS‑compatible gateway. |

---

## 7. Quick‑start cheat‑sheet

```bash
# 1. Enter dev environment
nix develop

# 2. Build all artefacts
./scripts/build.sh

# 3. Start the tile‑server (IPFS gateway + p2p relay)
./target/release/tile-server serve --port 8870 &
# or via systemd:
# sudo systemctl enable --now tile-service

# 4. Add content to IPFS / tile‑server gateway
kant-ipfs add README.md   # => CID
curl http://127.0.0.1:8870/ipfs/<CID>

# 5. Deploy front‑end to Cloudflare (if CI is down)
wrangler versions upload src/entry.js --assets=./dist
LATEST=$(wrangler versions list | head -12 | grep "Version ID" | head -1 | awk '{print $3}')
wrangler versions deploy "$LATEST" --percentage 100
```

---

## 8. Where to find the source documentation

| File | Path | Summary |
|------|------|---------|
| Workspace README | `README.md` | Overview of the seven transport forms, build & run commands. |
| Cloudflare dev‑ops skill | `/mnt/data1/time-2026/07-july/15/task-enricher-worktree/.dotagents/skills/cloudflare-devops/SKILL.md` | Full CI/CD, secret handling, tunnel setup, domain management. |
| Tile framework README | `crates/tile-framework/README.md` | Module table, surfaces (server / ZOS / direct API). |
| Review of uncommitted work | `docs/review-uncommitted-work.md` | History of `feat/tile-framework` and `feat/tile-framework-rebuild-enrich`. |
| Forms doc | `docs/FORMS.md` | Deployment targets (browser, Cloudflare, local). |
| Systemd unit | `systemd/tile-service.service` | Service definition + env file. |

--- 

*End of component inventory.* 
