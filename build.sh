#!/bin/sh
# Build the Router CAM panel plugin for SolidCraft: Rust -> wasm module -> component, then check and test it.
#   router-cam-core      the CAM code (a library with native tests)
#   router-cam-src  the panel plugin's glue; router-cam is its package
# Needs: rustup (brew, keg-only), the wasm32-unknown-unknown target, wasm-tools, solidcraft-cli.
set -e
# keep this computer's folder names out of the built plugin
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$(cd "$(dirname "$0")" && pwd)=/router-cam"
export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
cd "$(dirname "$0")"
(cd router-cam-core && cargo test)
(cd router-cam-src && cargo build --release --target wasm32-unknown-unknown)
wasm-tools component new router-cam-src/target/wasm32-unknown-unknown/release/router_cam.wasm -o router-cam/router-cam.wasm
solidcraft-cli plugin check router-cam
# under a scratch HOME: a design with no job starts with the user's saved tool library, which
# command-line runs would otherwise read from (and write to) the real one
HOME="$(mktemp -d)" ./make-test-design.sh   # the stored-job designs must come from this build
./test-new-design.sh   # what one design leaves for the next
./test-stock-body.sh   # the stock shown as a body in the design
solidcraft-cli plugin test router-cam --require-cases

# The zip for Preferences > Plugins > Install plugin... (the app's dialog is where the folder is approved;
# installing from the command line without `approve` takes the folder away)
mkdir -p dist && rm -f dist/router-cam.zip
(cd router-cam && zip -q -r ../dist/router-cam.zip plugin.json router-cam.wasm icons && cd .. && zip -q dist/router-cam.zip LICENSE THIRD-PARTY-LICENSES.txt)
echo "dist/router-cam.zip"
