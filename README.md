# Diskly

Tracks what fills your Mac's SSD day by day, and cleans it up safely. Rust, Tauri 2, and the SQLite and WebKit that ship with macOS.

    ./build-app.sh          # builds and signs dist/Diskly.app
    ./build-dmg.sh          # packs it into dist/Diskly.dmg
    cargo test              # uses made-up folders only, never your files
    ./test-trash.sh         # Trash and Put back, on a throwaway disk image

Rust is in `~/.cargo`; run `. "$HOME/.cargo/env"` first if `cargo` isn't found.

## Safety rules
- Files go to the Trash. Only "Empty Trash" and the listed system tools delete for good, and both ask first.
- `refusal()` in `src/clean.rs` checks every removal. It blocks system folders, keys, mail, Photos libraries, symbolic links and your exclusions.
- Nothing is sent anywhere. History is in `~/Library/Application Support/app.diskly.mac`.

## Layout
`scan.rs` disk scan · `db.rs` history, changes, forecast · `clean.rs` cleanup, duplicates, apps · `photo.rs` similar photos and previews · `watch.rs` changed folders · `mac.rs` notifications, folder picker · `health.rs` SSD data · `main.rs` app, menu bar, schedule · `ui/` interface

## Selling it
The default signature only suits this Mac. To share it, join the Apple Developer Program, then:

    export SIGN_ID="Developer ID Application: NAME (TEAM)" NOTARY_PROFILE=diskly
    ./build-app.sh && ./build-dmg.sh

`NOTARY_PROFILE` is the name you gave `xcrun notarytool store-credentials`. `PRIVACY.md` is a draft policy.

## Uninstall
Turn off "Open Diskly at login", quit (⌘Q), then remove the app and the history folder. `rustup self uninstall` removes Rust.
