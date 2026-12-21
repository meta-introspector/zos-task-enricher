//! `tile-worker` — the local action service behind the tiles.
//!
//! Drains the shared action queue (`tile_framework::actionqueue`): every
//! tile action pressed anywhere (this tile-server, the fast tile-service)
//! arrives as a post plus a queue file; the worker executes the mapped
//! local tool, posts the result back as a reply to the action post, and
//! stores the result file the tile servers serve on `action=result`
//! polls. Run it under systemd (see `systemd/tile-action-worker.service`).
//!
//! Configuration: `TILE_ACTION_DIR`, `TILE_ACTION_POLL_MS` (default 500),
//! plus the executor env vars documented in the framework module.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tile_core::json::Json;

fn finished_at() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn process(path: &Path, req: &tile_framework::ActionRequest) {
    tile_framework::debug_log!(
        "tile-worker: tile={} action={} id={} post={}",
        req.tile, req.action, req.id, req.post_id
    );
    let (output, rc) = tile_framework::execute_action(req);

    let title = format!("tile-action result: {}/{} {}", req.tile, req.action, req.id);
    let description = format!(
        "result of tile action {} ({}), requested as post {}",
        req.id, req.title, req.post_id
    );
    let keywords = format!("tile-actions,results,{}", req.tile);
    let reply_to = if req.post_id.is_empty() { None } else { Some(req.post_id.as_str()) };
    let result_post_id = tile_framework::actionqueue::post_text(
        &title,
        &description,
        &keywords,
        &output,
        reply_to,
    )
    .map(|(id, _cid, _url)| id)
    .unwrap_or_default();

    let result = Json::obj([
        ("id", Json::str(req.id.clone())),
        ("tile", Json::str(req.tile.clone())),
        ("action", Json::str(req.action.clone())),
        ("status", Json::str("done")),
        ("rc", Json::Num(rc as f64)),
        ("output", Json::str(output)),
        ("action_post_id", Json::str(req.post_id.clone())),
        ("result_post_id", Json::str(result_post_id)),
        ("paste_id", Json::str(req.paste_id.clone())),
        ("finished_at", Json::Num(finished_at() as f64)),
    ]);
    match tile_framework::save_result(&req.id, &result) {
        Ok(()) => {
            tile_framework::actionqueue::complete_request(path);
            tile_framework::debug_log!("tile-worker: done {} rc={}", req.id, rc);
        }
        Err(e) => {
            eprintln!("tile-worker: cannot save result {}: {e} (queue entry kept for retry)", req.id);
        }
    }
}

fn main() {
    let poll_ms: u64 = std::env::var("TILE_ACTION_POLL_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500);
    eprintln!(
        "tile-worker: queue={} poll={}ms (TILE_DEBUG logs each action)",
        tile_framework::queue_dir().display(),
        poll_ms
    );
    loop {
        for (path, req) in tile_framework::list_requests() {
            process(&path, &req);
        }
        std::thread::sleep(Duration::from_millis(poll_ms.max(50)));
    }
}
