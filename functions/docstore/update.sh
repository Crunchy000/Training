#!/usr/bin/env bash
# Copy Lab's native document store into lab/: ./update.sh PATH-TO-LAB-CHECKOUT
#
# lab/ is Lab's core/guest/linux/docstore crate (its src/ unchanged), with
# the two files it takes from Lab's core/src/ (the verified key ranges and
# SHA-256) beside it, so its #[path]s point at them.
set -euo pipefail
lab="${1:?usage: ./update.sh PATH-TO-LAB}"
cd "$(dirname "$0")"
rm -rf lab && mkdir -p lab/src lab/core
cp "$lab"/core/guest/linux/docstore/src/*.rs lab/src/
cp "$lab"/core/src/dockeys.rs "$lab"/core/src/sha256.rs lab/core/
# And the db task's REST calls, errors and answers (rest.rs, fail.rs, native.rs, wire.rs), for lib.rs.
mkdir -p lab/db && cp "$lab"/core/guest/linux/db/src/{rest,fail,native,wire}.rs lab/db/
sed -i 's|#\[path = "../../../../src/\([a-z0-9]*\.rs\)"\]|#[path = "../core/\1"]|' lab/src/lib.rs
# Its Cargo.toml, without [workspace] (it is a dependency here).
grep -v '^\[workspace\]$' "$lab"/core/guest/linux/docstore/Cargo.toml > lab/Cargo.toml
echo "lab/ is Lab's $(git -C "$lab" rev-parse --short HEAD)" | tee lab/FROM
