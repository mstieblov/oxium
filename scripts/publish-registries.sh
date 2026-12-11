#!/usr/bin/env bash
# Publishes Oxium across crates.io (10 Rust crates in topological order), npm (`oxium`), and PyPI (`oxium`).
# Pass `--dry-run` to validate all package tarballs locally without uploading.
set -euo pipefail

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

DRY_RUN=0
if [[ "${1:-}" == "--dry-run" ]]; then
  DRY_RUN=1
fi

./scripts/check-version.sh

CRATES=(
  oxium-protocol
  oxium-adb
  oxium-ios
  oxium-netmock
  oxium-recorder
  oxium-reporter
  oxium-core
  oxium-mcp
  oxium-cli
  oxium-sdk
)

echo "=== [1/3] Rust Crates (crates.io) ==="
for crate in "${CRATES[@]}"; do
  if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "  -> Validating crate manifest & file list: $crate"
    case "$crate" in
      oxium-protocol|oxium-adb|oxium-ios|oxium-netmock)
        cargo package -p "$crate" --no-verify --allow-dirty
        ;;
      *)
        cargo package --list -p "$crate" --allow-dirty >/dev/null
        ;;
    esac
  else
    echo "  -> Publishing crate to crates.io: $crate"
    cargo publish -p "$crate"
    sleep 12
  fi
done

echo "=== [2/3] TypeScript / Node.js SDK (npmjs.com/package/oxium) ==="
pushd packages/oxium >/dev/null
npm run build
if [[ "$DRY_RUN" -eq 1 ]]; then
  npm pack --dry-run
else
  npm publish --access public
fi
popd >/dev/null

echo "=== [3/3] Python SDK (pypi.org/project/oxium) ==="
if [[ "$DRY_RUN" -eq 1 ]]; then
  maturin sdist --out target/wheels
else
  maturin publish
fi

echo "[OK] All Oxium packages processed successfully!"
