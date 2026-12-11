# Node Exit NE-3: delete apps/browser-helper

## Goal

Delete the Node browser helper (`apps/browser-helper`, `@goat2/browser-helper`) and every caller of it, so the
Rust DirectCDP backend (`crates/goat2-host-screen/src/direct_cdp/`) is the only headless agent browser. Scope is
the eleven-row "Remaining callers" audit table of
[2026-12-11-browser-helper-retirement.md](./2026-12-11-browser-helper-retirement.md) (NE-1, #5154).

## Baseline

- `origin/goat2` `8571a6b620` (2026-12-11). Branch `goat2_node-exit-ne3-delete-browser-helper`.
- The NE-1 plan put NE-3 after the NE-2 soak (Linux/Windows runs of the new ops and popups, a nightly with the
  default on). The coordinator ordered NE-3 now; NE-2's blockers B1-B3 stay open below.

## Decisions

- **One backend, no switch.** Real hosts run DirectCDP unless `GOAT2_BROWSER_HELPER=0`; `GOAT2_HEADLESS_CDP_DIRECT`
  and its `HeadlessBackend` choice are gone. Fake-engine hosts get no headless browser (before, they got one only
  through `GOAT2_BROWSER_HELPER_ENTRY` or `GOAT2_HEADLESS_CDP_DIRECT=1`, which nothing in the repository set;
  observed with `git grep` at the baseline).
- **Module rename.** `screen/browser_helper` became `screen/headless_browser`: `HeadlessBrowser` (was
  `BrowserHelperClient`), `HeadlessBrowserConfig` (executable and cache root only), `HeadlessReadiness`,
  `HostOptions::headless_browser`. `FallbackTabPort`, `lazy_install.rs` and the Playwright cache scan stay. The
  Node generation, JSONL IO, init backoff, browser probe cache and entry discovery are deleted. Wire values stay:
  `helper_unavailable` and `TabUnavailableReason::HelperUnavailable` are contract identifiers.
- **Env names.** DirectCDP still reads `GOAT2_BROWSER_HELPER`, `GOAT2_BROWSER_HELPER_EXECUTABLE` and
  `GOAT2_BROWSER_HELPER_SANDBOX` (NE-4 may rename them). `_ENTRY`, `_NODE` and `_RUN_AS_NODE` are gone from the
  host runtime keys (`crates/goat2-engine-api/src/process.rs`). The sandbox opt-out doc moved from the deleted
  `PROTOCOL.md` to `direct_cdp::process::sandbox_disabled`, and the browser env allowlist moved beside it
  (`direct_cdp::process::ALLOWED_ENV_VARS`).
- **Browser presence** is DirectCDP's own resolver (`direct_cdp::process::resolve_browser`: explicit, GOAT cache,
  Playwright cache, system), which checks the same four places the client's probe did.
- **Favicons.** The headless favicon side channel was fed only by the Node helper's frames; DirectCDP never sent
  one, so `FallbackTabPort::favicon_hash_for_tab` now reads desktop tabs only.
- **Tests.** Routing and install tests run against a test-only scripted backend (`headless_browser/scripted.rs`)
  that counts calls, in place of the Node mock. Readiness and policy go through the real client. The whole-`Host`
  tests (`crates/goat2-host-core/src/screen/headless_browser_host_tests.rs`) run real DirectCDP: the cell test
  opens a tab on a local page with the machine's browser (or `GOAT2_DIRECT_CDP_TEST_BROWSER`) and prints NOT RUN
  without one; readiness-only tests use a runnable stand-in executable. The Node wire, protocol and discovery
  tests are deleted with the code they tested.
- **host-kit lists.** `crates/goat2-host-kit/src/chromium.rs` no longer `include_str!`s the helper's
  `browserDiscovery.ts`; it checks its own lists (non-empty, unique, every OS, first-choice order). DirectCDP uses
  host-kit's `system_browser`, so there is one list.
