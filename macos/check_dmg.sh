#!/bin/bash
# Verify the exact DMG and the signed provenance, not just a file named by a sidecar.
set -euo pipefail
[[ $# -eq 1 ]] || { echo 'Usage: bash macos/check_dmg.sh Tingzi-<version>-macos.dmg' >&2; exit 2; }
DIR="$(cd "$(dirname "$1")" && pwd)"
NAME="$(basename "$1")"
DMG="$DIR/$NAME"
[[ "$NAME" == Tingzi-*-macos.dmg && -f "$DMG" ]] || { echo "Unexpected or missing DMG: $NAME" >&2; exit 1; }
# build.sh writes a single canonical checksum line. Reject a checksum file
# that verifies some other file in the same directory instead of this DMG.
(cd "$DIR" && shasum -a 256 "$NAME" | cmp - "$NAME.sha256")
echo "DMG checksum: $(shasum -a 256 "$DMG" | cut -d' ' -f1)"
hdiutil verify "$DMG" -quiet
TMP="$(mktemp -d)"
MOUNT="$TMP/mount"
COPY="$TMP/copy"
mkdir "$MOUNT" "$COPY"
attached=false
cleanup() {
  # Do not traverse an attached volume if detach fails. Preserve the error.
  if [[ "$attached" == true ]]; then hdiutil detach "$MOUNT" -quiet || return 1; fi
  rm -rf "$TMP"
}
trap 'rc=$?; cleanup || exit 1; exit "$rc"' EXIT
hdiutil attach "$DMG" -nobrowse -readonly -mountpoint "$MOUNT" >/dev/null
attached=true
test "$(readlink "$MOUNT/Applications")" = /Applications
APP="$MOUNT/Tingzi.app"
PLIST="$APP/Contents/Info.plist"
lipo "$APP/Contents/MacOS/Tingzi" -verify_arch arm64 x86_64
codesign --verify --all-architectures --strict "$APP"
value() { plutil -extract "$1" raw "$PLIST"; }
VERSION="$(value CFBundleShortVersionString)"
test "$NAME" = "Tingzi-$VERSION-macos.dmg"
test "$(value CFBundleIdentifier)" = app.tingzi.voice
test "$(value CFBundleVersion)" = "$VERSION"
SOURCE_SHA="$(value TingziSourceCommit)"
SOURCE_STATE="$(value TingziSourceState)"
[[ "$SOURCE_SHA" =~ ^[0-9a-f]{40}$ && ( "$SOURCE_STATE" == clean || "$SOURCE_STATE" == modified ) ]]
if [[ -n "${TINGZI_EXPECTED_SHA:-}" && ( "$SOURCE_SHA" != "$TINGZI_EXPECTED_SHA" || "$SOURCE_STATE" != clean ) ]]; then
  echo "Unexpected signed source: expected=$TINGZI_EXPECTED_SHA actual=$SOURCE_SHA state=$SOURCE_STATE" >&2
  exit 1
fi
ditto "$APP" "$COPY/Tingzi.app"
codesign --verify --all-architectures --strict "$COPY/Tingzi.app"
echo "Verified package: version=$VERSION commit=$SOURCE_SHA state=$SOURCE_STATE arch=arm64,x86_64 mounted_signature=pass copied_signature=pass"
echo "Package checks do not test Developer ID, notarization, Gatekeeper acceptance, hardware or GUI."
