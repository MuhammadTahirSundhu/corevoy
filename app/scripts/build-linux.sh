#!/bin/bash
# Builds the one installer for Linux (Ubuntu 24.04, Debian 13 or newer): window, background program,
# command line and the helper for closed spaces inside.
# Use: scripts/build-linux.sh   on Ubuntu 24.04. The screens must be built before: (cd ui && npm ci && npm run build)
# TAURI = path of the Tauri program, if it is not in ui/node_modules.       Result: target/release/bundle/deb/
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f ui/dist/index.html ] || { echo "Build the screens first: cd ui && npm ci && npm run build"; exit 1; }
[ -z "$(find ui/src ui/index.html -newer ui/dist/index.html -print -quit)" ] || { echo "The screens are older than their source. Build them again: cd ui && npm run build"; exit 1; }
# No folder names of the PC that builds this in the programs.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=home"$'\x1f'"--remap-path-prefix=$PWD=app"$'\x1f'"--remap-path-prefix=$HOME/.cargo/registry/src=lib"
echo "== Helper"; cargo build -p ps-guest --release --target x86_64-unknown-linux-musl --target-dir target/linux
# One by one: a test feature of another part must never get into the shipped programs.
echo "== Background program"; cargo build -p ps-daemon --release
echo "== Command line"; cargo build -p ps-cli --release
mkdir -p target/ship
install -m 755 target/linux/x86_64-unknown-linux-musl/release/ps-guest target/release/corevoy-service target/release/voy target/ship/
if grep -q -a -e '--fake-spaces' target/ship/corevoy-service; then echo "The background program has test parts in it"; exit 1; fi
echo "== Window and installer"; "${TAURI:-ui/node_modules/.bin/tauri}" build --config src-tauri/tauri.linux-bundle.conf.json
for f in target/ship/* target/release/corevoy; do if grep -q -a -F -e "$HOME/.cargo/registry" -e "$PWD/" "$f"; then echo "$f has folder names of this PC in it"; exit 1; fi; done
sha256sum target/release/bundle/deb/*.deb
