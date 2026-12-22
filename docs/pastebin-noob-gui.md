# ZOS Task: Noob-Friendly Private Server Onboarding GUI

**Task ID:** `task-enricher-noob-gui`  
**Created:** 2026-12-22  
**Owner:** task-enricher team  
**Status:** proposed  
**ZOS verb:** `enrich`, `document`  
**Plugin:** `tile-service`

---

## 1. Purpose

Build a **noob-friendly GUI** that lets any user onboard themselves onto the task-enricher stack and run their own **private server** without touching a terminal, writing code, or understanding IPFS/Cloudflare internals.

The GUI is itself delivered as a **Cloudflare Workers WASM module** (compiled from the existing Rust `tile-service`/`wrangler` toolchain) so it can run client-side, server-side, or both — depending on what the user needs.

---

## 2. Core Architecture

| Component | Technology | Responsibility |
|-----------|-----------|----------------|
| **GUI shell** | Rust → WASM32 + wasm-bindgen | Noob-facing onboarding wizard, dashboard, settings |
| **Runtime host** | Cloudflare Workers (WASM) | Executes the same WASM binary on the edge; user can also run it locally |
| **CF API bridge** | `wrangler` → WASM | Compiled Rust wrangler logic talks to Cloudflare API from inside the WASM worker |
| **Data storage** | URL-encoded + `localStorage` only | No server-side database; everything the user owns lives in encrypted URLs and browser localStorage |
| **Encryption at rest** | IPFS (content-addressed) + client-side encryption | All files, git repos, chat history, and archives are encrypted before upload to IPFS; only the user holds the key |
| **Git host** | In-browser git (isomorphic-git) wrapped in WASM | Users get their own private git repo per project |
| **Chat** | WebRTC / WebSocket relay through Cloudflare | End-to-end encrypted chat between collaborators |
| **File archive** | IPFS CAR blocks | Files are split into CARv1 blocks, encrypted, and pinned via the user's IPFS gateway |
| **NFT / meme images** | AI image generation (Vesper/Hesper style) + URL image feeding | Data files can be packed into PNG/JPEG "data images" that double as NFTs or memes; users can supply their own images via paste or URL |
| **Theming** | CSS variables + image-based theme packs | Each user picks a visual theme; the theme itself can be an NFT image |

---

## 3. Onboarding Flow (Noob Path)

```
1. Open the GUI (Cloudflare Workers URL or local HTML file)
2. Click "Connect Cloudflare Account"
   - OAuth popup → user grants Workers/Pages permissions
   - Token stored ONLY in localStorage (never sent to our server)
3. Click "Create My Private Server"
   - GUI compiles/deploys a tiny Cloudflare Worker from the WASM bundle
   - Worker acts as the user's personal API gateway
4. Choose a theme (or upload a theme image)
5. Start using:
   - Git: init, commit, push to own encrypted IPFS repo
   - Chat: invite collaborators via encrypted share link
   - Files: drag & drop → encrypted → IPFS → shareable URL
   - NFT/Meme: pack any data file into an image, mint as NFT (optional)
```

All steps happen inside the browser or the user's own Cloudflare Worker. **No credentials are ever stored by the task-enricher team.**

---

## 4. Security Model

- **Zero-knowledge:** The GUI never sees plaintext user data. Encryption keys are derived from a user passphrase and stored in `localStorage` (encrypted with the passphrase).
- **Encrypted URLs:** Share links contain the encryption key in the URL fragment (`#key=...`), so the server never sees it.
- **IPFS at rest:** Files are encrypted *before* they hit IPFS. Even the IPFS gateway operator cannot read them.
- **Cloudflare token scope:** The Worker uses a scoped API token with only `Workers Scripts:Edit` and `Workers KV:Write` permissions.

---

## 5. Deliverables

| # | Deliverable | Format | Location |
|---|-------------|--------|----------|
| 1 | Onboarding GUI (WASM bundle) | `dist/noob-gui.wasm` + JS glue | `crates/tile-webapp/` |
| 2 | Rust wrangler-as-WASM | `crates/tile-plugin-wasm/` | existing crate extended |
| 3 | Cloudflare Worker entry | `src/entry.js` (generated) | repo root |
| 4 | Encrypted IPFS file archive | Rust + JS library | `crates/tile-cas/` |
| 5 | In-browser git host | `crates/tile-framework/src/git.rs` | existing |
| 6 | Chat relay worker | Cloudflare Worker + WebSocket | new crate `crates/tile-chat/` |
| 7 | NFT/meme image packer | Rust + WASM | new crate `crates/tile-nft-img/` |
| 8 | Theme system | CSS + image assets | `web/themes/` |
| 9 | Documentation + onboarding guide | Markdown | `docs/NOOB-GUI-README.md` |

