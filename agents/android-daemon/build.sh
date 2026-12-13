#!/usr/bin/env bash
# Compiles the Oxium Android `app_process` micro-daemon into a tiny standalone DEX (<150 KB).
# Requires ANDROID_HOME / ANDROID_SDK_ROOT (for android.jar + d8) and kotlinc.
set -euo pipefail

SDK_ROOT="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [[ -z "$SDK_ROOT" ]]; then
  echo "error: set ANDROID_HOME or ANDROID_SDK_ROOT to compile oxium-agent.dex" >&2
  exit 1
fi

PLATFORM_JAR="$(ls -1d "$SDK_ROOT"/platforms/android-*/android.jar | sort -V | tail -n 1)"
D8_BIN="$(ls -1 "$SDK_ROOT"/build-tools/*/d8 | sort -V | tail -n 1)"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BUILD_DIR="$SCRIPT_DIR/build"
rm -rf "$BUILD_DIR"
mkdir -p "$BUILD_DIR/classes" "$BUILD_DIR/dex"

kotlinc "$SCRIPT_DIR/src/main/kotlin/dev/oxium/agent/Main.kt" \
  -classpath "$PLATFORM_JAR" \
  -include-runtime \
  -no-reflect \
  -d "$BUILD_DIR/oxium-agent.jar"

"$D8_BIN" --release \
  --min-api 28 \
  --lib "$PLATFORM_JAR" \
  --output "$BUILD_DIR/dex" \
  "$BUILD_DIR/oxium-agent.jar"

mv "$BUILD_DIR/dex/classes.dex" "$BUILD_DIR/oxium-agent.dex"
echo "[OK] Built $BUILD_DIR/oxium-agent.dex ($(wc -c < "$BUILD_DIR/oxium-agent.dex") bytes)"
