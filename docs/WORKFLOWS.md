# Publishing Workflows

This document describes the complete publishing pipeline for the ZOS Task Enricher stack — from documentation through GitHub, pastebin, Nix build, and IPFS.

## Overview

The canonical workflow for any deliverable:

```
Document → GitHub → Pastebin → Nix Build → IPFS Publish
```

Each step has a tool or script. This workflow applies to:
- New tiles
- ZOS plugin verbs
- Documentation updates
- Package indexes
- ISO configurations

---

## Step 1: Document

Create or update documentation in `docs/`.

**Templates**:
- `docs/tile-example.md` — for new tiles
- `docs/chat-search.md` — for ZOS verbs
- `docs/search-tile.md` — for pastebin search tiles
- `docs/iso-package-index.md` — for package indexes

**Checklist**:
- [ ] Document purpose, API, and usage
- [ ] Include code examples
- [ ] Reference related docs
- [ ] Add to `docs/INDEX.md` if needed

---

## Step 2: Push to GitHub

```bash
# From project root
git add docs/your-doc.md
git commit -m "docs: add your-doc — brief description"
git push origin main
```

**CI Trigger**: GitHub Actions workflow `.github/workflows/build-and-deploy.yml` runs on push to `main`.

---

## Step 3: Paste to Pastebin

The Kant Pastebin runs at `http://localhost:8090/pastebin/`.

### API (requires auth)
```bash
# Login first (creates kant_session cookie)
curl -X POST http://localhost:8090/pastebin/login \
  -H "Content-Type: application/json" \
  -d '{"name":"yourname","password":"yourpass"}' \
  -c cookies.txt

# Post using session cookie
curl -X POST http://localhost:8090/pastebin/paste \
  -H "Content-Type: application/json" \
  -b cookies.txt \
  -d @your-doc.json
```

### Manual (via UI)
1. Open `http://localhost:8090/pastebin/`
2. Click "New Paste" or use the form
3. Paste title: `your-doc-$(date +%Y%m%d)`
4. Paste content: copy from `docs/your-doc.md`
5. Tags: `zos`, `tile`, `workflow`, etc.
6. Submit → get CID and URL

### Note on CID
Each paste gets a CID (content ID) like `bafkrei...`. Record it:
```bash
echo "CID: bafkrei..." > docs/paste-$(date +%Y%m%d).cid
git add docs/paste-*.cid
git commit -m "docs: record paste CID for your-doc"
```

---

## Step 4: Nix Build

Build the workspace and all artifacts:

```bash
# Full build
nix build .#all

# Or specific output
nix build .#tile-service
nix build .#zos-plugin
```

**Output**: `/tmp/tile-service-all-link` contains all artifacts.

**Verify**:
```bash
# Test ZOS plugin
/tmp/tile-service-all-link/bin/zos-plugin --verbs
/tmp/tile-service-all-link/bin/zos-plugin chat search "your term"

# Test tile manifest
/tmp/tile-service-all-link/bin/zos-plugin list
```

---

## Step 5: Publish to IPFS

Use `kant-ipfs` (running on port 8094) to publish build artifacts:

```bash
# kant-ipfs only supports `run` subcommand
# But you can add files via IPFS CLI if available

# Example: publish the build output
cd /tmp/tile-service-all-link
ipfs add -r bin/ lib/ share/ 2>/dev/null | tail -1

# Or use the pastebin's IPFS integration
# Pastebin can auto-pin to IPFS (if configured)
```

**Alternative**: Publish the docs directly:
```bash
ipfs add docs/your-doc.md
```

---

## Workflow: ISO Package Index

Special workflow for publishing the NixOS ISO package index:

### 1. Generate Index
```bash
cd /home/mdupont/projects/task-enricher

# Run the indexer script (to be created)
./scripts/index-iso-packages.sh > iso-package-index.json
```

### 2. Scan for PII
```bash
./scripts/scan-pii.sh . > pii-scan-report.txt
# Review and clean if needed
```

### 3. Enrich Metadata
```bash
# Add metadata to each package entry
python3 scripts/enrich-iso-packages.py iso-package-index.json > iso-package-index-enriched.json
```

### 4. Publish to Cloudflare (Preferred)

**Option A: Cloudflare Workers KV**
```bash
# Create KV namespace (one-time)
wrangler kv:namespace create "ISO_PACKAGE_INDEX"

# Update wrangler.toml with namespace ID
# Then deploy worker that serves /api/search?q=<term>
wrangler deploy
```

**Option B: Cloudflare R2**
```bash
# Upload JSON to R2 bucket
wrangler r2 object put iso-package-index/iso-package-index.json --file=iso-package-index-enriched.json
```

