#!/bin/zsh
# Packs dist/Diskly.app into dist/Diskly.dmg, with a shortcut to Applications.
# With SIGN_ID and NOTARY_PROFILE (from `xcrun notarytool store-credentials`) it also signs and notarizes.
set -euo pipefail
cd "${0:A:h}"
[[ -d dist/Diskly.app ]] || ./build-app.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir "$T/Diskly"; ditto dist/Diskly.app "$T/Diskly/Diskly.app"; ln -s /Applications "$T/Diskly/Applications"
hdiutil create -quiet -ov -format UDZO -volname Diskly -srcfolder "$T/Diskly" dist/Diskly.dmg
if [[ -n ${SIGN_ID:-} ]]; then codesign --sign "$SIGN_ID" --timestamp dist/Diskly.dmg; fi
if [[ -n ${NOTARY_PROFILE:-} ]]; then
  xcrun notarytool submit dist/Diskly.dmg --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple dist/Diskly.dmg
fi
hdiutil verify -quiet dist/Diskly.dmg
