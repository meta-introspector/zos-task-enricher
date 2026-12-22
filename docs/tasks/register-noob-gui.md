# Register Noob-Friendly Private Server Task

**Task ID:** `task-enricher-noob-gui`  
**Plugin:** `tile-service`  
**ZOS verb:** `enrich`, `document`

## How to register via the ZOS CLI

```bash
# 1. Start the tile‑server (already running on http://127.0.0.1:8870)
#    or start locally:
./target/release/tile-server serve --port 8870 &

# 2. Enrich / document the new task.
#    The ZOS CLI exposes the same HTTP interface as the tile‑server.
#    Example using curl (the CLI equivalent):
curl -X POST http://127.0.0.1:8870/plugin/tile-service/enrich \
  -H "Content-Type: application/json" \
  -d '{
        "command": "enrich",
        "args": [
          "task-enricher-noob-gui",
          "--from", "docs/tasks/noob-onboarding-gui.md"
        ]
      }' \
  -w "\nHTTP %{http_code}\n"

# Expected response (JSON):
# {
#   "status": "ok",
#   "task_id": "task-enricher-noob-gui",
#   "url": "http://127.0.0.1:8870/plugin/tile-service/task-enricher-noob-gui",
#   ...
# }

# 3. Optionally push the enriched task back into the tile‑server so it appears in
#    `zos_server --list` and the pastebin UI.
curl -X POST http://127.0.0.1:8870/api/zos/verbs \
  -H "Content-Type: application/json" \
  -d '{"verb":"enrich","params":["task-enricher-noob-gui"]}'
```

### Payload sent to the tile‑server

```json
{
  "command": "enrich",
  "args": ["task-enricher-noob-gui", "--from", "docs/tasks/noob-onboarding-gui.md"]
}
```

This tells the tile‑server to create an enrichment record named `task-enricher-noob-gui` pointing at the local documentation file. Once created, the GUI can render the fragment from that file when users open it.

---

## What the task does

* Registers a **new tile** called `noob-gui` under the existing `tile-service` plugin.
* Makes the tile available to the pastebin (`/pastebin/tile/noob-gui`).
* Exposes the tile through the public API (`/api/tiles`, `/api/tiles/detail`, `/api/zos/verbs`).
* All data files are encrypted before upload; they live only in IPFS CAR blocks and localStorage.

---

## Next Steps

1. Run the workflow `.github/workflows/deploy-with-sops.yml` after pushing secrets to GitHub Actions.
2. Deploy the Cloudflare Workers version (`wrangler versions deploy <id> --percentage 100`).
3. Open the GUI in your browser → follow the onboarding wizard.
4. Click **Connect Cloudflare Account**, then **Create My Private Server**.
5. Pick theme, start using git, chat, files, NFTs, AI image generation.

---

*Registered via ZOS CLI: `zos-plugin enrich task-enricher-noob-gui`*
