#!/usr/bin/env bash
# Verifies that VERSION, Cargo.toml, and pyproject.toml declare the exact same SemVer release version.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXPECTED="$(tr -d '[:space:]' < "$ROOT_DIR/VERSION")"

CARGO_VER="$(python3 - <<'PY'
import tomllib, pathlib
data = tomllib.loads(pathlib.Path("Cargo.toml").read_text())
ws_ver = data["workspace"]["package"]["version"]
for name, spec in data["workspace"]["dependencies"].items():
    if name.startswith("oxium-") and isinstance(spec, dict) and "version" in spec:
        spec_ver = spec["version"]
        if spec_ver != ws_ver:
            raise SystemExit(f"internal workspace dep {name} version {spec_ver} != {ws_ver}")
print(ws_ver)
PY
)"

PY_VER="$(python3 -c '
import tomllib, pathlib
data = tomllib.loads(pathlib.Path("pyproject.toml").read_text())
print(data["project"]["version"])
')"

NODE_VER="$(python3 -c '
import json, pathlib
root = json.loads(pathlib.Path("packages/oxium/package.json").read_text())
ver = root["version"]
for dep_name, dep_ver in root.get("optionalDependencies", {}).items():
    if dep_name.startswith("oxium-") and dep_ver != ver:
        raise SystemExit(f"optionalDependency {dep_name} version {dep_ver} != {ver}")
for manifest in sorted(pathlib.Path("packages/oxium/npm").glob("*/package.json")):
    pkg = json.loads(manifest.read_text())
    pkg_ver = pkg["version"]
    if pkg_ver != ver:
        raise SystemExit(f"{manifest} version {pkg_ver} != {ver}")
print(ver)
')"

if [[ "$EXPECTED" != "$CARGO_VER" || "$EXPECTED" != "$PY_VER" || "$EXPECTED" != "$NODE_VER" ]]; then
  echo "error: version mismatch! VERSION=$EXPECTED Cargo.toml=$CARGO_VER pyproject.toml=$PY_VER package.json=$NODE_VER" >&2
  exit 1
fi

if [[ -n "${GITHUB_REF_NAME:-}" && "${GITHUB_REF_NAME}" == v* ]]; then
  TAG_VER="${GITHUB_REF_NAME#v}"
  if [[ "$TAG_VER" != "$EXPECTED" ]]; then
    echo "error: git tag ${GITHUB_REF_NAME} does not match VERSION=${EXPECTED}" >&2
    exit 1
  fi
fi

echo "[OK] Release version synchronized at v${EXPECTED}"
