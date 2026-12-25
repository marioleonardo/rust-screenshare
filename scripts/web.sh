#!/bin/sh
# Compila la pagina web in crates/web/dist, che il relay e l'app desktop incorporano.
# Serve: rustup target add wasm32-unknown-unknown; cargo install wasm-bindgen-cli --version 0.2.130
set -eu
cd "$(dirname "$0")/.."
cargo build -p web --profile web --target wasm32-unknown-unknown
target=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
wasm-bindgen --target web --no-typescript --out-dir crates/web/dist "$target/wasm32-unknown-unknown/web/web.wasm"
cp crates/web/static/* crates/web/dist/
