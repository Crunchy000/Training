#!/usr/bin/env bash
# Copy Lab's native document store into lab/: ./update.sh PATH-TO-LAB-CHECKOUT
#
# lab/ is Lab's core/guest/linux/docstore crate (its src/ unchanged), with
# the files it takes from Lab's core/src/ (the verified key ranges, the
# conflict check and SHA-256) beside it, so its #[path]s point at them.
set -euo pipefail
lab="${1:?usage: ./update.sh PATH-TO-LAB}"
cd "$(dirname "$0")"
rm -rf lab && mkdir -p lab/src lab/core
cp "$lab"/core/guest/linux/docstore/src/*.rs lab/src/
for f in $(sed -n 's|^#\[path = "../../../../src/\([a-z0-9]*\.rs\)"\]$|\1|p' lab/src/lib.rs); do cp "$lab/core/src/$f" lab/core/; done
# And the db task's REST calls, errors and answers (rest.rs, fail.rs, native.rs, wire.rs) and automations (autos.rs), for lib.rs.
mkdir -p lab/db && cp "$lab"/core/guest/linux/db/src/{rest,fail,native,wire,autos}.rs lab/db/
sed -i 's|#\[path = "../../../../src/\([a-z0-9]*\.rs\)"\]|#[path = "../core/\1"]|' lab/src/lib.rs
# Its Cargo.toml, without [workspace] (it is a dependency here).
grep -v '^\[workspace\]$' "$lab"/core/guest/linux/docstore/Cargo.toml > lab/Cargo.toml
echo "lab/ is Lab's $(git -C "$lab" rev-parse --short HEAD)" | tee lab/FROM
# And the console's field code (a field's kind, and how a cell shows a value), for the page's grid of a table (../fn.js).
mkdir -p ../console && cp "$lab"/core/console/web/{fields,ui}.js ../console/
echo "console/ is Lab's core/console/web fields.js and ui.js, unchanged, at $(git -C "$lab" rev-parse --short HEAD)" | tee ../console/FROM
