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

PLUGIN_VER="$(python3 - <<'PY'
import json, pathlib
plugin = json.loads(pathlib.Path("plugins/oxium/.claude-plugin/plugin.json").read_text())
market = json.loads(pathlib.Path(".claude-plugin/marketplace.json").read_text())
p_ver = plugin["version"]
m_entries = [p for p in market.get("plugins", []) if p.get("name") == "oxium"]
if len(m_entries) != 1:
    raise SystemExit(f"expected 1 oxium entry in .claude-plugin/marketplace.json, found {len(m_entries)}")
m_ver = m_entries[0]["version"]
if p_ver != m_ver:
    raise SystemExit(f"plugin.json version {p_ver} != marketplace.json version {m_ver}")
print(p_ver)
PY
)"

for skill in oxium-spec-writer oxium-netmock; do
  if ! cmp -s "$ROOT_DIR/.agents/skills/$skill/SKILL.md" "$ROOT_DIR/plugins/oxium/skills/$skill/SKILL.md"; then
    echo "error: plugins/oxium/skills/$skill/SKILL.md drifted from .agents/skills/$skill/SKILL.md" >&2
    exit 1
  fi
done

if [[ "$EXPECTED" != "$CARGO_VER" || "$EXPECTED" != "$PY_VER" || "$EXPECTED" != "$NODE_VER" || "$EXPECTED" != "$PLUGIN_VER" || "$JVM_MISMATCH" -ne 0 ]]; then
  echo "error: version mismatch! VERSION=$EXPECTED Cargo.toml=$CARGO_VER pyproject.toml=$PY_VER package.json=$NODE_VER plugin=$PLUGIN_VER jvm=($JVM_VER)" >&2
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
