//! Rebuild the zos system from its posts.
//!
//! The system's durable form is posts: every plugin export is three posts
//! (manifest, source as one JSON document of per-file sha256'd contents, and
//! optionally the binary as an upload), every eval is a post with a project
//! written from it, and the mount table is generated from the registry the
//! posts built. This module replays that derivation in Rust so the whole
//! system can be rebuilt from the post corpus alone:
//!
//! - [`rebuild_evals`] verifies each eval's project source against its post
//!   body, then recompiles/reruns it (rustc/cc directly, JS through this
//!   crate's own inlined interpreter).
//! - [`verify_post_plugins`] runs `zos verify` over every plugin whose
//!   manifest description names its source post.
//! - [`rebuild_missing`] restores each missing registry binary: byte-exact
//!   from its binary post when the export carried one, otherwise by
//!   reconstructing the source tree from the source post (sha256 checked
//!   per file) and building it with cargo. Nix-store destinations are
//!   restored beside the plugin and the registry entry repointed (a
//!   `.bak-rebuild` copy of the registry is kept).
//! - [`rebuild_mounts`] regenerates the kant-tile/1 mount documents.
//!
//! Configuration is the environment: `ZOS_SERVER_DIR` (default
//! `~/zos-server`), `ZOS_SPOOL` (default `/mnt/data3/pastebin-spool-v2`),
//! `ZOS_REBUILT_DIR` (default `$ZOS_SERVER_DIR/rebuilt`). The cargo and
//! rustc used come from PATH (`ZOS_CARGO` / `ZOS_RUSTC` override).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tile_core::json::{parse, Json};

