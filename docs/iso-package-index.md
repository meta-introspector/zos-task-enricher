# ISO Package Index

## Goal

Index the NixOS ISO (`zos-selfhost.iso`) and publish a searchable package index on **Cloudflare** so users can find available packages from the ISO.

The ISO is at `/mnt/data3/zos-iso/zos-selfhost.iso`. It is built from a Nix flake that uses `nixos-unstable` packages plus custom crates (`zos-cli`, `cloudflare-mock-server`, `zos-minimal-server`).

## Current ISO Package Set

The ISO includes these top-level packages (from `environment.systemPackages` in `flake.nix`):

| Package | Description |
|---------|-------------|
| `bash` | GNU Bash shell |
| `coreutils` | Core file utilities |
| `curl` | HTTP/ FTP client |
| `git` | Distributed version control |
| `python3` | Python 3 interpreter |
| `zos-cli` | ZOS CLI tool (our custom crate) |
| `cloudflare-mock-server` | Cloudflare mock service (our custom crate) |
| `zos-minimal-server` | Minimal ZOS server crate |

These are the only "named" packages beyond the NixOS base system.

## Indexing the ISO

### Approach 1: Use `nix eval` on the flake

```bash
# From the project root
nix eval --file flake.nix \
  'let self = import ./. {}; in
   with self.nixpkgs.legacyPackages.x86_64-linux; 
   builtins.mapAttrs (name: pkg: {
     name = name;
     description = pkg.meta.description // ""; # fallback empty
     # Add more meta as available
   }) (self.nixpkgs.packages.x86_64-linux.legacyPackages)'
```

This lists all nixpkgs packages, but is very large.

### Approach 2: Index only the ISO's explicit packages

A targeted script can extract just the packages our ISO declares:

```bash
#!/usr/bin/env bash
set -euo pipefail
FLAKE="./crates/zos-plugin/../../flake.nix"  # adjust as needed

# Read packages from the flake's environment.systemPackages
nix eval --file "$FLAKE" \
  'let
     cfg = import ./. { };
     pkgs = cfg.nixpkgs.legacyPackages.x86_64-linux;
   in
   builtins.mapAttrs (name: pkg: {
     name = name;
     description = pkg.meta.description // "";
   }) [ "bash" "coreutils" "curl" "git" "python3" "zos-cli"
        "cloudflare-mock-server" "zos-minimal-server" ]'
```

### Approach 3: Scan the Nix store path

The ISO references a specific hash in the symlink:

```
/mnt/data3/zos-iso/zos-selfhost.iso -> /mnt/data3/nixroot/nix/nix/store/is4dqb2l8l9w5l3aa2h562mi1r08bal9-nixos-27.05.20261216.23bf328-x86_64-linux.iso
```

Inside that ISO's `nix-support/` are `hydra-build-products` and `system`. The system file may contain a list of built packages.

## Enrichment with Metadata

For each package in the index, enrich with:

| Field | Source | Example |
|-------|--------|---------|
| `name` | Package name (from nix) | `bash` |
| `description` | `pkg.meta.description` or fallback | `"GNU Bourne Again SHell"` |
| `version` | `pkg.meta.version` | `"5.2"` |
| `categories` | Keywords/tagging | `"shell", "utils"` |
| `license` | `pkg.meta.license` | `"GPL-3.0"` |
| `homepage` | `pkg.meta.homepage` | `"https://www.gnu.org/software/bash/"` |
| `isoname` | `"zos-selfhost.iso"` | constant |
| `iso_hash` | ISO SHA256 hash | `is4dqb2l8l9w5l3aa2h562mi1r08bal9` |

**Enrichment script sketch**:

