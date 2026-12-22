# ZOS Plugin — `chat` / `chat-search` Verbs

## Overview

Two new ZOS verbs were added to `crates/zos-plugin/src/lib.rs` for searching chat history stored in the pastebin spool:

- **`chat <subcommand>`** — subcommand-based interface (search, list, sessions)
- **`chat-search <query>`** — standalone query interface

## Spool Location

Chat data lives in `/mnt/data3/pastebin-spool-v2/`:

- `index.jsonl` — main spool index (all posts/messages with cid, id, title, keywords, etc.)
- `.chat/sessions/*.jsonl` — chat session logs with session_info, messages, etc.

The directory can be overridden via the `SPOOL_DIR` environment variable (default: `/mnt/data3/pastebin-spool-v2`).

## Commands

### `chat search <query...>`

Searches the spool `index.jsonl` for messages matching query terms in title, filename, description, or keywords.

Example:
```
$ zos-plugin chat search pastebin
{"count":20,"query":"pastebin","results":[...]}
```

Returns a JSON object with `query`, `count`, and `results` array. Each result has:
- `id`, `cid`, `title`, `timestamp`, `keywords`, `size`

### `chat list`

Lists the most recent chat sessions from `.chat/sessions/`, sorted by modification time (newest first).

Example:
```
$ zos-plugin chat list
{"count":2,"sessions":[{"file":"...","session_name":"...","path":"..."}]}
```

### `chat sessions`

Same as `chat list` but returns all sessions (up to 100).

### `chat-search <query>`

Standalone verb that treats all args as the search query directly.

Example:
```
$ zos-plugin chat-search pastebin
{"count":20,"query":"pastebin","results":[...]}
```

Equivalent to `chat search pastebin`.

## Usage in ZOS Plugin

Both verbs are registered in `TilePlugin::commands()`:

```rust
"chat", "chat-search",
```

And dispatched in `TilePlugin::execute()`:

```rust
"chat" => chat_cmd(args),
"chat-search" => chat_search(&args),
```

## Technical Notes

- Zero external dependencies — uses `tile_core::json::parse()` for JSONL parsing (the workspace's own JSON codec, not serde_json)
- Query matching is case-insensitive substring search against `title`, `filename`, `description`, and `keywords` fields
- Results are capped at 20 by default
- Session listing reads second line of each `.jsonl` file for session metadata

## OmniSearch Integration

The OmniSearch tool at `/mnt/data1/spool/crates/omnisearch/` supports chat searching via `--messages` flag against the spool API at `http://localhost:8088/api/search/<query>`. The ZOS `chat` verbs provide a similar capability directly from the plugin, reading spool data from disk without requiring the spool API to be online.

## See Also

- `crates/zos-plugin/src/lib.rs` — plugin implementation
- `crates/tile-core/src/json.rs` — zero-dependency JSON codec (`Json::parse`, `Json::obj`, etc.)
- `/mnt/data3/pastebin-spool-v2/index.jsonl` — spool index
- `/mnt/data3/pastebin-spool-v2/.chat/sessions/` — chat session logs