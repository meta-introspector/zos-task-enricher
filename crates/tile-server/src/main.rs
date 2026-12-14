//! `tile-server serve [--bind ADDR] [--port N] [--peers URL,URL] [--blocks DIR] [--web DIR]`

use std::path::PathBuf;

use tile_server::{run, Config};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        println!("{USAGE}");
        return;
    }
    if args[0] != "serve" {
        eprintln!("tile-server: unknown command `{}`\n\n{USAGE}", args[0]);
        std::process::exit(2);
    }

    let mut config = Config::default();
    let mut i = 1;
    while i < args.len() {
        let value = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--bind" => config.bind = value,
            "--port" => match value.parse() {
                Ok(port) => config.port = port,
                Err(_) => fail(&format!("--port is not a port number: {value}")),
            },
            "--peers" => {
                config.peers = value
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            "--blocks" => config.blocks_dir = PathBuf::from(value),
            "--web" => config.web_dir = PathBuf::from(value),
            other => fail(&format!("unknown flag: {other}")),
        }
        i += 2;
    }

    if let Err(error) = run(config) {
        fail(&format!("{error}"));
    }
}

fn fail(message: &str) -> ! {
    eprintln!("tile-server: {message}");
    std::process::exit(1);
}

const USAGE: &str = "\
tile-server — the tile service and its p2p router

  tile-server serve [--bind ADDR] [--port N] [--peers URL,URL] [--blocks DIR] [--web DIR]

Routes
  GET  /health                 liveness
  GET  /app/                   the browser app (web/index.html)
  GET  /app/<file>             the wasm module and anything else in --web
  GET  /api/tiles              the tile manifest
  GET  /api/zos/verbs          the ZOS verb table for this plugin
  GET  /tiles                  index page
  GET|POST /tiles/<name>       the fragment, body from the request or ?body=
  GET|POST /plugin/<name>[/<id>]  the action a fragment's button posts;
                                  interp/layout/shmem/git/debug are control planes
  POST /interp?lang=js|lisp|prolog  run inlined code (body = source)
  GET|POST /tile/<name>/<path> the kant-tile/1 mount (builtin provider)
  GET  /p2p/peers              the peer table
  POST /p2p/peers              add a peer
  GET  /p2p/route/<name>       redirect at the next peer
  GET|PUT /p2p/block/<cid>     content-addressed block store";
