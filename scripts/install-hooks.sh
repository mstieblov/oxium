#!/usr/bin/env bash
# Activates version-controlled Git security hooks (.githooks/) for this repository.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if ! git -C "$ROOT_DIR" rev-parse --git-dir >/dev/null 2>&1; then
  exit 0
fi

chmod +x "$ROOT_DIR/.githooks/pre-commit" \
         "$ROOT_DIR/.githooks/pre-push" \
         "$ROOT_DIR/scripts/scan-secrets.py"

git -C "$ROOT_DIR" config core.hooksPath .githooks
echo "[OK] Git security hooks installed (core.hooksPath -> .githooks)"
