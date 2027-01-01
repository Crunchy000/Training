#!/usr/bin/env bash
# Stage the whole site into _site/, as GitHub Pages serves it: the landing
# page (site/) at the root, the Kubernetes course at /kubernetes/ and the
# playgrounds at /playground/, the functions course at /functions/, the 3D
# pages at /3d/, the globe at /globe/, the page of animated emoji at
# /liftoff/, the header of tiled emoji at /emoji/, the sites with films at /films/ and the pages lit by a gradient
# at /gradients/. Run kubernetes/build.sh and functions/docstore/build.sh first.
#   ./site.sh [version]     stage (version: the cache-busting stamp, default "dev")
#   ./site.sh serve         stage, then serve on http://localhost:8000
set -euo pipefail
cd "$(dirname "$0")"
rm -rf _site && mkdir -p _site/kubernetes _site/playground _site/functions/lib
cp site/* _site/
(cd kubernetes/web && cp *.html *.js *.css *.wasm *.img.gz ../../_site/kubernetes/ && cp -r kube ../../_site/kubernetes/)
cp playground/*.html playground/*.css playground/*.js _site/playground/
cp functions/*.html functions/*.css functions/*.js functions/docstore.wasm _site/functions/ && cp functions/lib/* _site/functions/lib/
# Lab's console's field code, for the Databases tab's grid (functions/docstore/update.sh copies it).
mkdir -p _site/functions/console && cp functions/console/*.js _site/functions/console/
# The 3D pages are whole as they are (3d/README.md).
cp -r 3d _site/3d && rm _site/3d/README.md
# And so are the globe's (globe/README.md).
cp -r globe _site/globe && rm _site/globe/README.md
# And the page of animated emoji (liftoff/README.md).
cp -r liftoff _site/liftoff && rm _site/liftoff/README.md
# And the header of tiled emoji (emoji/README.md).
cp -r emoji _site/emoji && rm _site/emoji/README.md
# And the sites with a film behind the title (films/README.md).
cp -r films _site/films && rm _site/films/README.md
# And the pages lit by a gradient, with its chooser (gradients/README.md).
cp -r gradients _site/gradients && rm _site/gradients/README.md
# Pages caches every file for 10 minutes: version each reference so a
# browser never mixes a new page with old modules.
if [[ "${1:-dev}" == serve ]]; then
  cd _site && python3 -m http.server 8000
else
  python3 stamp.py _site "${1:-dev}"
fi