**Option C: Pastebin (Fallback)**
```bash
# Post enriched JSON as a paste
# Title: iso-package-index-2026-12-23
# Content: <json>
# Tags: zos, iso, package, search
# Search tile will detect it if title ends with .search or content starts with "search:"
```

### 5. Verify Search Works

**Via ZOS plugin**:
```bash
zos-plugin chat search "python3"
zos-plugin chat-search "bash"
```

**Via Search Tile**:
- Create a paste with title `search-packages.search` and content `search: python3`
- Tile renders live results from spool

**Via Browser**:
- Visit Cloudflare Workers URL: `https://iso-search.your-subdomain.workers.dev/api/search?q=python3`

---

## Workflow: New Tile

```bash
# 1. Add TileSpec to crates/tile-core/src/tiles.rs
# 2. Update manifest test (count + name)
# 3. Update tile-plugin-wasm test (count)
# 4. Run tests: cargo test --workspace
# 5. Document in docs/search-tile.md (if search-related) or docs/tile-example.md
# 6. Push to GitHub
# 7. Paste to pastebin (with .search extension for search tiles)
# 8. Nix build: nix build .#all
# 9. IPFS publish
```

---

## Workflow: New ZOS Verb

```bash
# 1. Add to commands() in crates/zos-plugin/src/lib.rs
# 2. Add execute() match arm
# 3. Implement handler function(s)
# 4. Use tile_core::json::Json for I/O (zero deps)
# 5. Test: cargo run --manifest-path crates/zos-plugin/Cargo.toml -- your-verb args
# 6. Push to GitHub
# 7. Paste to pastebin (document the verb)
# 8. Nix build
# 9. IPFS publish
```

---

## Workflow: Package Enrichment

For any package/crate in the workspace:

```bash
# 1. Add metadata to Cargo.toml
#    - description, categories, keywords, repository, homepage, license

# 2. Run PII scan
./scripts/scan-pii.sh crates/your-crate/

# 3. Run cargo test --workspace

# 4. Update docs/COMPONENTS.md if new component

# 5. Follow standard workflow (GitHub → Pastebin → Nix → IPFS)
```

---

## Environment Variables

| Variable | Default | Purpose |
|----------|---------|---------|
| `SPOOL_DIR` | `/mnt/data3/pastebin-spool-v2` | Chat search spool location |
| `ZOS_SPOOL` | `/mnt/data3/pastebin-spool-v2` | Tile framework spool |
| `ZOS_REBUILT_DIR` | `~/zos-server/rebuilt` | Rebuild staging |
| `CLOUDFLARE_API_TOKEN` | (secret) | Cloudflare API access |
| `CLOUDFLARE_SELECTED_ACCOUNT` | (runtime) | Selected CF account |

---

## Secrets Management (SOPS/age)

CI uses SOPS with age encryption:

```bash
# Decrypt secrets for local use (requires age key)
sops -d .github/secrets/secrets.sops.yaml > secrets.yaml
# Use secrets.yaml
# rm secrets.yaml

# Encrypt for CI
sops -e secrets.yaml > .github/secrets/secrets.sops.yaml
```

**Age key**: `~/.config/sops/age/keys.txt`

---

## Quick Reference Commands

| Task | Command |
|------|---------|
| Full workspace test | `cargo test --workspace` |
| Full Nix build | `nix build .#all` |
| ZOS verb table | `zos-plugin --verbs` |
| Tile manifest | `zos-plugin list` |
| Chat search | `zos-plugin chat search "term"` |
| Chat search (standalone) | `zos-plugin chat-search "term"` |
| List chat sessions | `zos-plugin chat list` |
| PII scan | `./scripts/scan-pii.sh .` |
| Index ISO packages | `./scripts/index-iso-packages.sh` |
| Enrich ISO packages | `./scripts/enrich-iso-packages.py` |

---

## Troubleshooting

**Pastebin 401**: Need login. Use UI or `curl` with session cookie.

**Nix build fails**: Check flake inputs, run `nix flake update`.

**Chat search returns empty**: Check `SPOOL_DIR` env var points to `/mnt/data3/pastebin-spool-v2`.

**Cloudflare quota exceeded**: Use pastebin or R2 instead of Workers.

**Tests fail after tile change**: Update manifest count in `tiles.rs` and `tile-plugin-wasm/src/lib.rs`.

---

## Related Files

- `docs/chat-search.md` — ZOS chat search verbs
- `docs/search-tile.md` — Pastebin search tile
- `docs/iso-package-index.md` — ISO package indexing plan
- `docs/COMPONENTS.md` — Component inventory
- `docs/SUMMARY.md` — Project summary
- `.github/workflows/build-and-deploy.yml` — CI pipeline
- `scripts/scan-pii.sh` — PII scanner
- `crates/tile-core/src/tiles.rs` — Tile registry
- `crates/zos-plugin/src/lib.rs` — ZOS plugin