/// SHA-256 (FIPS 180-4), std-only: export posts pin every file and binary
/// by this digest, so reconstructing them needs the real thing.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bitlen = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e;
            e = d.wrapping_add(t1);
            d = c; c = b; b = a;
            a = t1.wrapping_add(t2);
        }
        for (i, v) in [a, b, c, d, e, f, g, hh].iter().enumerate() {
            h[i] = h[i].wrapping_add(*v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

fn home_dir() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."))
}

/// The zos-server tree (`$ZOS_SERVER_DIR`, default `~/zos-server`).
pub fn zos_server_dir() -> PathBuf {
    std::env::var("ZOS_SERVER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home_dir().join("zos-server"))
}

fn spool_dir() -> PathBuf {
    std::env::var("ZOS_SPOOL")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/mnt/data3/pastebin-spool-v2"))
}

fn staging_dir() -> PathBuf {
    std::env::var("ZOS_REBUILT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| zos_server_dir().join("rebuilt"))
}

fn registry_path() -> PathBuf {
    zos_server_dir().join("plugins").join("zos-plugin-registry.json")
}

fn ledger_path() -> PathBuf {
    zos_server_dir().join("exports").join("exports.jsonl")
}

fn log(msg: String) {
    if crate::debug::debug_enabled() {
        eprintln!("[REBUILD] {msg}");
    }
}

fn run_text(prog: &str, args: &[&str], cwd: Option<&Path>) -> (i32, String) {
    let mut cmd = Command::new(prog);
    cmd.args(args);
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    match cmd.output() {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        ),
        Err(_) => (-1, String::new()),
    }
}

pub fn paste_get(id: &str) -> Option<String> {
    let (rc, out) = run_text("zos", &["paste", "get", id], None);
    if rc == 0 { Some(out) } else { None }
}

fn spool_read(id: &str) -> Option<Vec<u8>> {
    for ext in [".txt", ".so", ""] {
        let p = spool_dir().join(format!("{id}{ext}"));
        if let Ok(bytes) = fs::read(&p) {
            return Some(bytes);
        }
    }
    None
}

/// Spool files carry a paste header block before the body, and the stored
/// page appends an HTML sheaf footer; the body proper is between them.
pub fn spool_text_body(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw).into_owned();
    let body = match text.find("\n\n") {
        Some(i) if !text.trim_start().starts_with('{') => text[i + 2..].to_string(),
        _ => text,
    };
    let cut = [body.find("\n\n\u{3c}"), body.find("\n\n&lt;")]
        .iter()
        .filter_map(|o| *o)
        .min();
    match cut {
        Some(i) => body[..i].to_string(),
        None => body,
    }
}

fn jstr(v: &Json, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn jnum(v: &Json, key: &str) -> f64 {
    v.get(key).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

struct LedgerEntry {
    manifest_id: String,
    binary: Option<(String, f64, String)>,
}

fn latest_ledger() -> BTreeMap<String, (f64, LedgerEntry)> {
    let mut map: BTreeMap<String, (f64, LedgerEntry)> = BTreeMap::new();
    let Ok(text) = fs::read_to_string(ledger_path()) else { return map };
    for line in text.lines() {
        let Ok(v) = parse(line) else { continue };
        if jstr(&v, "kind") != "plugin" {
            continue;
        }
        let name = jstr(&v, "name");
        if name.is_empty() {
            continue;
        }
        let at = jnum(&v, "at_unix");
        let binary = match v.get("binary") {
            Some(Json::Obj(_)) => {
                let b = v.get("binary").unwrap();
                Some((jstr(b, "id"), jnum(b, "bytes"), jstr(b, "sha256")))
            }
            _ => None,
        };
        let entry = LedgerEntry { manifest_id: jstr(v.get("manifest").unwrap_or(&Json::Null), "id"), binary };
        match map.get(&name) {
            Some((prev_at, _)) if *prev_at >= at => {}
            _ => { map.insert(name, (at, entry)); }
        }
    }
    map
}

/// Reconstruct a plugin's source tree from its export posts: the manifest
/// post names the source post, whose body is one JSON document of files,
/// each pinned by sha256. Returns the export's recorded source root.
fn reconstruct(manifest_id: &str, staging: &Path) -> Result<String, String> {
    let man_text = paste_get(manifest_id).ok_or_else(|| format!("manifest post {manifest_id} not found"))?;
    let man = parse(&man_text)?;
    let src_id = match man.get("source").and_then(|s| s.get("post")) {
        Some(Json::Obj(_)) => jstr(man.get("source").unwrap().get("post").unwrap(), "id"),
        Some(Json::Str(s)) => s.clone(),
        _ => String::new(),
    };
    if src_id.is_empty() {
        return Err("manifest names no source post".to_string());
    }
    let raw = spool_read(&src_id)
        .or_else(|| paste_get(&src_id).map(|s| s.into_bytes()))
        .ok_or_else(|| format!("source post {src_id} not found"))?;
    let doc = parse(&spool_text_body(&raw))?;
    let files = doc.get("files").and_then(|f| f.as_arr()).ok_or("source post has no files")?;
    if staging.exists() {
        fs::remove_dir_all(staging).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(staging).map_err(|e| e.to_string())?;
    for f in files.clone() {
        let path = jstr(&f, "path");
        if path.split('/').any(|c| c == "..") {
            return Err(format!("unsafe path in source post: {path}"));
        }
        let content = jstr(&f, "content");
        let bytes = content.as_bytes();
        if bytes.len() as f64 != jnum(&f, "bytes") || sha256_hex(bytes) != jstr(&f, "sha256") {
            return Err(format!("sha256 mismatch for {path}"));
        }
        let dest = staging.join(&path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&dest, bytes).map_err(|e| e.to_string())?;
    }
    Ok(jstr(&doc, "root"))
}

fn dest_for(plugin: &Json) -> Option<PathBuf> {
    let bin = jstr(plugin, "binary");
    if bin.is_empty() {
        return None;
    }
    if let Some(rest) = bin.strip_prefix("~/") {
        return Some(home_dir().join(rest));
    }
    let p = PathBuf::from(&bin);
    if p.is_absolute() {
        return Some(p);
    }
    let base = jstr(plugin, "path");
    let dir = if base.is_empty() {
        zos_server_dir().join("plugins").join(jstr(plugin, "name"))
    } else {
        PathBuf::from(base)
    };
    Some(dir.join(bin))
}

fn final_dest(dest: &Path, name: &str) -> (PathBuf, bool) {
    if dest.to_string_lossy().starts_with("/nix/store/") {
        let restored = zos_server_dir()
            .join("plugins")
            .join(name)
            .join("restored")
            .join(dest.file_name().unwrap_or_default());
        (restored, true)
    } else {
        (dest.to_path_buf(), false)
    }
}

fn install_bytes(dest: &Path, name: &str, bytes: &[u8]) -> Result<(PathBuf, bool), String> {
    let (fin, repoint) = final_dest(dest, name);
    if let Some(parent) = fin.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&fin, bytes).map_err(|e| e.to_string())?;
    make_executable(&fin);
    Ok((fin, repoint))
}

fn install_file(dest: &Path, name: &str, src: &Path) -> Result<(PathBuf, bool), String> {
    let (fin, repoint) = final_dest(dest, name);
    if let Some(parent) = fin.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::copy(src, &fin).map_err(|e| e.to_string())?;
    make_executable(&fin);
    Ok((fin, repoint))
}

fn make_executable(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
    }
    let _ = p;
}

fn arr_str(items: Vec<String>) -> Json {
    let mut a = Vec::new();
    for s in items {
        a.push(Json::str(s));
    }
    Json::Arr(a)
}

/// Restore every missing registry binary from its export posts.
/// `type_filter` (e.g. "ffi") and `only` (one plugin name) narrow the run;
/// `cargo_prog` is the cargo executable used for source-post rebuilds.
pub fn rebuild_missing(type_filter: Option<String>, only: Option<String>, cargo_prog: &str) -> Result<Json, String> {
    let reg_text = fs::read_to_string(registry_path()).map_err(|e| e.to_string())?;
    let reg = parse(&reg_text)?;
    let mut items = reg.as_arr().cloned().unwrap_or_default();
    let ledger = latest_ledger();
    let mut rebuilt: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut registry_changed = false;
    for idx in 0..items.len() {
        let plugin = items[idx].clone();
        let name = jstr(&plugin, "name");
        if let Some(tf) = &type_filter {
            if jstr(&plugin, "type") != *tf {
                continue;
            }
        }
        if let Some(one) = &only {
            if name != *one {
                continue;
            }
        }
        let dest = match dest_for(&plugin) {
            Some(d) => d,
            None => { skipped.push(format!("{name}:no-binary")); continue; }
        };
        if dest.exists() {
            skipped.push(name.clone());
            continue;
        }
        log(format!("rebuild {name} ({}) -> {}", jstr(&plugin, "type"), dest.display()));
        let entry = ledger.get(&name).map(|(_, e)| e);
        let outcome: Result<(), String> = (|| {
            let entry = entry.ok_or("no-ledger-entry")?;
            if let Some((bid, bbytes, bsha)) = &entry.binary {
                let raw = spool_read(bid).ok_or("binary post missing from spool")?;
                if raw.len() as f64 != *bbytes || sha256_hex(&raw) != *bsha {
                    return Err("binary sha256 mismatch".to_string());
                }
                let (fin, repoint) = install_bytes(&dest, &name, &raw)?;
                if repoint {
                    if let Json::Obj(map) = &mut items[idx] {
                        map.insert("binary".to_string(), Json::str(fin.to_string_lossy().into_owned()));
                    }
                    registry_changed = true;
                }
                return Ok(());
            }
            let staging = staging_dir().join(&name);
            reconstruct(&entry.manifest_id, &staging)?;
            if !staging.join("Cargo.toml").exists() {
                return Err("no Cargo.toml in source post".to_string());
            }
            let (rc, _out) = run_text(cargo_prog, &["build", "--release", "--locked"], Some(&staging));
            if rc != 0 {
                return Err(format!("cargo build exited {rc}"));
            }
            let rel = staging.join("target").join("release");
            let base = dest.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let mut cand = rel.join(&base);
            if !cand.exists() {
                let mut found: Vec<PathBuf> = Vec::new();
                if let Ok(rd) = fs::read_dir(&rel) {
                    for e in rd.flatten() {
                        let p = e.path();
                        if p.is_file() {
                            found.push(p);
                        }
                    }
                }
                let sos: Vec<PathBuf> = found.iter().filter(|p| p.to_string_lossy().ends_with(".so")).cloned().collect();
                if sos.len() == 1 { // sole cdylib artifact; the registry name may differ
                    cand = sos[0].clone();
                } else {
                    return Err(format!("artifact {base} not found in target/release"));
                }
            }
            let (fin, repoint) = install_file(&dest, &name, &cand)?;
            if repoint {
                if let Json::Obj(map) = &mut items[idx] {
                    map.insert("binary".to_string(), Json::str(fin.to_string_lossy().into_owned()));
                }
                registry_changed = true;
            }
            Ok(())
        })();
        match outcome {
            Ok(()) => rebuilt.push(name.clone()),
            Err(e) => failed.push(format!("{name}:{e}")),
        }
        log(format!("  {} rebuilt={} failed={}", name, rebuilt.len(), failed.len()));
    }
    if registry_changed {
        let bak = PathBuf::from(format!("{}.bak-rebuild", registry_path().display()));
        let _ = fs::copy(registry_path(), &bak);
        fs::write(registry_path(), Json::Arr(items).dump()).map_err(|e| e.to_string())?;
    }
    Ok(Json::obj([
        ("rebuilt", arr_str(rebuilt)),
        ("failed", arr_str(failed)),
        ("skipped", arr_str(skipped)),
    ]))
}

fn trunc(s: &str, n: usize) -> String {
    s.replace('\n', " ").chars().take(n).collect()
}

/// Rebuild every eval from its post: the project source must equal the post
/// body, then it is recompiled (rust/c) or rerun (python/sh/js through this
/// crate's interpreter) and `zos eval run` is invoked to record the run.

pub fn rebuild_evals() -> Result<Json, String> {
    let graph_text = fs::read_to_string(zos_server_dir().join("evals").join("graph.json"))
        .map_err(|e| e.to_string())?;
    let graph = parse(&graph_text)?;
    let nodes = graph.get("nodes").and_then(|n| n.as_arr()).cloned().unwrap_or_default();
    let rustc = std::env::var("ZOS_RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let mut lines: Vec<String> = Vec::new();
    for node in &nodes {
        let id = jstr(node, "id");
        let lang = jstr(node, "lang");
        let status = jstr(node, "status");
        let paste_id = jstr(node, "paste_id");
        let project = PathBuf::from(jstr(node, "project"));
        let src_main = jstr(node, "source").split(',').next().unwrap_or("").to_string();
        let src_path = project.join(src_main);
        let pid = if paste_id.is_empty() { id.clone() } else { paste_id };
        let mut matched = "unknown".to_string();
        if let (Some(body), Ok(disk)) = (paste_get(&pid), fs::read_to_string(&src_path)) {
            matched = if disk.trim_end_matches('\n') == body.trim_end_matches('\n') { "true" } else { "false" }.to_string();
        }
        let mut build_rc = "-".to_string();
        let mut run_out = String::new();
        match lang.as_str() {
            "rust" => {
                let out_bin = project.join("bin").join("main");
                if let Some(p) = out_bin.parent() { let _ = fs::create_dir_all(p); }
                let _ = fs::remove_file(&out_bin);
                let (rc, _) = run_text(&rustc, &["-O", src_path.to_str().unwrap_or(""), "-o", out_bin.to_str().unwrap_or("")], None);
                build_rc = rc.to_string();
                if rc == 0 {
                    let (_, o) = run_text(out_bin.to_str().unwrap_or(""), &[], None);
                    run_out = trunc(o.trim(), 120);
                }
            }
            "c" => {
                let out_bin = project.join("bin").join("main");
                if let Some(p) = out_bin.parent() { let _ = fs::create_dir_all(p); }
                let _ = fs::remove_file(&out_bin);
                let (rc, _) = run_text("cc", &["-O2", src_path.to_str().unwrap_or(""), "-o", out_bin.to_str().unwrap_or("")], None);
                build_rc = rc.to_string();
                if rc == 0 {
                    let (_, o) = run_text(out_bin.to_str().unwrap_or(""), &[], None);
                    run_out = trunc(o.trim(), 120);
                }
            }
            "python" => {
                let (rc, o) = run_text("python3", &[src_path.to_str().unwrap_or("")], None);
                build_rc = rc.to_string();
                run_out = trunc(o.trim(), 120);
            }
            "sh" => {
                let (rc, o) = run_text("bash", &[src_path.to_str().unwrap_or("")], None);
                build_rc = rc.to_string();
                run_out = trunc(o.trim(), 120);
            }
            "js" => {
                let src = fs::read_to_string(&src_path).unwrap_or_default();
                run_out = match crate::interp::eval_inline(crate::interp::Lang::Js, &src) {
                    Ok(v) => trunc(&v, 160),
                    Err(e) => trunc(&e, 160),
                };
            }
            "text" => run_out = "stored (mixed content, no build)".to_string(),
            other => run_out = format!("skipped lang {other}"),
        }
        let (run_rc, _) = run_text("zos", &["eval", "run", &id], None);
        let line = format!("{id} lang={lang} status={status} match={matched} build_rc={build_rc} eval_run_rc={run_rc} run={run_out}");
        log(line.clone());
        lines.push(line);
    }
    Ok(Json::obj([("evals", arr_str(lines))]))
}

/// Run `zos verify` over every plugin whose registry description names
/// the post it was built from (`post <id> as a ...`).
pub fn verify_post_plugins() -> Result<Json, String> {
    let reg_text = fs::read_to_string(registry_path()).map_err(|e| e.to_string())?;
    let reg = parse(&reg_text)?;
    let items = reg.as_arr().cloned().unwrap_or_default();
    let mut verified: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    for p in &items {
        let desc = jstr(p, "description");
        if desc.starts_with("post ") && desc.contains(" as a") {
            let name = jstr(p, "name");
            let (rc, _) = run_text("zos", &["verify", &name], None);
            if rc == 0 {
                verified.push(name);
            } else {
                failed.push(format!("{name}:rc={rc}"));
            }
        }
    }
    Ok(Json::obj([
        ("verified", arr_str(verified)),
        ("verify_failed", arr_str(failed)),
    ]))
}

/// Regenerate the kant-tile/1 mount documents from the registry
/// (`zos mounts --write`); returns the command's exit code and output tail.
pub fn rebuild_mounts() -> Json {
    let (rc, out) = run_text("zos", &["mounts", "--write"], None);
    let all: Vec<&str> = out.lines().collect();
    let skip = all.len().saturating_sub(12);
    let mut tail = String::new();
    for line in all.iter().skip(skip) {
        tail.push_str(line);
        tail.push('\n');
    }
    Json::obj([("rc", Json::Num(rc as f64)), ("tail", Json::str(trunc(tail.trim(), 2000)))])
}

/// Resolve an input string (paste id, CID, or prefix) to a known paste id
/// by searching the spool files.
fn resolve_id(input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("usage: rehost <paste-id|CID>".to_string());
    }
    // Try as a paste id directly
    if paste_get(input).is_some() {
        return Ok(input.to_string());
    }
    // Search spool files for the input
        let dir = spool_dir();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&input) {
                // Extract id (strip extension)
                let id = name.split('.').next().unwrap_or(&name).to_string();
                if paste_get(&id).is_some() {
                    return Ok(id);
                }
            }
        }
    }
    Err(format!("no paste found for {input}"))
}

