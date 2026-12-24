#!/bin/sh
set -eu

# Compile the Rust library using the exact dependencies in Cargo.lock.
cargo build --locked --target wasm32-unknown-unknown --target-dir target --release

# Wrap the core module as a component so Wormation can call its exports.
wasm-tools component new target/wasm32-unknown-unknown/release/guest.wasm -o plugin.wasm
