# Auto-update Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** jirmux shows its version and updates itself from GitHub releases of `oustrix/jirmux` on a button click.

**Architecture:** Official `tauri-plugin-updater` (signature-verified download/install) + `tauri-plugin-process` (relaunch), driven from the frontend through a small `src/updater.ts` state machine and a `useUpdater()` hook; releases built by a tag-triggered GitHub Actions workflow with `tauri-apps/tauri-action`.

**Tech Stack:** Tauri 2 plugins updater/process (Rust crates + `@tauri-apps/plugin-updater`, `@tauri-apps/plugin-process`), `@tauri-apps/api/app` `getVersion()`, React 19, Vitest, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-15-auto-update-design.md`

## Global Constraints

- Update endpoint: `https://github.com/oustrix/jirmux/releases/latest/download/latest.json` (public repo, no auth).
- `plugins.updater.pubkey` in `tauri.conf.json` holds the user's public key; until the user generates it, a clearly marked placeholder string `REPLACE_WITH_TAURI_UPDATER_PUBKEY` — never generate or commit a private key.
- Local `npm run tauri build` must keep working without signing secrets: `bundle.createUpdaterArtifacts` is `false` in `tauri.conf.json`; CI turns it on via a config override.
- CI secrets names: `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
- Install only on explicit click; check silently at startup and every 6 h (`6 * 60 * 60 * 1000` ms).
- Update errors never break the board: shown only in the About block / as a tooltip.
- UI copy in Russian: «Обновить до vX.Y.Z», «Проверить обновления», «Перезапустить», «О приложении», «Установлена последняя версия».
- Existing AGENTS.md constraints still hold; frontend calls plugins only through `src/updater.ts`.

## Review Focus

1. Placeholder pubkey / no release yet / offline → check returns an error state, board unaffected (Task 2 test `check error keeps board usable` via state `error`).
2. Double click on «Обновить» while downloading → no second download (Task 2 test `ignores install while busy`).
3. Periodic check while an update is already available or downloading → does not reset state (Task 2 test `periodic check does not clobber downloading`).
4. Local build without secrets still succeeds (Task 1 verification step).
5. Version strings: plugin returns `0.2.0`; UI shows `v0.2.0` (Task 2 test).

---

### Task 1: Rust plugins, capabilities, updater config

**Files:**
- Modify: `src-tauri/Cargo.toml`, `src-tauri/src/lib.rs`, `src-tauri/tauri.conf.json`, `src-tauri/capabilities/default.json`, `package.json` (add `@tauri-apps/plugin-updater`, `@tauri-apps/plugin-process`)

**Interfaces:**
- Produces: plugins registered (`tauri_plugin_updater::Builder::new().build()`, `tauri_plugin_process::init()`); capability permissions `updater:default`, `process:allow-restart`; `tauri.conf.json` → `"plugins": {"updater": {"pubkey": "REPLACE_WITH_TAURI_UPDATER_PUBKEY", "endpoints": ["https://github.com/oustrix/jirmux/releases/latest/download/latest.json"]}}`, `"bundle": {"createUpdaterArtifacts": false, ...}`.

- [ ] **Step 1:** Add crates `tauri-plugin-updater = "2"`, `tauri-plugin-process = "2"` (desktop target is fine unconditionally — macOS only) and npm packages; register plugins in `lib.rs`; add permissions; add config.
- [ ] **Step 2: Verify** — `cd src-tauri && cargo test && cargo clippy -- -D warnings && cargo fmt --check` clean; `npm run build` clean; `npm run tauri build` succeeds without any `TAURI_SIGNING_*` env and produces `jirmux.app`.
- [ ] **Step 3: Commit** — `git commit -m "updater: register updater/process plugins and config"`

---

### Task 2: Frontend updater state, hook and UI

**Files:**
- Create: `src/updater.ts`, `src/updater.test.ts`, `src/useUpdater.ts`, `src/useUpdater.test.ts`, `src/components/UpdateButton.tsx`, `src/components/AboutBlock.tsx`
- Modify: `src/components/Board.tsx` (header), `src/components/Settings.tsx` (About block), `src/App.tsx` (one `useUpdater()` instance passed to both), `src/styles.css`

**Interfaces:**
- Produces:
  - `updater.ts`: `export type UpdateState = {kind:"idle"} | {kind:"checking"} | {kind:"upToDate"} | {kind:"available"; version: string} | {kind:"downloading"; version: string; pct: number | null} | {kind:"ready"; version: string} | {kind:"error"; message: string}`; `export function formatVersion(v: string): string` (`"0.2.0"` → `"v0.2.0"`, keeps an existing leading `v`); `export async function checkForUpdate(): Promise<Update | null>` (wraps `check()` from `@tauri-apps/plugin-updater`); `export async function install(update: Update, onProgress: (pct: number | null) => void): Promise<void>` (`downloadAndInstall` with Started/Progress/Finished events → pct from contentLength, null when unknown); `export async function restart(): Promise<void>` (`relaunch()` from `@tauri-apps/plugin-process`); `export async function appVersion(): Promise<string>` (`getVersion()`).
  - `useUpdater.ts`: `export function useUpdater(intervalMs = 6*60*60*1000): { version: string | null; state: UpdateState; check: () => void; install: () => void; restart: () => void }` — checks on mount and every `intervalMs`; a periodic/manual check while `downloading` or `ready` is skipped; a background check failure on the silent path sets `error` only if the user triggered it manually, otherwise returns to the previous state (silent); `install` is a no-op unless state is `available`.
  - `UpdateButton` (header): shows `formatVersion(version)` muted; when `available` → button «Обновить до vX.Y.Z»; `downloading` → «Загрузка… N%» disabled; `ready` → «Перезапустить».
  - `AboutBlock` (Settings): «О приложении», version, «Проверить обновления» (disabled while checking/downloading), status line (`upToDate` → «Установлена последняя версия», `error` → message, `available` → «Доступна vX.Y.Z» + «Обновить», progress, `ready` → «Перезапустить»).

- [ ] **Step 1: Tests** (mock `@tauri-apps/plugin-updater`, `@tauri-apps/plugin-process`, `@tauri-apps/api/app` with `vi.mock`):
  - `formatVersion adds v once` — `"0.2.0"`→`"v0.2.0"`, `"v0.2.0"`→`"v0.2.0"`.
  - `install reports percentage` — Started(contentLength 200), Progress(50), Progress(50), Finished → onProgress called with 25, 50, 100; contentLength missing → null.
  - `useUpdater: available after mount check` — check resolves `{version:"0.2.0"}` → state `available`/`0.2.0`; resolves null → `idle` (silent) and manual `check()` → `upToDate`.
  - `check error keeps board usable` — silent check rejects → state stays `idle`; manual check rejects `"boom"` → `error`/`boom`.
  - `ignores install while busy` — install twice quickly → `downloadAndInstall` called once.
  - `periodic check does not clobber downloading` — fake timers; during `downloading` advance interval → `check` not called again, state still `downloading`.
  - `ready after install, restart calls relaunch`.
- [ ] **Step 2:** `npm test` — FAIL.
- [ ] **Step 3: Implement** files above; wire into App/Board/Settings; styles consistent with existing topbar/settings.
- [ ] **Step 4:** `npm test` and `npm run build` — PASS, no warnings.
- [ ] **Step 5: Commit** — `git commit -m "updater: version display, update check and install UI"`

---

### Task 3: Release workflow and docs

**Files:**
- Create: `.github/workflows/release.yml`
- Modify: `README.md` (section «Релизы и обновления»), `AGENTS.md` (one line: updater/release facts)

**Interfaces:**
- Produces: workflow on `push: tags: ['v*']`, `permissions: contents: write`, `runs-on: macos-latest`; steps: checkout, setup-node (lts, npm cache), rust toolchain stable, `npm ci`, `tauri-apps/tauri-action@v0` with env `GITHUB_TOKEN`, `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` from secrets; with `tagName: ${{ github.ref_name }}`, `releaseName: jirmux ${{ github.ref_name }}`, `releaseDraft: false`, `prerelease: false`, `args: --config '{"bundle":{"createUpdaterArtifacts":true}}'` (so `latest.json` + `.app.tar.gz.sig` are uploaded).
- README: generating keys (`npm run tauri signer generate -- -w ~/.tauri/jirmux.key`), where to paste the public key (`plugins.updater.pubkey`), adding the two secrets, releasing (bump `version` in `src-tauri/tauri.conf.json`, `package.json`, `src-tauri/Cargo.toml`; `git tag vX.Y.Z && git push origin vX.Y.Z`), that updates reach only builds that already contain the real pubkey.

- [ ] **Step 1:** Write workflow + docs. Validate YAML parses (`python3 -c "import yaml,sys;yaml.safe_load(open('.github/workflows/release.yml'))"` or `ruby -ryaml`).
- [ ] **Step 2: Commit** — `git commit -m "release workflow and update docs"`
