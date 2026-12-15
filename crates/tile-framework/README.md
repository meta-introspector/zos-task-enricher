# tile-framework

A reusable tile/server framework — the common dependency for every tile and
server in this workspace (`tile-core`, `tile-server`, `zos-plugin`, and the
plugin transports). It carries the pieces that were previously duplicated
across crates or missing entirely.

## Modules

| Module | What it provides |
|--------|------------------|
| `debug` | `debug_log!` macro (enabled by `TILE_DEBUG`), `init_debug_logging()`, `debug_enabled()` |
| `git` | `GitRef` parsing (SHA detection), `connect_post_to_commit`, `latest_commit`, `git_commit` — link posts/pastes to commits |
| `interp` | Inlined-code interpreters for tile fragments: Prolog, Lisp, and a JavaScript subset (`Lang::from_mime`, `eval_inline`). Tiny and deterministic — no I/O, no network, no ambient state beyond host-supplied globals |
| `layout` | `Layout` / `LayoutSlot` / `LayoutConfig` — pages as editable configurations of tiles: render from fragments, JSON round-trip, `load_layout` / `save_layout` |
| `shmem` | `ShmemObject` with a `VersionTree` (`add_version`), `shmem_edit` / `shmem_version` |
| `rebuild` | Rebuild the zos system from its posts: re-evaluate evals, reconstruct + cargo-build missing plugin binaries from export source posts, verify post plugins, rebuild the mount table. Includes a self-contained SHA-256 (`sha256_hex`) |
| `pasteagg` | Pastes as aggregates (tasks/code/chat/paste refs extracted from a paste body), enrichment patterns stored and shared as pastes (`{{param}}` + `{{tasks}}`/`{{code}}`/`{{chat}}`/`{{body}}` builtins, strict declared params), SPARQL virtual-graph metadata guidance (`p:`/`t:`/`c:`/`x:`/`m:`) with per-paste metadata blocks |
| `taskenrich` | Phase-validated enrich/document over task directories (the 13 enrichment phases), post-backed tasks (`create_post_task`), `list_tasks` over `SYSTEM.md` headers |

Only dependency: `tile-core` (path). Version/edition/license/authors are
workspace-inherited.

## Surfaces

The same framework functions are reached three ways:

- **tile-server control planes** — `/plugin/interp|layout|shmem|git|debug|tasks`
  (browser side), plus `POST /interp?lang=js|lisp|prolog` (body = source).
- **zos-plugin verbs** — `zos-plugin js|lisp|prolog|interp|layout|shmem|git|debug|rebuild|enrich|document|paste aggregate|merge|pattern|guidance`
  and the `--verbs` table `zos_server --list` reads.
- **Direct Rust API** — everything above is re-exported from the crate root
  (`eval_inline`, `Layout`, `load_layout`, `shmem_edit`, `rebuild_evals`,
  `run_enrich`, `document_task`, …).

## Notes

- Debug logging checks the `TILE_DEBUG` env var on every call; cost is one
  env lookup when disabled. (Host tests that toggle it must mind thread
  parallelism — see the manifest test in `lib.rs`.)
- The interpreters are deliberate subsets for safe inlining in tiles, not
  general language runtimes. Prolog fragments are clauses plus a trailing
  `?goal.` query line.
- `shmem` ids use a simple non-cryptographic hash — local object identity,
  not a security boundary.
- `rebuild_missing` shells out to cargo (override with `--cargo` /
  `ZOS_CARGO`); same trust boundary as `scripts/build.sh`.

## Tests

```bash
nix develop -c cargo test -p tile-framework --locked --offline
```

See `docs/review-uncommitted-work.md` (repo root) for the review that
introduced `rebuild`/`taskenrich` and the control-plane tiles.
