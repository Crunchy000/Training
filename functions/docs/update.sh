#!/usr/bin/env bash
# Copy Lab's document calls into src/lab/: ./update.sh PATH-TO-LAB-CHECKOUT
set -euo pipefail
lab="${1:?usage: ./update.sh PATH-TO-LAB}"
cd "$(dirname "$0")"
cp "$lab/core/guest/linux/db/src/docs.rs" "$lab/core/guest/linux/db/src/fail.rs" src/lab/
echo "src/lab/ is Lab's $(git -C "$lab" rev-parse --short HEAD)"
