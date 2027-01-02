#!/usr/bin/env bash
# Builds the gomobile AAR for the in-process Yggdrasil node and places it
# where the Gradle project consumes it. Run inside the builder container
# (Go, gomobile, JDK 21, Android SDK platform 24, and the NDK on PATH as
# ANDROID_NDK_HOME); CI runs the same script on the release runner.
set -euo pipefail

cd "$(dirname "$0")/.."

output="src-tauri/gen/android/app/libs/yggstackmobile.aar"
mkdir -p "$(dirname "$output")"

command -v gomobile >/dev/null || {
  echo "::error::gomobile not found; run this inside the builder container (see docs/release.md)." >&2
  exit 1
}
if [ -z "${ANDROID_NDK_HOME:-}" ]; then
  for d in "${ANDROID_HOME:-/opt/android-sdk}"/ndk/*/; do
    [ -d "$d" ] && ANDROID_NDK_HOME="${d%/}"
  done
fi
: "${ANDROID_NDK_HOME:?ANDROID_NDK_HOME must point at the Android NDK.}"
export ANDROID_NDK_HOME
# `gomobile init` installs gobind into GOPATH/bin, which is not on PATH
# in every environment this script runs in.
export PATH="$(go env GOPATH)/bin:$PATH"

# Modern gomobile refuses to bind unless x/mobile is a tool dependency
# of the module; that directive is committed in android/yggstackmobile/go.mod.
# yggdrasil-go's anet dependency uses //go:linkname, which Go 1.23+ rejects
# unless the Android linker check is disabled.
gomobile init
(cd android/yggstackmobile && gomobile bind \
  -target=android/arm64 \
  -androidapi 24 \
  -javapkg=com.number0.hermesyggapp \
  -ldflags=-checklinkname=0 \
  -o "../../$output" \
  .)

echo "Built $output"
