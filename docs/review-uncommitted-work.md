# Review: uncommitted tile-framework work

What was in the tree uncommitted, what it does, how it was branched and
committed, and how it is surfaced as tiles. No code was changed during the
review — only this document, a crate README, a tile generator script, and
`.gitignore` rules were added.

## Provenance and branch map

Base: `main` @ `a136c1c` ("Initial commit: task-enricher tile-service
workspace"). The work was found as a staged index (21 files), unstaged edits
(on top of the staged versions), and two untracked source files
(`rebuild.rs`, `taskenrich.rs`), plus ~90 untracked auto-generated
`INDEX.md` files and a pi-session HTML dump.

Committed as found, in the author's own grouping, on two stacked branches:

| Branch | Commit | Contents |
|--------|--------|----------|
| `feat/tile-framework` | `94c6ea6` | The staged index as found: 21 files, +3113/−9 |
| `feat/tile-framework-rebuild-enrich` | `5c583a9` | The unstaged + untracked follow-ups: 8 files, +1517/−6 |

## Branch A — `feat/tile-framework` (`94c6ea6`)

### New crate: `crates/tile-framework`

Common dependency of `tile-core`, `tile-server`, `zos-plugin`, and the plugin
transports. Workspace-inherited version/edition/license/authors; sole
dependency is `tile-core` (path).

| Module | Lines | Provides |
|--------|-------|----------|
| `debug.rs` | 23 | `debug_log!` (`#[macro_export]`, gated on `TILE_DEBUG`), `init_debug_logging()`, `debug_enabled()` |
| `git.rs` | 76 | `GitRef::parse` + `is_sha`, `connect_post_to_commit`, `latest_commit`, `git_commit` |
| `interp/mod.rs` | 107 | `Lang` (Prolog/Lisp/Js via MIME type), `eval_inline` dispatch. Prolog convention: clauses plus a trailing `?goal.` line; `. ?` boundaries normalized for argv-joined sources |
| `interp/js.rs` | 1016 | JS-subset interpreter: tokenizer, precedence parser, arrow closures, member/index assignment, builtins, JSON interop (`from_json`/`to_json`), `run`/`run_value`. 4 tests |
| `interp/lisp.rs` | 395 | Lisp reader/evaluator: closures, lists, builtins. 3 tests |
| `interp/prolog.rs` | 307 | Term/Clause/Database, unification, depth-bounded SLD resolution with variable renaming. 1 test (family) |
| `layout.rs` | 157 | `Layout`/`LayoutSlot`/`LayoutConfig`: render a page from tile fragments, JSON round-trip, `load_layout`/`save_layout` |
| `shmem.rs` | 88 | `ShmemObject` + `VersionTree` (`add_version` parent chaining), `shmem_edit`, `shmem_version` |

### `tile-core`

- Five new control-plane `TileSpec`s — **interp, layout, shmem, git, debug**
  (tile count 5 → 10).
- `debug_log!` macro (gated on `TILE_CORE_DEBUG`) wired into
  `tile_telemetry` and `respond`.

### `tile-server` (+449/−3 in `lib.rs`, now 1043 lines)

- `State` gains the shmem object store (`Mutex<Vec<ShmemObject>>`), so the
  shmem control plane edits carry their version trees across requests.
- Framework control planes behind the plugin dispatcher: `layout_control`,
  `shmem_control`, `git_control`, `debug_control` (plus `tasks_control` on
  branch B), sharing `control_plane()` payload handling.
- `POST /interp?lang=js|lisp|prolog` — evaluates an inlined fragment with the
  framework interpreters and returns JSON.
- `GET /api/tiles`, `/api/tiles/detail`, `/api/tiles/<name>/telemetry`,
  `/api/telemetry`, `/api/zos/verbs` expose the registry built from the
  control-plane TileSpecs.
- Static app serving is path-guarded (`safe_relative` refuses `..` escapes;
  covered by `refuses_a_path_that_climbs_out` and a wasm content-type test).
- `main.rs`: usage text documents the new routes.

### `zos-plugin`

- `TilePlugin` commands gain `js`, `lisp`, `prolog`, `interp`, `layout`,
  `shmem`, `git`, `debug` — each dispatching to the same framework helpers
  the tile-server control planes call from the browser side.
- `main.rs` usage text updated for the new verbs.

### `tile-plugin-wasm`, Cargo

- Host-target ABI tests serialized behind an `ABI_LOCK` mutex: the result
  buffer is a `static mut`, unsafe to publish/read/free concurrently;
  manifest count assertion 5 → 10.
- Workspace gains the `tile-framework` member (+`Cargo.lock`); `tile-server`
  and `zos-plugin` depend on it.

## Branch B — `feat/tile-framework-rebuild-enrich` (`5c583a9`)

The unstaged edits and untracked modules, stacked on branch A:

- **`tile-framework/src/rebuild.rs`** (579 lines): rebuild the zos system
  from its posts — re-evaluate eval posts (`rebuild_evals`), reconstruct
  missing plugin binaries from export source posts and cargo-build them
  (`rebuild_missing`, `--type`/`--only`/`--cargo` filters), verify
  post-plugin correspondence (`verify_post_plugins`), rebuild the mount
  table (`rebuild_mounts`). Self-contained SHA-256 (`sha256_hex`, K-table,
  vector-tested); spool/paste bodies have header/footer stripped; a
  latest-wins ledger tracks manifests.
- **`tile-framework/src/taskenrich.rs`** (568 lines): the 13-phase
  enrich/document model over task dirs — `validate_phases`/`resolve_focus`
  (only/skip), `safe_id` path guard, `list_tasks` reading `SYSTEM.md`
  headers, `run_enrich` driving the external enricher binary,
  `document_task`, and `create_post_task` (seeds `SYSTEM.md` exactly once).
- **`lib.rs`** declares/exports `rebuild` + `taskenrich`; the manifest test
  asserts interp/layout/shmem/git/debug control planes are registered.
- **`tile-core`**: `tasks` TileSpec (tile count 10 → 11); wasm test count
  assertion updated to match.
- **`tile-server`** (+196/−1): `tasks` control plane — `tasks_control`
  dispatches `enrich`/`document` actions onto `taskenrich` options decoded
  from the JSON payload, `tasks_page` renders the page, `tasks_error`
  shapes refusals.
- **`zos-plugin`**: commands gain `rebuild`, `enrich`, `document`
  (`rebuild_cmd` phases: evals/plugins/verify/mounts/all);
  `main.rs` usage text updated.

## Tests

```bash
nix develop -c cargo test --workspace --locked --offline
```

- Pre-commit worktree (branches A+B content): **exit 0, 45 passed, 0 failed**
  (suites of 8 + 12 + 16 + 3 + 6), no compiler warnings.
- Re-run at branch B tip (`5c583a9`): **exit 0, 45 passed, 0 failed**.
- Coverage highlights: interpreter arithmetic/closures/builtins, Prolog
  family solve, layout JSON round-trip, SHA-256 vectors, spool body
  stripping, phase validation, id validation, post-task seeding,
  `list_tasks` header reads, wasm ABI publish/render, path climb-out refusal.

## Findings and risks

1. **Hand-rolled SHA-256** in `rebuild.rs` — correct against test vectors.
   Defensible here: the workspace is `--locked --offline` with vendored
   deps, and `tile-webapp` is the only crate with external dependencies.
   Prefer the `sha2` crate if the dep graph ever loosens.
2. **`simple_hash` is not cryptographic** (shmem ids, tile-core telemetry
   digests). Fine for local identity/telemetry; do not treat as content
   addressing with integrity guarantees — the CAR/CID path is separate.
3. **Interpreters are subsets by design.** JS has no async/classes visible;
   Lisp builtins are minimal; Prolog resolution is depth-bounded with no
   cut/negation. That is the safety story for inlined fragments: bodies are
   data-sized programs evaluated on render, no I/O or ambient state.
4. **Debug logging** checks `TILE_DEBUG` / `TILE_CORE_DEBUG` per call —
   one env lookup when off. Host tests run in parallel threads, so any
   test toggling these must serialize (the wasm ABI tests now do, via
   `ABI_LOCK`; note the framework manifest test's own comment on this).
5. **`rebuild_missing` shells out to cargo** (`--cargo` / `ZOS_CARGO`).
   Trust boundary is the local operator — same as `scripts/build.sh`.
6. **Tree noise handled:** ~90 untracked `INDEX.md` files (auto-generated
   per-directory indexes, including under `vendor/`) and a pi-session HTML
   dump were not source and are now covered by `.gitignore` rules added
   with this review. Zero `INDEX.md` files were tracked at `a136c1c`.
7. **Concurrent edits were observed during the review** (the unstaged set
   grew twice — tasks TileSpec/control plane and the wasm count bump).
   Branches were therefore cut with explicit file lists and each commit
   verified by name before committing; the test suite was re-run at the
   branch B tip after the last observed change.

## Tiles surfacing this work

`scripts/build_review_tile.py` (stdlib only) reads the git state — branches,
commits, per-file numstat vs `main` — and writes a tile manifest to
`/mnt/data1/dasl-tiles-rust-review/tiles.d/task-enricher-review.json` in the
same format as the task-runner tile. The tile API on `:18099` then serves:

- `/tiles/task-enricher-review/` — HTML dashboard (branches, commits, files)
- `/tiles/task-enricher-review/changes.json` — machine-readable change set
- `/tiles/task-enricher-review/meta.json` — totals + test evidence

Serving required one generalization: the `:18099` handler
(`task-runner-tile-server.py`) hardcoded the task-runner tile, so it gained a
generic `/tiles/<tile_id>[/<resource>]` route resolving any manifest in
`tiles.d/` (existing task-runner routes unchanged, checked first).

Regenerate any time with:

```bash
python3 scripts/build_review_tile.py
curl http://127.0.0.1:18099/tiles/task-enricher-review/meta.json
```

A public nginx front (like the task-runner one) additionally needs a service
conf under `/etc/nginx-sm-merged/services.d/` pointing
`solana.solfunmeme.com/tiles/task-enricher-review/` at
`http://127.0.0.1:18099/tiles/task-enricher-review/`; the tiles.d scanner
then generates the publication tile. The generator script deliberately does
not edit `/etc` — install that front explicitly if wanted.

## Verify

```bash
git log --oneline main..feat/tile-framework-rebuild-enrich
git diff --stat main..feat/tile-framework        # branch A: 21 files
nix develop -c cargo test --workspace --locked --offline
python3 scripts/build_review_tile.py
```

---

## Addendum: paste aggregates + patterns (worktree branch)

`worktree/feat-rebuild-enrich` (`dcf6a94`, atop `5ab2907`) implements
"update all task webpages, merge them into the pastebin":

- **Paste = aggregate.** `tile_framework::pasteagg::extract_aggregate` pulls
  task ids, code paths, chat/session refs and paste ids out of a paste body
  (explicit `Tasks:`/`Code:`/`Chat:`/`Paste:` lines, `[[task:…]]` wikilinks,
  known task ids, code paths that exist on disk, spool-shaped paste ids);
  `paste aggregate <ID>` / tasks action `aggregate` returns them with tasks
  resolved against the store.
- **Patterns are pastes.** `paste pattern --name N --params a,b
  --template-file F` stores a pattern paste in the spool (returns its id);
  `paste merge <ID> --pattern <PID> --param k=v…` applies it interactively
  with strict declared params (`{{param}}` + `{{tasks}}`/`{{code}}`/
  `{{chat}}`/`{{pastes}}`/`{{title}}`/`{{paste_id}}`/`{{body}}` builtins),
  appends canonical Linked sections, and posts a new paste (`--publish`;
  previewed otherwise).
- **Task webpages merged into the pastebin.** `document --paste <ID>
  [--pattern <PID>]` embeds the aggregate as a "Linked paste" section in
  the task webpage; the tasks page gained a Paste merge panel
  (aggregate/merge/guidance buttons + params JSON).
- **SPARQL virtual-query guidance.** `guidance` (action/verb) documents the
  virtual graph (`p:`/`t:`/`c:`/`x:`/`m:` prefixes, `p:containsTask` etc.,
  six guidance queries, endpoint `http://127.0.0.1:8088/api/sparql` — the
  tile-sparql-gui tile); every merged paste embeds the projected triples as
  a JSON metadata block, so the graph is queryable without materializing
  a triple store.

Verified: `nix develop -c cargo test --workspace --locked --offline`
→ 49 passed; end-to-end smoke (pattern store → aggregate → dry-run merge →
document --paste) against a temp spool/tasks dir.