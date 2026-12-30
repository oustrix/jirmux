# Bundle, signing and releases

Read before changing the bundle, its signature or entitlements, the updater, `scripts/release.sh`, `scripts/bin/codesign` or the release workflow.

## Rules

- The bundle is signed ad hoc as a whole (`bundle.macOS.signingIdentity: "-"`): with only the binary signed by the linker, macOS refuses its notifications without a word. It refuses those of an app run from a temporary folder too. The hardened runtime needs `Entitlements.plist` for the microphone. macOS knows an ad hoc signature by its hash, so an update would lose the microphone's permission: `scripts/bin/codesign`, put before the real one by `npm run tauri`, names the app by its identifier (the designated requirement); the release is not published without it. Build only with `npm run tauri`
- Releases and updates: `tauri-plugin-updater`, endpoint `releases/latest/download/latest.json`, pubkey in `plugins.updater.pubkey`; `scripts/release.sh X.Y.Z` makes a release (bumps versions, commits, tags, does not push), `.github/workflows/release.yml` builds on a `v*` tag; the frontend calls plugins only through `src/updater.ts` and `src/dialog.ts`
