#!/bin/zsh
# Tests "Move to Trash" and "Put back" on a throwaway disk image, so your own Trash is never touched.
set -euo pipefail
cd "${0:A:h}"; export PATH="$HOME/.cargo/bin:$PATH"
T=$(mktemp -d); V="/Volumes/DisklyTest$$"
trap 'hdiutil detach "$V" -quiet || true; rm -rf "$T"' EXIT
hdiutil create -quiet -size 30m -fs APFS -volname "${V:t}" "$T/test.dmg"
hdiutil attach -quiet -nobrowse "$T/test.dmg"
DISKLY_TEST_VOLUME="$V" cargo test trash_and_put_back -- --ignored
