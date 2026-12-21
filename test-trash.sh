#!/bin/zsh
# Tests "Move to Trash", "Put back" and moving to another drive on throwaway disk images, so your own files are never touched.
set -euo pipefail
cd "${0:A:h}"; export PATH="$HOME/.cargo/bin:$PATH"
T=$(mktemp -d); V="/Volumes/DisklyTest$$"; D="/Volumes/DisklyDest$$"
trap 'hdiutil detach "$V" -quiet || true; hdiutil detach "$D" -quiet || true; rm -rf "$T"' EXIT
hdiutil create -quiet -size 80m -fs APFS -volname "${V:t}" "$T/test.dmg"
hdiutil attach -quiet -nobrowse "$T/test.dmg"
hdiutil create -quiet -size 80m -fs APFS -volname "${D:t}" "$T/dest.dmg"
hdiutil attach -quiet -nobrowse "$T/dest.dmg"
DISKLY_TEST_VOLUME="$V" DISKLY_TEST_DEST="$D" cargo test trash_and_put_back -- --ignored