```python
#!/usr/bin/env python3
import json, subprocess, sys

# 1. Get package list from nix eval
result = subprocess.run(
    ["nix", "eval", "--file", "flake.nix",
     "let cfg = import ././.; in cfg.nixpkgs.legacyPackages.x86_64-linux"],
    capture_output=True, text=True
)
pkgs = json.loads(result.stdout)

# 2. Build enriched index
index = []
for name, pkg in pkgs.items():
    entry = {
        "name": name,
        "description": pkg.get("meta", {}).get("description", ""),
        "version": pkg.get("meta", {}).get("version", ""),
        "categories": [],  # could be derived from keywords
        "license": pkg.get("meta", {}).get("license", ""),
        "homepage": pkg.get("meta", {}).get("homepage", ""),
        "isoname": "zos-selfhost.iso",
        "iso_hash": "is4dqb2l8l9w5l3aa2h562mi1r08bal9"
    }
    index.append(entry)

# 3. Write JSON
with open("iso-package-index.json", "w") as f:
    json.dump(index, f, indent=2)
    print(f"Wrote {len(index)} packages to iso-package-index.json")
```

Run: `python3 scripts/index-iso-packages.py`

## PII Scanning

Before publishing, scan all enriched metadata and source code for PII (personally identifiable information).

**Run the provided scanner**:

```bash
./scripts/scan-pii.sh . > pii-scan-report.txt
```

It scans for: emails, API keys, private keys, phone/SSN-like patterns in `.rs`, `.toml`, `.nix`, `.md`, `.json`, `.yaml`, `.yml`, `.env`, `.sh` files.

**Expected**: Most hits will be in `vendor/Cargo.toml` files (authors emails from upstream dependencies). Those are vendored and not our concern, but they are flagged for visibility.

**Common patterns to watch**:

- Email addresses in config files
- API keys / tokens in source (unlikely in this workspace)
- Private keys (not present)
- SSN / phone numbers (not present)

## Cloudflare Publication

### Option A: Cloudflare Workers KV

1. Create a KV namespace: `iso-package-index`
2. Store the JSON index as a value
3. Workers route: `GET /api/search?query=<q>` returns matching packages

**Wrangler config** (`wrangler.toml`):

```toml
name = "iso-package-search"
kv_namespaces = ["iso-package-index"]

[env.production]
kv_namespaces = ["iso-package-index"]
```

**Deploy**:

```bash
wrangler publish
```

### Option B: Cloudflare R2 (Object Storage)

1. Upload `iso-package-index.json` to an R2 bucket
2. Use R2 API to fetch / search (or combine with Workers for search)

### Option C: Pastebin Integration (existing infrastructure)

Since we already have a pastebin running on port 8090, we can:

1. Paste the JSON index to the pastebin
2. Use the existing `search:` / `.search` tile detection to make it searchable
3. Leverage the ZOS `chat search` verb to query it

**Example paste**:

```
Title: iso-package-index-2026-12-23
Content: <json-index>
```

Then anyone can `zos-plugin chat-search term` to find matching packages.

**See also**: `docs/search-tile.md` describes the search tile that detects `.search` / `search:` prefixed pastes.

## Making It Usable for All

### Zero-Dependency

The index JSON uses only simple key-value pairs — no serde, no external crates. The ZOS plugin's `chat` verbs already use `tile_core::json::parse()` (the workspace's zero-dependency codec).

### Search Integration

Once the index is published (via KV, R2, or pastebin), users can search:

```bash
# ZOS plugin
zos-plugin chat-search "python3"

# Via search tile (if .search extension paste)
# Or via browser UI using the 🔍 search tile
```

### Accessibility

- **Web**: Browse the published index at a Cloudflare Workers URL
- **CLI**: `zos-plugin chat-search <term>`
- **Pastebin**: Paste the index and use the search tile UI

## Next Steps

1. **Run the enrichment script** to generate `iso-package-index.json`
2. **Run PII scan** and clean up any findings
3. **Choose a publish method** (KV / R2 / pastebin) and configure
4. **Update documentation** (`docs/SUMMARY.md`, `docs/COMPONENTS.md`)
5. **Push to GitHub** and follow the pattern: document → push → paste → Nix build → IPFS

## Related Docs

- `docs/chat-search.md` — ZOS chat search verbs
- `docs/search-tile.md` — Pastebin search tile
- `docs/SUMMARY.md` — Overall project summary
- `docs/pastebin-noob-gui.md` — Pastebin publishing guide