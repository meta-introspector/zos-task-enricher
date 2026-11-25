#!/usr/bin/env bash
# Build every delivery form and stage it in dist/, then generate the browser
# app's two files in web/ (the page loads them relative to its own URL, so they
# have to sit next to the html).
#
#   ./scripts/build.sh            # native + wasm, into dist/
#   ./scripts/build.sh --native   # skip the wasm targets
#
# Needs cargo, rustc, and for --wasm a linker (lld), the wasm32 target, the
# wasm-bindgen command line tool and (optionally) wasm-opt:
#   nix develop -c ./scripts/build.sh
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
dist="$root/dist"
mode="${1:-all}"

if ! command -v cargo >/dev/null 2>&1; then
  echo "scripts/build.sh: cargo not on PATH — run this under \`nix develop\`" >&2
  exit 1
fi

echo "→ native: tile-server, zos-plugin, tile-ffi, libtile_plugin.so"
cargo build --release --locked --offline --workspace

mkdir -p "$dist"
for binary in tile-server zos-plugin tile-ffi; do
  cp "target/release/$binary" "$dist/"
done
cp target/release/libtile_plugin.so "$dist/"

if [ "$mode" != "--native" ]; then
  if [ -z "${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER:-}" ] && command -v lld >/dev/null 2>&1; then
    export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER="$(command -v lld)"
  fi

  echo "→ wasm32-unknown-unknown: tile_plugin_wasm.wasm (the tile ABI)"
  cargo build --release --locked --offline --target wasm32-unknown-unknown -p tile-plugin-wasm
  cp target/wasm32-unknown-unknown/release/tile_plugin_wasm.wasm "$dist/"
  cp "$dist/tile_plugin_wasm.wasm" "$root/web/tile_plugin_wasm.wasm"

  echo "→ wasm32-unknown-unknown: tile_webapp (the browser app, in Rust)"
  cargo build --release --locked --offline --target wasm32-unknown-unknown -p tile-webapp
  if ! command -v wasm-bindgen >/dev/null 2>&1; then
    echo "scripts/build.sh: wasm-bindgen not on PATH — run this under \`nix develop\`" >&2
    exit 1
  fi
  # The glue and the module it loads, generated from the wasm-bindgen output.
  wasm-bindgen \
    --target web --no-typescript \
    --out-dir "$root/web" --out-name tile_webapp \
    target/wasm32-unknown-unknown/release/tile_webapp.wasm

  # wasm-opt runs last, on the module the browser actually downloads, so the
  # name-section and debug info that wasm-bindgen needed are already consumed.
  if command -v wasm-opt >/dev/null 2>&1; then
    before=$(wc -c < "$root/web/tile_webapp_bg.wasm")
    wasm-opt -Oz \
      --enable-bulk-memory --enable-nontrapping-float-to-int \
      --enable-sign-ext --enable-mutable-globals \
      --enable-reference-types --enable-multivalue \
      -o "$root/web/tile_webapp_bg.wasm.opt" "$root/web/tile_webapp_bg.wasm"
    mv "$root/web/tile_webapp_bg.wasm.opt" "$root/web/tile_webapp_bg.wasm"
    after=$(wc -c < "$root/web/tile_webapp_bg.wasm")
    echo "   wasm-opt -Oz: $before → $after bytes"
  else
    echo "scripts/build.sh: wasm-opt not on PATH, shipping the wasm unoptimized" >&2
  fi

  echo "→ cas: the app as content-addressed blocks (web/cas, web/app.car)"
  rm -rf "$root/web/cas"
  ./target/release/tile-cas split "$root/web" \
    "$root/web/tile_webapp_bg.wasm" \
    "$root/web/index.html" \
    "$root/web/app.js" \
    "$root/web/tile_webapp.js"
  cp "$root/web/tile_webapp.js" "$root/web/tile_webapp_bg.wasm" "$root/web/tile_cas.js" "$root/web/app.car" "$dist/"
  rm -rf "$dist/cas"
  cp -r "$root/web/cas" "$dist/cas"
fi

echo
echo "dist/"
ls -l "$dist"
echo
echo "run it:      $dist/tile-server serve --port 8870   # app at /app/"
echo "install it:  sudo install -m 0644 systemd/tile-service.service /etc/systemd/system/ && sudo systemctl enable --now tile-service"
