#!/usr/bin/env bash
# Copy Lemmas's native document store into lemmas/: ./update.sh PATH-TO-LAB-CHECKOUT
#
# lemmas/ is Lemmas's core/guest/linux/docstore crate (its src/ unchanged), with
# the two files it takes from Lemmas's core/src/ (the verified key ranges and
# SHA-256) beside it, so its #[path]s point at them.
set -euo pipefail
lemmas="${1:?usage: ./update.sh PATH-TO-LAB}"
cd "$(dirname "$0")"
rm -rf lemmas && mkdir -p lemmas/src lemmas/core
cp "$lemmas"/core/guest/linux/docstore/src/*.rs lemmas/src/
cp "$lemmas"/core/src/dockeys.rs "$lemmas"/core/src/sha256.rs lemmas/core/
# And the db task's REST calls, errors and answers (rest.rs, fail.rs, native.rs, wire.rs), for lib.rs.
mkdir -p lemmas/db && cp "$lemmas"/core/guest/linux/db/src/{rest,fail,native,wire}.rs lemmas/db/
sed -i 's|#\[path = "../../../../src/\([a-z0-9]*\.rs\)"\]|#[path = "../core/\1"]|' lemmas/src/lib.rs
# Its Cargo.toml, without [workspace] (it is a dependency here).
grep -v '^\[workspace\]$' "$lemmas"/core/guest/linux/docstore/Cargo.toml > lemmas/Cargo.toml
echo "lemmas/ is Lemmas's $(git -C "$lemmas" rev-parse --short HEAD)" | tee lemmas/FROM
