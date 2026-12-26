#!/usr/bin/env bash
# Verifies that VERSION, Cargo.toml, pyproject.toml, packages/oxium/package.json,
# and all packages/oxium/npm/*/package.json manifests declare the exact same SemVer version.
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
opt_deps = {
    k: v for k, v in root.get("optionalDependencies", {}).items()
    if k.startswith("oxium-") or k.startswith("@oxium-rs/")
}
for dep_name, dep_ver in opt_deps.items():
    if dep_ver != ver:
        raise SystemExit(f"optionalDependency {dep_name} version {dep_ver} != {ver}")
manifest_names = set()
for manifest in sorted(pathlib.Path("packages/oxium/npm").glob("*/package.json")):
    pkg = json.loads(manifest.read_text())
    pkg_name = pkg["name"]
    pkg_ver = pkg["version"]
    manifest_names.add(pkg_name)
    if pkg_ver != ver:
        raise SystemExit(f"{manifest} version {pkg_ver} != {ver}")
if set(opt_deps.keys()) != manifest_names:
    raise SystemExit(f"optionalDependencies mismatch: {sorted(opt_deps.keys())} != {sorted(manifest_names)}")
print(ver)
')"

JVM_VER="$(python3 - <<'PY'
import pathlib, re
for path in [
    pathlib.Path("packages/oxium-jvm/build.gradle.kts"),
    pathlib.Path("packages/oxium-kotlin/build.gradle.kts"),
]:
    text = path.read_text()
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
    if not m:
        raise SystemExit(f"missing version in {path}")
    print(m.group(1))
PY
)"

JVM_MISMATCH=0
while IFS= read -r v; do
  if [[ "$v" != "$EXPECTED" ]]; then
    JVM_MISMATCH=1
  fi
done <<< "$JVM_VER"

if [[ "$EXPECTED" != "$CARGO_VER" || "$EXPECTED" != "$PY_VER" || "$EXPECTED" != "$NODE_VER" || "$JVM_MISMATCH" -ne 0 ]]; then
  echo "error: version mismatch! VERSION=$EXPECTED Cargo.toml=$CARGO_VER pyproject.toml=$PY_VER package.json=$NODE_VER jvm=($JVM_VER)" >&2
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
