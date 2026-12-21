# Live ZOS Tile Example

This markdown demonstrates how to embed a **live ZOS tile** in a post or webpage. The tile shows the current status of the `tile-service` plugin (version, uptime, number of tiles).

## 1. Tile JSON report (from the ZOS CLI)

```json
{
  "status": "up",
  "plugin": "tile-service",
  "version": "0.1.0",
  "tiles": 12
}
```

*Obtained by calling the ZOS plugin `status` command (via the tile‑server or a ZOS client).*

## 2. HTML fragment to embed the tile

The task‑enricher provides a ready‑made HTML fragment via the **`render_fragment`** function in `crates/tile-core/src/tiles.rs`. For the built‑in **"status"** tile (a control‑plane tile) the generated HTML is:

```html
<div class="tile" data-tile="status" data-title="tile-service" data-endpoint="http://127.0.0.1:8870/plugin/tile-service">
<h3>🧩 status: tile-service</h3>
<pre class="tile-source">{status JSON}</pre>
<button type="button" class="tile-run" onclick="runTile(this)">▶ Run</button>
<div class="tile-output" aria-live="polite"></div>
<script>
  // Minimal tile runner (copied from the framework)
  window.tileRun = function(btn){
    var tile = btn.closest('.tile');
    var out = tile.querySelector('.tile-output');
    var payload = {
      action: "result",
      title: tile.getAttribute('data-title') || '',
      content: tile.querySelector('.tile-source').textContent
    };
    btn.disabled = true;
    out.textContent = '⏳ running';
    fetch(tile.getAttribute('data-endpoint'), {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload)
    }).then(r => r.text()).then(t => {
      out.textContent = t;
      btn.disabled = false;
    }).catch(e => { out.textContent = '❌ ' + e; });
  };
</script>
</div>
```

Replace `{status JSON}` with the JSON report above, or keep it as a placeholder that the server fills in.

## 3. Using the tile in a post

```markdown
<!-- ZOS tile – live status -->
<div class="tile" data-tile="status" data-title="tile-service" data-endpoint="http://127.0.0.1:8870/plugin/tile-service">
<h3>🧩 status: tile-service</h3>
<pre class="tile-source">{"status":"up","plugin":"tile-service","version":"0.1.0","tiles":12}</pre>
<button type="button" class="tile-run" onclick="runTile(this)">▶ Run</button>
<div class="tile-output" aria-live="polite"></div>
</div>
<script src="https://unpkg.com/htmx.org"></script>
```

*When the button is clicked the fragment fetches `http://127.0.0.1:8870/plugin/tile-service` and displays the result in the `.tile-output` div.*

## 4. Customising the endpoint

- **Local dev**: `http://127.0.0.1:8870/plugin/tile-service`
- **Remote deployment**: point `data-endpoint` to your own tile‑server host (e.g. `https://example.com/plugin/tile-service`).

--- 

*This example was generated from the task‑enricher workspace (commit `24b2ef3`). The tile‑service plugin is the default ZOS plugin shipped with the repository.*
