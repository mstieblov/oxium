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
VERSION="$(tr -d '[:space:]' < "$ROOT_DIR/VERSION")"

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

crate_version_live() {
  python3 - "$1" "$2" <<'PY'
import sys, urllib.request
crate, ver = sys.argv[1], sys.argv[2]
req = urllib.request.Request(
    f"https://crates.io/api/v1/crates/{crate}/{ver}",
    headers={"User-Agent": f"oxium-publish/{ver}"},
)
try:
    with urllib.request.urlopen(req, timeout=10) as resp:
        sys.exit(0 if resp.status == 200 else 1)
except Exception:
    sys.exit(1)
PY
}

echo "=== [1/3] Rust Crates (crates.io @ v${VERSION}) ==="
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
    if crate_version_live "$crate" "$VERSION"; then
      echo "  -> [OK] ${crate}@${VERSION} is already live on crates.io — skipping"
      continue
    fi
    while true; do
      echo "  -> Publishing crate to crates.io: ${crate}@${VERSION}"
      OUT_LOG="$(mktemp)"
      if cargo publish -p "$crate" 2>&1 | tee "$OUT_LOG"; then
        rm -f "$OUT_LOG"
        sleep 15
        break
      fi
      if grep -q "429 Too Many Requests" "$OUT_LOG"; then
        echo "  -> [RATE-LIMIT] crates.io rate-limit bucket full; waiting 615s and retrying ${crate}@${VERSION}..."
        rm -f "$OUT_LOG"
        sleep 615
      elif grep -q "already uploaded" "$OUT_LOG"; then
        rm -f "$OUT_LOG"
        break
      else
        cat "$OUT_LOG" >&2
        rm -f "$OUT_LOG"
        exit 1
      fi
    done
  fi
done

echo "=== [2/3] TypeScript / Node.js SDK (npmjs.com/package/oxium @ v${VERSION}) ==="
TRIPLES=(
  linux-x64-gnu
  linux-arm64-gnu
  linux-x64-musl
  linux-arm64-musl
  darwin-arm64
  darwin-x64
  win32-x64-msvc
  win32-arm64-msvc
)
for triple in "${TRIPLES[@]}"; do
  dir="packages/oxium/npm/${triple}"
  pkg="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["name"])' "${dir}/package.json")"
  if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "  -> Validating platform manifest: ${pkg}"
    (cd "$dir" && npm pack --dry-run >/dev/null)
  elif npm view "${pkg}@${VERSION}" version >/dev/null 2>&1; then
    echo "  -> [OK] ${pkg}@${VERSION} is already live on npmjs.org — skipping"
  else
    test -f "${dir}/oxium.${triple}.node" || {
      echo "error: missing ${dir}/oxium.${triple}.node — stage native binaries before publishing live" >&2
      exit 1
    }
    echo "  -> Publishing platform package: ${pkg}@${VERSION}"
    (cd "$dir" && npm publish --access public)
  fi
done
pushd packages/oxium >/dev/null
npm run build
if [[ "$DRY_RUN" -eq 1 ]]; then
  npm pack --dry-run
elif npm view "oxium@${VERSION}" version >/dev/null 2>&1; then
  echo "  -> [OK] oxium@${VERSION} is already live on npmjs.org — skipping"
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
