#!/usr/bin/env bash
# The interpreters the lab runs, unmodified prebuilt WASI 0.1 builds, into
# web/ (not committed). Pinned by URL and SHA-256; cached in .cache/.
#   web/python.wasm  CPython 3.12.0 (VMware Wasm Labs' webassembly-language-
#                    runtimes; its stdlib is packed inside with wasi-vfs)
#   web/ruby.wasm    CRuby 3.4 (ruby.wasm 2.10.1, "full" profile), and
#   web/ruby-lib.img.gz  its standard library (lib/ruby/3.4.0), packed by
#                    pack.mjs as a disk image mounted read-only when ruby runs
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
fetch "https://github.com/ruby/ruby.wasm/releases/download/2.10.1/ruby-3.4-wasm32-unknown-wasip1-full.tar.gz" \
  440f9a48a3bae258c70de610f7a78cfc56b536bdb9b81ef750f8d3918382515e .cache/ruby-full.tar.gz
RUBY=ruby-3.4-wasm32-unknown-wasip1-full/usr/local
if ! echo "348305ee0b4e4cdb84ec169223e33721899548577a42a421725b71e481afff11  .cache/ruby.wasm" | sha256sum -c --status 2> /dev/null || [[ ! -f .cache/ruby-lib.img.gz ]]; then
  rm -rf .cache/ruby-x && mkdir -p .cache/ruby-x
  tar xzf .cache/ruby-full.tar.gz -C .cache/ruby-x "$RUBY/bin/ruby" "$RUBY/lib/ruby/3.4.0"
  cp ".cache/ruby-x/$RUBY/bin/ruby" .cache/ruby.wasm
  echo "348305ee0b4e4cdb84ec169223e33721899548577a42a421725b71e481afff11  .cache/ruby.wasm" | sha256sum -c --status
  # The standard library, without what needs RubyGems (the lab runs ruby --disable-gems).
  node pack.mjs ".cache/ruby-x/$RUBY/lib/ruby/3.4.0" .cache/ruby-lib.img.gz bundler bundler.rb rubygems rubygems.rb rdoc rdoc.rb irb irb.rb reline reline.rb syntax_suggest syntax_suggest.rb
  rm -rf .cache/ruby-x
fi
fetch "https://github.com/quickjs-ng/quickjs/releases/download/v0.18.0/qjs-wasi.wasm" \
  2c218412cb8b17e46ee91bea7556ec38f5b9b6bd6312fddd3ceeed14aa71eaaa .cache/qjs.wasm
cp .cache/python.wasm .cache/ruby.wasm .cache/ruby-lib.img.gz .cache/qjs.wasm web/
