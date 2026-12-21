# Diskly

Tracks what fills your Mac's SSD day by day, and cleans it up safely. Rust, Tauri 2, and the SQLite and WebKit that ship with macOS.

    ./build-app.sh          # builds and signs dist/Diskly.app
    ./build-dmg.sh          # packs it into dist/Diskly.dmg
    cargo test              # uses made-up folders only, never your files
    ./test-trash.sh         # Trash, Put back and moving to a drive, on throwaway disk images
    ./release.sh            # signs, notarizes and checks dist/Diskly.dmg (needs your Developer ID)

Rust is in `~/.cargo`; run `. "$HOME/.cargo/env"` first if `cargo` isn't found.

## Safety rules
- Files go to the Trash. Only "Empty Trash" and the listed system tools delete for good, and both ask first.
- `refusal()` in `src/clean.rs` checks every removal. It blocks system folders, keys, mail, Photos libraries, symbolic links and your exclusions.
- Moving to another drive copies first, compares every file, and only then moves the original to the Trash.
- Compressing a folder makes a compressed copy, compares every file, swaps it in, and moves the original to the Trash.
- Rules look only at items directly inside the chosen folder, pass the same `refusal()` check, and list every item in Cleanup history.
- The `diskly` command only reads history, except `diskly scan`, which saves a scan like the app does.
- Automatic cleaning is off by default, and takes only safe caches and logs of apps that aren't open.
- The only network request is the weekly update check to GitHub, which can be turned off. An update is installed only if it carries the team's Developer ID signature and passes Apple's check. History is in `~/Library/Application Support/app.diskly.mac`.

## Layout
`scan.rs` disk scan · `db.rs` history, changes, forecast · `clean.rs` cleanup, projects, installers, duplicates, apps · `drives.rs` external drives, checked copies · `update.rs` updates · `photo.rs` similar photos and previews · `watch.rs` changed folders · `mac.rs` notifications, file panels, iCloud · `health.rs` SSD data · `cli.rs` Terminal command · `main.rs` app, menu bar, schedule · `ui/` interface

## Selling it
The default signature only suits this Mac. To share it, join the Apple Developer Program, then:

    export SIGN_ID="Developer ID Application: NAME (TEAM)" NOTARY_PROFILE=diskly
    ./build-app.sh && ./build-dmg.sh

`NOTARY_PROFILE` is the name you gave `xcrun notarytool store-credentials`. `PRIVACY.md` is a draft policy.

## Publishing an update
Diskly checks `github.com/shafikshaon/diskly` releases. Every push to `main` runs the Release workflow (`.github/workflows/release.yml`): it tests, builds `Diskly.dmg`, keeps it as a workflow artifact and publishes release `vX.Y.Z` for the version in `Cargo.toml`, with the DMG attached. Once a version is published, later pushes don't touch it: bump the version in `Cargo.toml`, `tauri.conf.json` and `build-app.sh` to release again.

With the secrets `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `APPLE_ID` and `APPLE_APP_PASSWORD` set, the workflow signs and notarizes with `./release.sh`. Without them the release is a pre-release, refreshed on each push: anyone can download its DMG, but the app doesn't offer it as an update, since it installs only Developer ID–signed ones. Once the secrets are set, the next push replaces the DMG with a signed one and makes it a full release. To release by hand instead, run `./release.sh` and attach `dist/Diskly.dmg` to a release tagged `vX.Y.Z`. The repository must be public for the check to see it.

## Uninstall
Turn off "Open Diskly at login", quit (⌘Q), then remove the app and the history folder. `rustup self uninstall` removes Rust.
