#!/usr/bin/env bash
# Build the bevy-viewer web bundle and stage it for scene-api's /bevy-viewer/.
# Scratch output: target/bevy_web/... and web/bevy-viewer/ (both gitignored —
# the wasm is ~28 MB). Requires: bevy CLI (cargo binstall --git
# https://github.com/TheBevyFlock/bevy_cli --version 0.1.0-alpha.2),
# wasm-bindgen CLI matching the lockfile (bevy CLI auto-installs it with
# --yes), and binaryen's wasm-opt (bevy CLI 0.1.0-alpha.2 only auto-runs
# it for the plain `release` profile, so we run it explicitly).
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> bevy build (wasm, profile web-release)"
(cd crates/bevy-viewer && bevy build --profile web-release --yes \
    --no-default-features --features web web -b)

BUNDLE=target/bevy_web/web-release/bevy-viewer/build
WASM_IN="$BUNDLE/bevy-viewer_bg.wasm"
WASM_OPT="$BUNDLE/bevy-viewer_bg.opt.wasm"

echo "==> wasm-opt -Oz"
wasm-opt -Oz --strip-debug --strip-producers -o "$WASM_OPT" "$WASM_IN"

STAGE=web/bevy-viewer
echo "==> staging $STAGE"
rm -rf "$STAGE"
mkdir -p "$STAGE/build"
# The CLI copies the custom web/index.html but leaves the
# {% entrypoint %} placeholder unsubstituted in bundle output.
sed 's|{% entrypoint %}|./build/bevy-viewer|' \
    target/bevy_web/web-release/bevy-viewer/index.html > "$STAGE/index.html"
cp "$BUNDLE/bevy-viewer.js" "$STAGE/build/"
cp "$WASM_OPT" "$STAGE/build/bevy-viewer_bg.wasm"

echo "==> sizes"
ls -la "$STAGE/build/"
gzip -k -9 "$STAGE/build/bevy-viewer_bg.wasm"
echo "gzipped wasm: $(du -b "$STAGE/build/bevy-viewer_bg.wasm.gz" | cut -f1)"
rm "$STAGE/build/bevy-viewer_bg.wasm.gz"
PORT=$(project-ports --json 2>/dev/null | grep -o '"port": [0-9]*' | grep -o '[0-9]*') || PORT=8815
echo "==> done; restart scene-api, then open http://127.0.0.1:${PORT}/bevy-viewer/"
