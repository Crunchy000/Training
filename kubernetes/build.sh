#!/usr/bin/env bash
# Build the Kubernetes course into web/ and run its checks under Node:
# the interpreters (fetch.sh: python.wasm, ruby.wasm, qjs.wasm), the
# bundles (npm: yaml.js, wasi-shim.js, editor.js), then the lab's tests.
#
#   ./build.sh          build + the Node checks
#   ./build.sh serve    the same, then serve web/ on http://localhost:8000
set -euo pipefail
cd "$(dirname "$0")"
./fetch.sh
npm ci --no-audit --no-fund -q && npm run -s build
ls -l web/*.wasm
for t in coreutils kube pip kube-storage kube-nodes kube-course; do
  node "test/$t.mjs" > /dev/null || { echo "test/$t.mjs: FAILED (run it alone to see why)" >&2; exit 1; }
done
echo "coreutils, and the kubernetes lab (docker build, registry, kubectl, services, gateway, pip, config and storage, node resets, course, probes, jobs, daemonsets): PASS"
if [[ "${1:-}" == serve ]]; then
  cd web && python3 -m http.server 8000
fi
