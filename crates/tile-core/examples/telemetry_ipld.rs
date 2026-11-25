//! Example: telemetry from tile-core functions as IPLD data streams.
//!
//! Run: cargo run --example telemetry_ipld

use tile_core::{detect_answer, render_named, respond};
use tile_core::json;

fn main() {
    // respond() telemetry
    let answer = respond(r#"{"protocol":"kant-tile/1","mount":"plantuml","body":"@startuml\nA->B\n@enduml"}"#);
    let parsed = json::parse(&answer).unwrap();
    let telemetry = parsed.get("telemetry").unwrap();
    let cid = telemetry.get("input_sha256").unwrap().as_str().unwrap();
    println!("respond telemetry CID: {cid}");

    // render_named() telemetry
    let result = render_named("plantuml", "@startuml\nA->B\n@enduml", "t.puml", "/plugin/plantuml").unwrap();
    let telemetry = result.get("telemetry").unwrap();
    let cid = telemetry.get("input_sha256").unwrap().as_str().unwrap();
    println!("render_named telemetry CID: {cid}");

    // detect_answer() telemetry
    let answer = detect_answer("@startuml\nA->B\n@enduml", "t.puml", "", "/plugin/plantuml");
    let parsed = json::parse(&answer.dump()).unwrap();
    let telemetry = parsed.get("telemetry").unwrap();
    let cid = telemetry.get("input_sha256").unwrap().as_str().unwrap();
    println!("detect_answer telemetry CID: {cid}");
}