# Summary – task‑enricher full‑stack stack

## Cloudflare / Workers
- **wrangler** (CLI) – deploy, version‑manage, secret handling.
- **cloudflared** – tunnel for local dev ingress.
- **cloudflare‑devops skill** – full CI/CD reference, secret list, domain/tunnel setup.
- **GitHub Actions secrets** – `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`.
- Deploy front‑end: `wrangler versions upload ...` → `wrangler versions deploy <id> --percentage 100`.

## IPFS / Content‑addressed storage
- **kant‑ipfs** binary – lightweight IPFS server (bitswap, Kademlia, HTTP gateway).
- **IPFS RPC client** – `ipfs_execute` in `actionqueue.rs` (requests to `http://127.0.0.1:5001`).
- **Tile‑server IPFS gateway** – `GET /ipfs/{cid}` serves the same block as `/p2p/block/{cid}`.
- **tile‑cas** – CARv1 block store, splits binaries into 8 KiB CID‑v1 chunks.
- **Re‑host flow** – `rehost_system` converts IPFS‑stored content into a p2p block.

## tile‑server (p2p + IPFS gateway)
- **Binary** – `target/release/tile-server`.
- **Systemd unit** – `systemd/tile-service.service`.
- **Routes** – `/tiles`, `/plugin`, `/app`, `/p2p`, `/ipfs`, `/rehost`.
- **Dual exposure** – same block reachable via `/p2p/block/{cid}` and `/ipfs/{cid}`.

## ZOS plugin contract
- **Trait `ZosPlugin`** – `name`, `version`, `commands`, `execute(command, args) -> Json`.
- **TilePlugin** – name “tile‑service”, version `tile_core::VERSION`, command list includes `list render status serve p2p js lisp prolog interp layout shmem git debug rebuild enrich document`.
- **Transport crates** – `.so` (tile‑plugin‑cdylib), `.wasm` (tile‑plugin‑wasm), `tile‑ffi` (dlopen host).

## Tile‑framework (control‑plane tiles)
- `debug`, `git`, `interp`, `layout`, `shmem`, `rebuild`, `taskenrich`, `actionqueue` (includes `ipfs_execute`).

## Build & Deploy pipeline
1. `nix develop` – enter dev shell.
2. `./scripts/build.sh` – builds `.so`, wasm, tile‑server, etc.
3. `nix build .#all` – Nix store build.
4. `./target/release/tile-server serve --port 8870` – start server.
5. Cloudflare deploy: `wrangler versions upload ...` → `wrangler versions deploy <id> --percentage 100`.

## IPFS publish
```bash
# add a file (e.g., SUMMARY.md) to IPFS
kant-ipfs add docs/SUMMARY.md
# => prints the CID, e.g. QmXy...
```

## Static hosting of IPFS content
- Copy `SUMMARY.md` (or any static file) into `web/` (the tile‑server’s static directory).
- The tile‑server will serve it at `http://<host>:8870/app/<cid>` or via the static file path.
- Since the tile‑server already serves static assets from `web/`, this gives you static hosting without extra quotas.

--- 

*End of summary.*