//! The p2p side of the plugin: a peer table, a content-addressed block store,
//! and the route that turns `/p2p/route/<name>` into a redirect at a peer.
//!
//! This is the piece that makes a tile reachable when the process serving it is
//! not the one the browser is talking to. A block is stored under the name the
//! caller gave — a CID, in practice — and `route` is deterministic
//! round-robin over the peer list, so two workers with the same peer list and
//! the same request count choose the same peer. No membership protocol, no
//! gossip: peers come from `P2P_PEERS` or `POST /p2p/peers`, and that is
//! deliberate. A router that invents its own discovery cannot be compared with
//! `kant-p2p`'s.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use tile_core::json::{self, Json};

use crate::http::{Request, Response};

pub struct Router {
    peers: Mutex<Vec<String>>,
    blocks_dir: PathBuf,
    next: AtomicUsize,
}

impl Router {
    pub fn new(peers: Vec<String>, blocks_dir: PathBuf) -> Router {
        let dir = blocks_dir.clone();
        if let Err(error) = std::fs::create_dir_all(&dir) {
            eprintln!("p2p: cannot create {}: {error}", dir.display());
        }
        Router {
            peers: Mutex::new(peers),
            blocks_dir,
            next: AtomicUsize::new(0),
        }
    }

    pub fn len(&self) -> usize {
        self.peers.lock().map(|p| p.len()).unwrap_or(0)
    }

    pub fn blocks_dir(&self) -> &Path {
        &self.blocks_dir
    }

    pub fn peers_json(&self) -> Json {
        let peers = self.peers.lock().map(|p| p.clone()).unwrap_or_default();
        Json::obj([
            (
                "peers",
                Json::arr(peers.iter().map(|p| Json::str(p.clone())).collect()),
            ),
            ("count", Json::Num(peers.len() as f64)),
            (
                "routes",
                Json::obj([
                    ("block", Json::str("/p2p/block/{cid}")),
                    ("route", Json::str("/p2p/route/{name}")),
                ]),
            ),
        ])
    }

    /// `POST /p2p/peers` — body is `{"peer":"https://host"}`,
    /// `{"add":"https://host"}`, or a bare URL. Duplicates are kept out so a
    /// retried request does not weight the round robin.
    pub fn add_peer(&self, request: &Request) -> Response {
        let candidate = if request.body.trim().is_empty() {
            request.query("peer").unwrap_or_default()
        } else {
            match json::parse(&request.body) {
                Ok(value) => value
                    .get("peer")
                    .or_else(|| value.get("add"))
                    .and_then(Json::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| request.body.trim().to_string()),
                Err(_) => request.body.trim().to_string(),
            }
        };
        if !(candidate.starts_with("http://") || candidate.starts_with("https://")) {
            return Response::text(
                400,
                format!("peer must be an http(s) URL, got {candidate:?}"),
            );
        }
        let mut peers = match self.peers.lock() {
            Ok(peers) => peers,
            Err(_) => return Response::text(503, "peer table is poisoned".to_string()),
        };
        if !peers.iter().any(|p| *p == candidate) {
            peers.push(candidate);
        }
        drop(peers);
        Response::json(200, self.peers_json())
    }

    /// `GET /p2p/route/<name>` — pick a peer and send the browser there. A
    /// redirect rather than a proxy: the tile's fragment builds absolute URLs
    /// from the origin that served it, so the answer has to come from that
    /// origin, not from this one.
    pub fn route(&self, name: &str) -> Response {
        let peers = self.peers.lock().map(|p| p.clone()).unwrap_or_default();
        if peers.is_empty() {
            return Response::json(
                503,
                Json::obj([
                    ("error", Json::str("no peers configured")),
                    ("hint", Json::str("P2P_PEERS=url[,url] or POST /p2p/peers")),
                ]),
            );
        }
        let index = self.next.fetch_add(1, Ordering::SeqCst) % peers.len();
        let target = format!("{}/tile/{}", peers[index].trim_end_matches('/'), name);
        Response::bytes(307, "text/plain; charset=utf-8", Vec::new())
            .with_header("Location", &target)
            .with_header("x-p2p-peer", &peers[index])
    }

    pub fn get_block(&self, cid: &str) -> Response {
        let Some(path) = self.block_path(cid) else {
            return Response::text(400, format!("not a block id: {cid:?}"));
        };
        match std::fs::read(&path) {
            Ok(bytes) => Response::bytes(200, "application/octet-stream", bytes)
                .with_header("x-p2p-block", cid),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Response::text(404, format!("no block {cid}"))
            }
            Err(error) => Response::text(503, format!("read {}: {error}", path.display())),
        }
    }

    /// `PUT /p2p/block/<cid>` — write through a sibling temp file and a rename,
    /// so a reader never sees half a block and a crash never leaves one.
    pub fn put_block(&self, cid: &str, request: &Request) -> Response {
        let Some(path) = self.block_path(cid) else {
            return Response::text(400, format!("not a block id: {cid:?}"));
        };
        let temp = path.with_extension("partial");
        if let Err(error) = std::fs::write(&temp, request.body.as_bytes()) {
            return Response::text(503, format!("write {}: {error}", temp.display()));
        }
        if let Err(error) = std::fs::rename(&temp, &path) {
            let _ = std::fs::remove_file(&temp);
            return Response::text(503, format!("rename {}: {error}", path.display()));
        }
        // Pair-assert after write: read it back and compare what landed.
        let written = std::fs::read(&path).unwrap_or_default();
        if written != request.body.as_bytes() {
            return Response::text(503, format!("block {cid} did not verify after write"));
        }
        Response::json(
            201,
            Json::obj([
                ("block", Json::str(cid)),
                ("bytes", Json::Num(written.len() as f64)),
                ("path", Json::str(path.display().to_string())),
            ]),
        )
    }

    /// A block id is one path segment: letters, digits, `.`, `_`, `-`, and it
    /// may not be a traversal. Anything else is refused before a path is built.
    fn block_path(&self, cid: &str) -> Option<PathBuf> {
        if cid.is_empty() || cid.len() > 128 || cid == ".." {
            return None;
        }
        if !cid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return None;
        }
        Some(self.blocks_dir.join(cid))
    }
}
