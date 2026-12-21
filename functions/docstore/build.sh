#!/usr/bin/env bash
# ../docstore.wasm: Lemmas's native document store (lemmas/, from Lemmas's
# core/guest/linux/docstore) for the page. Needs Rust with the
# wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown).
set -euo pipefail
cd "$(dirname "$0")"
cargo build -q --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/docstore_page.wasm ../docstore.wasm
ls -l ../docstore.wasm
