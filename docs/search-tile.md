# Pastebin Search Tile

## Overview

A new **`search`** tile (`🔍`) has been added to `crates/tile-core/src/tiles.rs` that enables live pastebin search directly from the pastebin interface.

## Tile Specification

| Property | Value |
|----------|-------|
| **name** | `search` |
| **icon** | `🔍` |
| **version** | `0.1.0` |
| **description** | Live pastebin search: paste a query (search: … or *.search) and the tile renders matching spool posts — title, cid, timestamp, keywords — as results. |
| **mimes** | `application/vnd.tile.search` |
| **extensions** | `.search`, `.query` |
| **prefixes** | `search:`, `query:`, `?search` |
| **contains** | (none) |
| **action** | `search` |
| **js** | `searchPastebin` |

## Detection Logic

The tile detects search queries in four ways (checked in order):

1. **MIME type** — `application/vnd.tile.search`
2. **File extension** — `.search` or `.query` in the paste title
3. **Content prefix** — Content starting with `search:`, `query:`, or `?search`
4. **Substring** — Not used for search tile (empty `contains` array)

## Usage Examples

### Paste with `.search` extension
```
Title: "my-query.search"
Content: "pastebin"
```

### Paste with search prefix
```
Title: "my-search"
Content: "search: pastebin"
```

### Paste with query prefix
```
Title: "find-things"
Content: "query: kant-pastebin"
```

## Integration with ZOS Plugin

The search tile works in tandem with the ZOS plugin's `chat` / `chat-search` verbs:

- **ZOS verbs** (`zos-plugin chat search <query>`) — CLI/daemon interface
- **Search tile** (pastebin UI) — Browser interface that renders live results

Both read from the same spool at `/mnt/data3/pastebin-spool-v2/index.jsonl`.

## JavaScript Fragment

The tile's `js` field (`searchPastebin`) should be implemented in the browser-side tile-webapp to:
1. Extract the search query from the paste body
2. Call the spool API (`/api/search/<query>`) or tile-server's `/plugin/tile-service` endpoint
3. Render results as an interactive list with links to matching posts

## Manifest Update

Tile count increased from 13 → 14. Updated test in:
- `crates/tile-core/src/tiles.rs` — manifest count test
- `crates/tile-plugin-wasm/src/lib.rs` — WASM manifest test

## Files Modified

- `crates/tile-core/src/tiles.rs` — Added TileSpec for search
- `crates/tile-plugin-wasm/src/lib.rs` — Updated manifest count test
- `crates/zos-plugin/src/lib.rs` — Added `chat` / `chat-search` verbs (separate commit)

## See Also

- `docs/chat-search.md` — ZOS plugin chat search verbs
- `/mnt/data3/pastebin-spool-v2/index.jsonl` — Spool index
- `crates/tile-core/src/tiles.rs` — Tile registry