#!/usr/bin/env bash
# Put Flask and its packages (requirements.txt) beside app.py, as a Lemmas
# function ships them: the packages' own files, no compiled extensions, no
# metadata. pip runs from a throwaway venv, so a system Python that refuses
# installs (PEP 668) is not in the way. As Lemmas's cap/test/flask.sh.
#   ./vendor.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
venv="$(mktemp -d)"
trap 'rm -rf "$venv"' EXIT
python3 -m venv "$venv"
"$venv/bin/pip" install -q --disable-pip-version-check --no-deps --target "$here" -r "$here/requirements.txt"
rm -rf "$here"/bin "$here"/*.dist-info
find "$here" \( -name '*.so' -o -name '__pycache__' \) -prune -exec rm -rf {} +
echo "vendor.sh: $(cd "$here" && ls -d */ | grep -v templates/ | tr -d / | tr '\n' ' ')beside app.py"
