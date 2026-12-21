#!/bin/zsh
# Builds, signs, notarizes and checks dist/Diskly.dmg for other Macs.
# Needs the team's Developer ID Application certificate and the notary login saved as "diskly".
set -euo pipefail
cd "${0:A:h}"
TEAM=773VX9J2VD PROFILE=diskly
ID=$(security find-identity -v -p codesigning | grep "Developer ID Application: .*($TEAM)" | head -1 | awk '{print $2}') || true
[[ -n $ID ]] || { echo "Missing: a valid Developer ID Application certificate for team $TEAM in the keychain."; exit 1; }
xcrun notarytool history --keychain-profile $PROFILE >/dev/null 2>&1 || { echo "Missing or not working: the notary login. Run: xcrun notarytool store-credentials $PROFILE --team-id $TEAM"; exit 1; }
export SIGN_ID=$ID
./build-app.sh
# Notarize the app first, so the copy dragged out of the DMG also opens offline.
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
ditto -c -k --keepParent dist/Diskly.app "$T/Diskly.zip"
xcrun notarytool submit "$T/Diskly.zip" --keychain-profile $PROFILE --wait
xcrun stapler staple dist/Diskly.app
NOTARY_PROFILE=$PROFILE ./build-dmg.sh
spctl --assess --type execute -vv dist/Diskly.app
spctl --assess --type open --context context:primary-signature -vv dist/Diskly.dmg
xcrun stapler validate dist/Diskly.dmg