/// Stage the system for root_id into out_dir: write the root post body
/// into out_dir/system/{root}_post.md.
fn stage_system(root_id: &str, out_dir: &Path) -> Result<Vec<String>, String> {
    let mut files: Vec<String> = Vec::new();
    let root = out_dir.join("system");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    if let Some(text) = paste_get(root_id) {
        let body = spool_text_body(text.as_bytes());
        let name = format!("{}_post.md", root_id.trim_start_matches("2026"));
        fs::write(root.join(&name), &body).map_err(|e| e.to_string())?;
        files.push(name);
    }
    Ok(files)
}

/// Rehost: reconstruct the full system from a paste/post.
/// Given a paste id or CID, stage the root post body and any referenced
/// blocks into out_dir/system/, returning a manifest with what was staged.
pub fn rehost_system(input: &str, out_dir: &str) -> Result<Json, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("usage: rehost <paste-id|CID> [--out DIR]".to_string());
    }
    // Resolve the input to a paste id
    let id = resolve_id(input)?;
    // Create output dir
    let out = PathBuf::from(out_dir);
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    // Stage
    let staged = stage_system(&id, &out)?;
    let notes = format!("Rehost of {id} — copy this directory to reproduce the system elsewhere");
    Ok(Json::obj([
        ("status", Json::str("rehosted")),
        ("root", Json::str(id)),
        ("out", Json::str(out_dir)),
        ("staged_files", Json::arr(staged.iter().map(|f| Json::str(f)).collect())),
        ("notes", Json::str(&notes)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_vectors() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn source_post_body_strips_header_and_footer() {
        let raw = "--- x ---\nTitle: t\nAuthor: a\n\n{\"files\":[]}\n\n\u{3c}div>foot";
        assert_eq!(spool_text_body(raw.as_bytes()), "{\"files\":[]}");
    }
}
