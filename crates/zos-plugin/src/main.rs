//! `zos-plugin <verb> [args]` — the tile plugin as zos-server's registry calls
//! it. `zos_server --list` reads the same verb table from `json` output here, so
//! a plugin can be exercised in a shell before it is indexed.

use zos_plugin::{verb_table, TilePlugin, ZosPlugin};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plugin = TilePlugin;

    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        println!("{USAGE}");
        return;
    }
    if args[0] == "--verbs" {
        println!("{}", verb_table(&plugin).dump());
        return;
    }

    match plugin.execute(&args[0], args[1..].to_vec()) {
        Ok(value) => println!("{}", value.dump()),
        Err(error) => {
            eprintln!("zos-plugin: {error}");
            std::process::exit(2);
        }
    }
}

const USAGE: &str = "\
zos-plugin — the tile plugin under the ZOS verb contract

  zos-plugin list                    the tile manifest
  zos-plugin render <tile> [FILE|-]  the fragment for one tile
  zos-plugin status                  what this plugin is
  zos-plugin serve [--bind ADDR] [--port N] [--peers URL,URL] [--blocks DIR]
  zos-plugin p2p [--peers URL,URL]   the peer table and the block routes
  zos-plugin js|lisp|prolog <source...>  run inlined code in the framework interpreters
  zos-plugin interp [--lang js|lisp|prolog] <source...>
  zos-plugin layout show|default|slots|render|save [name] [json]
  zos-plugin shmem edit <cid> <content...> | tree <cid> <v1> [v2...]
  zos-plugin git head|latest <path>|connect <post> <commit>
  zos-plugin debug status|on|off
  zos-plugin rebuild [evals|plugins|verify|mounts|all] [--type T] [--only NAME] [--cargo PATH]
             rebuild the whole system from its posts (evals, missing plugin
             binaries from export source posts, verification, mounts)
  zos-plugin enrich [--task ID|--post ID|--dir PATH] [--only a,b] [--skip a,b]
             [--dry-run] [--tasks-dir PATH] [--config PATH] [--timeout SECS]
             enrich one task or post (or all tasks) via task-enricher, phase-selected;
             `enrich list [--task ID]` lists tasks, `enrich phases` lists phases
  zos-plugin document [--task ID|--dir PATH] [--title T] [--description D]
             [--keywords K] [--reply-to ID] [--paste ID] [--pattern PID] [--publish]
             publish one task as a post (previewed unless --publish);
             --paste aggregates that paste's tasks/code/chat into the page
  zos-plugin paste aggregate <ID>    tasks/code/chat/paste refs of one paste
  zos-plugin paste merge <ID> [--pattern PID] [--param k=v]... [--publish]
             merge a paste with an enrichment pattern paste into a new paste
  zos-plugin paste pattern --name N --params a,b --template T|--template-file F
             store an enrichment pattern as a paste (returns its paste id)
  zos-plugin paste guidance          SPARQL virtual-graph metadata guidance
  zos-plugin --verbs                 the registry table zos_server --list reads";
