#!/usr/bin/env bash
# The interpreters the lab runs, unmodified prebuilt WASI 0.1 builds, into
# web/ (not committed). Pinned by URL and SHA-256; cached in .cache/.
#   web/python.wasm  CPython 3.12.0 (VMware Wasm Labs' webassembly-language-
#                    runtimes; its stdlib is packed inside with wasi-vfs)
#   web/ruby.wasm    CRuby 3.4 (ruby.wasm 2.10.1, "minimal" profile; no
#                    stdlib, so it runs with --disable-gems)
#   web/qjs.wasm     QuickJS-ng 0.18.0 (qjs-wasi.wasm)
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p .cache
fetch() { # url sha256 file
  if [[ ! -f "$3" ]] || ! echo "$2  $3" | sha256sum -c --status; then
    curl -fsSL --retry 4 -o "$3" "$1"
    echo "$2  $3" | sha256sum -c --status || { echo "fetch.sh: hash mismatch for $3" >&2; rm -f "$3"; exit 1; }
  fi
}
fetch "https://github.com/vmware-labs/webassembly-language-runtimes/releases/download/python%2F3.12.0%2B20231211-040d5a6/python-3.12.0.wasm" \
  e5dc5a398b07b54ea8fdb503bf68fb583d533f10ec3f930963e02b9505f7a763 .cache/python.wasm
fetch "https://github.com/ruby/ruby.wasm/releases/download/2.10.1/ruby-3.4-wasm32-unknown-wasip1-minimal.tar.gz" \
  af1572d0e28e21ecfecc183b7930d7cff36d0f76a779e373ab3c02e7c8426d5d .cache/ruby.tar.gz
if ! echo "9cfd90b86b1b4d27b60cf7251b237de2400afc62f1c3fb53a7fa8e2e3964891d  .cache/ruby.wasm" | sha256sum -c --status 2> /dev/null; then
  tar xzf .cache/ruby.tar.gz -O ruby-3.4-wasm32-unknown-wasip1-minimal/usr/local/bin/ruby > .cache/ruby.wasm
  echo "9cfd90b86b1b4d27b60cf7251b237de2400afc62f1c3fb53a7fa8e2e3964891d  .cache/ruby.wasm" | sha256sum -c --status
fi
fetch "https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-wasi.wasm" \
  2c218412cb8b17e46ee91bea7556ec38f5b9b6bd6312fddd3ceeed14aa71eaaa .cache/qjs.wasm
cp .cache/python.wasm .cache/ruby.wasm .cache/qjs.wasm web/
