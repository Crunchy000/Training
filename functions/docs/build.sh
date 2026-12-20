#!/usr/bin/env bash
# ../docs.wasm: Lab's document calls (src/lab/, Lab's db/src/docs.rs and
# fail.rs) for the page. Needs Rust with the wasm32-unknown-unknown target
# (rustup target add wasm32-unknown-unknown).
set -euo pipefail
cd "$(dirname "$0")"
cargo build -q --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/docs.wasm ../docs.wasm
ls -l ../docs.wasm
