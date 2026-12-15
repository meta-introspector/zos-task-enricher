#!/usr/bin/env python3
"""Build the task-enricher review tile served by the tile API (:18099).

Reads git state (stacked branches feat/tile-framework ->
feat/tile-framework-rebuild-enrich over main) and writes
/mnt/data1/dasl-tiles-rust-review/tiles.d/task-enricher-review.json with:
  /             -> HTML dashboard: branches, commits, changed files
  /changes.json -> machine-readable change set (commits + per-file numstat)
  /meta.json    -> totals + test evidence

Same manifest format as the task-runner tile
(/tiles/task-runner-schedule/). Stdlib only.
"""
import html, json, os, subprocess, datetime

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.environ.get(
    "TILE_OUT",
    "/mnt/data1/dasl-tiles-rust-review/tiles.d/task-enricher-review.json",
)
BRANCHES = [
    ("feat/tile-framework", "main"),
    ("feat/tile-framework-rebuild-enrich", "feat/tile-framework"),
    ("worktree/feat-rebuild-enrich", "feat/tile-framework-rebuild-enrich"),
]
TEST_EVIDENCE = {
    "command": "nix develop -c cargo test --workspace --locked --offline",
    "result": "exit 0 - 45 passed, 0 failed (pre-commit worktree, and at B tip 5c583a9)",
    "date": "2026-12-13",
}


def git(*args):
    r = subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"git {' '.join(args)} failed: {r.stderr.strip()}")
    return r.stdout


def commits(base, branch):
    out = []
    for line in git("log", "--format=%h%x09%s", f"{base}..{branch}").splitlines():
        sha, subj = line.split("\t", 1)
        out.append({"sha": sha, "subject": subj})
    return out


def files(base, branch):
    out = []
    for line in git("diff", "--numstat", f"{base}..{branch}").splitlines():
        add, dele, path = line.split("\t", 2)
        out.append({
            "path": path,
            "add": 0 if add == "-" else int(add),
            "del": 0 if dele == "-" else int(dele),
        })
    return out


def branch_data(name, base):
    return {
        "branch": name,
        "base": base,
        "tip": git("rev-parse", "--short", name).strip(),
        "commits": commits(base, name),
        "files": files(base, name),
    }


def render_html(data, meta):
    esc = html.escape
    sections = []
    for b in data:
        rows = "".join(
            f"<tr><td><code>{esc(f['path'])}</code></td>"
            f"<td>{f['add']}</td><td>{f['del']}</td></tr>"
            for f in b["files"]
        )
        commits_html = "".join(
            f"<li><code>{esc(c['sha'])}</code> {esc(c['subject'])}</li>"
            for c in b["commits"]
        )
        sections.append(
            f"<section class=\"tile\"><h2>{esc(b['branch'])} "
            f"<span class=\"muted\">@{esc(b['tip'])} (base {esc(b['base'])})</span></h2>"
            f"<ul>{commits_html}</ul>"
            f"<table><tr><th>file</th><th>+</th><th>-</th></tr>{rows}</table></section>"
        )
    return f"""<!DOCTYPE html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Task Enricher - Uncommitted Work Review</title>
<style>
body{{margin:0;padding:20px;background:#0b0c10;color:#c5c6c7;font:14px/1.5 ui-monospace,monospace}}
h1{{color:#66fcf1;font-size:20px;margin:0 0 4px}} .muted{{color:#8b949e;font-size:12px}}
.tile{{background:#111318;border:1px solid #1f2833;border-radius:8px;padding:14px;margin:0 0 16px}}
.tile h2{{font-size:15px;margin:0 0 8px;color:#e6edf3}}
table{{border-collapse:collapse;font-size:12px}} th,td{{text-align:left;padding:2px 10px 2px 0}}
th{{color:#8b949e}} a{{color:#66fcf1}} code{{color:#bfdbfe}}
</style></head><body>
<h1>Task Enricher - Uncommitted Work Review</h1>
<p class="muted">{meta['total_files_vs_main']} files vs {esc(meta['base'])} ·
+{meta['total_insertions_vs_main']}/-{meta['total_deletions_vs_main']} ·
<a href="/tiles/task-enricher-review/changes.json">changes.json</a> ·
<a href="/tiles/task-enricher-review/meta.json">meta.json</a> ·
generated {esc(meta['generated_at'])}</p>
{''.join(sections)}
</body></html>"""


def main():
    data = [branch_data(name, base) for name, base in BRANCHES]
    tip = BRANCHES[-1][0]
    cum = files("main", tip)
    now = datetime.datetime.now().isoformat(timespec="seconds")
    meta = {
        "repo": ROOT,
        "base": "main@" + git("rev-parse", "--short", "main").strip(),
        "branches": [b["branch"] for b in data],
        "tip": git("rev-parse", "--short", tip).strip(),
        "total_files_vs_main": len(cum),
        "total_insertions_vs_main": sum(f["add"] for f in cum),
        "total_deletions_vs_main": sum(f["del"] for f in cum),
        "test_evidence": TEST_EVIDENCE,
        "generated_at": now,
    }
    changes = {"meta": meta, "branches": data}
    manifest = {
        "category": "task-enricher",
        "description": "Review tile: uncommitted tile-framework work on stacked branches over main",
        "name": "Task Enricher - uncommitted-work review",
        "owner": "mdupont",
        "resources": {
            "/": {"content": render_html(data, meta), "content-type": "text/html; charset=utf-8"},
            "/changes.json": {"content": json.dumps(changes, indent=2), "content-type": "application/json"},
            "/meta.json": {"content": json.dumps(meta, indent=2), "content-type": "application/json"},
        },
        "tile_id": "task-enricher-review",
        "version": {"latest": {"created_at": now, "manifest_cid": ""}},
    }
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w") as f:
        json.dump(manifest, f, indent=2)
    print(f"wrote {OUT} ({os.path.getsize(OUT)} bytes)")
    print("tile: http://127.0.0.1:18099/tiles/task-enricher-review/")


if __name__ == "__main__":
    main()