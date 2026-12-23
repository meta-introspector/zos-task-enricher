# ZOS Task Enricher — Summary

## Project Overview

The ZOS Task Enricher is a zero-dependency Rust workspace that surfaces tile-framework functions as ZOS verbs and provides a tile plugin system. It includes:

- **Tile Plugin** — 14 tiles (5 render + 5 control-plane + nixos + search) surfaced as ZOS verbs
- **ZOS Plugin** — `chat`, `chat-search`, `cf`, `enrich`, `document`, `rebuild`, `git`, `debug`, `layout`, `shmem`, `interp`, `js`, `lisp`, `prolog`
- **ISO Self-Hosting** — NixOS ISO with ZOS CLI, Cloudflare mock, minimal server
- **Pastebin Integration** — Spool search, chat history, tile discovery

## Recent Additions (2026-12-27)

### ZOS Plugin Verbs
- `chat search <query>` — search spool index.jsonl
- `chat-search <query>` — standalone query
- `chat list` / `chat sessions` — list chat sessions

### Search Tile (🔍)
- 14th tile in registry
- Detection: `.search`/`.query` extension, `search:`/`query:`/`/search` prefix
- Action: `search`, JS: `searchPastebin`

### Documentation & Workflows
- `docs/search-tile.md` — tile specification
- `docs/chat-search.md` — ZOS verb documentation
- `docs/iso-package-index.md` — ISO package indexing plan
- `docs/WORKFLOWS.md` — canonical pipeline: Document → GitHub → Pastebin → Nix → IPFS
- `scripts/scan-pii.sh` — PII scanner for codebase

### Pastebin Posts (via `zos paste post`)
- WORKFLOWS.md: `/paste/20261223_181503_publishing_workflows_this_document_describes_the_dztsmuoy4vbg`
- ISO Package Index: `/paste/20261223_182607_iso_package_index_goal_duhpykecm2vf`
- Search Tile doc: posted
- Chat Search doc: posted

### GitHub
- `main @ 1d73d29` — https://github.com/meta-introspector/zos-task-enricher

## Verification
- `cargo test --workspace` → 50/50 pass
- `nix build .#all` → succeeds
- `zos-plugin list` → `"count":14`
- `zos-plugin chat search "term"` → returns spool matches
- `zos paste search "term"` → returns indexed pastes

## Zero-Dependency Design
- No serde, no external crates except tile-webapp
- JSON codec: `tile_core::json::parse()`, `Json::obj`, `Json::str`, `Json::arr`
- Plugin ABI: strings in, JSON out