---

## 6. Implementation Notes

### 6.1 Rust → WASM for the GUI
The existing `tile-webapp` crate already compiles to `wasm32-unknown-unknown` with `wasm-bindgen`. We extend it with:
- A React-like virtual DOM (or plain DOM) for the wizard
- OAuth flow for Cloudflare
- localStorage wrappers for encrypted settings

### 6.2 Wrangler as WASM
The `wrangler` CLI is Node-based; we instead compile the **core deploy logic** from `crates/tile-server` and `crates/zos-plugin` into a WASM module that:
- Accepts a Cloudflare API token from localStorage
- Calls the Cloudflare REST API to create/update a Worker
- Returns the deployment URL to the GUI

### 6.3 IPFS + Encrypted Storage
Files are:
1. Encrypted with AES-GCM (key derived from user passphrase)
2. Split into 8 KiB CARv1 blocks (`tile-cas`)
3. Uploaded to IPFS via the `kant-ipfs` gateway (`/ipfs-rpc/api/v0/add`)
4. Share link: `https://<cf-worker>/ipfs/<cid>#key=<base64(encrypted-key)>`

### 6.4 Git + Chat + Archive
- **Git:** `isomorphic-git` compiled to WASM; repos stored as IPFS blocks.
- **Chat:** WebSocket relay through the user's Cloudflare Worker; messages encrypted with double-ratchet (Signal-style) or simple symmetric encryption.
- **Archive:** All user data bundled into a single CAR file, downloadable as a backup.

### 6.5 Images as Data Containers (NFTs / Memes)
- Any file can be encoded as PNG pixel data (steganography-style) or embedded in PNG metadata chunks.
- The resulting image can be:
  - Used as a profile/theme image
  - Minted as an NFT (via a simple ERC-721 stub or just treated as a collectible)
  - Shared as a meme with hidden data payload
- Users can paste an image URL or upload their own image to "remix" with their data (Vesper/Hesper Studio style).

---

## 7. Example ZOS Commands

Once deployed, the user can invoke the tile-server from the GUI or CLI:

```bash
# Check server status
curl -X POST http://127.0.0.1:8870/plugin/tile-service \
  -d '{"command":"status","args":[]}' \
  -H "Content-Type: application/json"

# List available tiles (includes the new noob-gui tile)
curl http://127.0.0.1:8870/api/tiles

# Render the onboarding tile fragment
curl -X POST http://127.0.0.1:8870/tiles/noob-gui \
  -d '{"theme":"meme","data":"...encrypted..."}' \
  -H "Content-Type: application/json"
```

---

## 8. Acceptance Criteria

- [ ] User can open the GUI in a browser with zero terminal commands
- [ ] User can connect a Cloudflare account via OAuth; token stored only in localStorage
- [ ] GUI deploys a Cloudflare Worker from the WASM bundle (one click)
- [ ] User can create, commit, and push to a private git repo hosted on encrypted IPFS
- [ ] User can send an end-to-end encrypted chat message to a collaborator
- [ ] User can drag & drop a file; it is encrypted, stored on IPFS, and a shareable URL is produced
- [ ] User can pack a data file into an image (NFT/meme) with a chosen theme
- [ ] User can download a full backup CAR of all their data
- [ ] No plaintext user data ever touches the task-enricher infrastructure

---

## 9. Related Docs

- `docs/COMPONENTS.md` – full component inventory
- `docs/SUMMARY.md` – one-page stack overview
- `docs/tile-example.md` – live ZOS tile HTML example
- `crates/tile-webapp/` – existing WASM browser app
- `crates/tile-cas/` – CARv1 content-addressed store
- `crates/tile-framework/src/git.rs` – git tile support
- `docs/FORMS.md` – deployment targets (browser, Cloudflare, local)

---

*End of task specification.*  
*To register this task in ZOS, run: `zos-plugin enrich task-enricher-noob-gui` or POST the JSON above to the tile-server `/plugin/tile-service` endpoint with command `enrich`.*