- **Older updaters (release compatibility).** Installed hosts from before NE-3 check a new server archive with their
  own updater, whose `required_entries` at `8571a6b620` require `browser-helper/package.json`,
  `browser-helper/dist/main.js` and `browser-helper/node_modules/` on Linux, macOS and Windows (x64 and ARM64).
  Following the speech-helper precedent, `scripts/release/server-archive-layout.ts` adds
  `LEGACY_BROWSER_HELPER_ENTRIES` to `legacyUpdateCompatEntries`, and `package-platform-release.ts` /
  `package-mac-release.ts` write stand-ins (a retired `package.json`, a `dist/main.js` that prints a retirement
  note and exits 1, `node_modules/.retired`). The release verifier requires them; new hosts, installers and
  `requiredServerArchiveEntries` do not. The `PRE_SPEECH_WORKER_UPDATER_*` assertions are unchanged. The updater
  test `update_accepts_old_and_new_archives_across_browser_helper_retirement` installs an old archive with the
  helper, then a new one without it, and the new version folder holds no helper. Remove the stand-ins once no
  supported host predates NE-3.
- **Not edited.** `docs/structure/40_deps.md` still lists `apps/browser-helper` as a `packages/secret-redaction`
  consumer; `docs/lanes/PART1.md` reserves `docs/structure/` to the owner, so the row change is reported to the
  owner. Dated devlogs, lane briefs, backlog and ADRs keep their historical mentions.
  `crates/goat2-engine-acp` `browser_helper_source` is Antigravity's own sign-in helper and unrelated.
- **Delegation.** gpt-6.1-terra (high) slices did the JS, packaging, CI, docs side (B, B2) and host-kit,
  engine-api, host-service and contracts (C); the lead did host-screen, host-core and goat2-host.

## Verification

Observed on a macOS lane machine with system Chrome, on the working tree before commit:

- `cargo fmt --check`: exit 0.
- `cargo clippy -p goat2-host-screen -p goat2-host-core -p goat2-host -p goat2-host-kit -p goat2-engine-api
  -p goat2-host-service -p goat2-contracts -p goat2-host-assets --all-targets -- -D warnings`: exit 0.
- `cargo test -p goat2-host-screen`: 524 passed, 0 failed, 1 ignored; doc tests 1 passed.
- `cargo test -p goat2-host-core --lib -- screen::headless_browser_host_tests`: 10 passed, 0 failed (real tabs
  opened; no NOT RUN line).
- `cargo check -p goat2-host --all-targets`: exit 0.
- Slice C: `cargo test -p goat2-host-kit -p goat2-engine-api -p goat2-host-service -p goat2-contracts
  -p goat2-host-assets` exit 0 (kit 199, engine-api 82, contracts 123, host-service 590 with 1 ignored, assets 238
  with 1 ignored); contract generator drift 6/0.
- Slice B/B2: `node --test scripts/verify-electron-fuses.test.ts scripts/release/*.test.ts` 209 passed, 0 failed,
  8 skipped; `bash scripts/test-install-goat2-server.sh` passed; desktop tests 1,474 passed, 0 failed, 6 skipped.

The baseline itself does not compile `goat2-engine-sdk` (`src/muse/probe.rs`, fields #5147 added) and fails Clippy in
`goat2-host-cua/src/gate_log.rs:587` and `goat2-host-engines/src/providers/usage_ledger/types.rs:672`; another
lane fixes those. The host-core, goat2-host and Clippy runs above used temporary local patches of those three files,
reverted before the commit; this branch does not change them.

Rerun on the committed head (pnpm, ratchets, layers, discipline): see the PR description.

NOT RUN: Linux and Windows builds and runs of this branch; PowerShell installer runtime (no `pwsh` here); a live
host driving a headless tab after the deletion; a real OAuth popup flow; red-first run of the new updater test.

## Open

- NE-2 blockers carried from NE-1: B1 Linux/Windows runs and a soak with DirectCDP as the only backend (there is no
  `=0` escape hatch any more); B2 `logs` refused `redaction_refused` while a JavaScript dialog is open; B3
  out-of-process iframe console messages.
- Owner: `docs/structure/40_deps.md` row for `packages/secret-redaction` still names `apps/browser-helper`.
- Windows: the desktop NSIS installer no longer lists `resources/browser-helper` files; an upgraded install may keep
  the old, unused folder until reinstall (inferred from the installer script, not observed).
- NE-4 (optional): rename the `GOAT2_BROWSER_HELPER*` variables DirectCDP reads.
