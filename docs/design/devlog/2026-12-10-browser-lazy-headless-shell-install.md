# Browser lazy install: chrome-headless-shell once on the first headless openTab

## Goal
On a headless host with no Chrome/Chromium (lidge and other servers), `screen.openTab()` through the headless browser
helper answered `browser_not_installed`, although html.preview already had a SHA-256-checked `chrome-headless-shell`
downloader writing into the same cache the helper scans. Owner (2026-12-10): bundle no Chrome in GOAT updates (update
delta stays 0 MB); on first use with no explicit, system or cached browser, download and verify the pinned shell once
into `<data_dir>/tools/chrome-headless-shell`, fail closed with an honest reason, and allow an opt-out for hermetic
tests and offline hosts.

## Baseline & audit
Baseline `origin/goat2` a063a02e24.

- Downloader: `crates/goat2-host-assets/src/html_render/browser_install.rs` (`executable`), called only from
  html.preview (`crates/goat2-host-core/src/mcp/extra_dispatch/html_preview.rs`). It started a background install and
  returned "try again in a minute"; its state could not be awaited.
- Helper probe: `crates/goat2-host-screen/src/screen/browser_helper/config.rs` (`has_browser_binary`), shared lists
  in `crates/goat2-host-kit/src/chromium.rs` (R2 057, devlog 2026-12-08-r2-057-chromium-cache-unify.md).
- Helper discovery (TS): `apps/browser-helper/src/browserDiscovery.ts` scans `GOAT2_CHROME_HEADLESS_SHELL_DIR` on every
  browser launch, so a shell installed after the helper started is found without a restart.
- Layering: goat2-host-screen and goat2-host-assets are both layer 2 and must not depend on each other; the
  downloader needs reqwest and zip, which goat2-host-kit (layer 1) does not have.

## Decisions
- The installer is injected: goat2-host-screen defines `BrowserInstallFn` and
  `BrowserHelperClient::with_browser_installer`; goat2-host-assets provides `browser_install::helper_installer(data_dir)`;
  `crates/goat2-host/src/server.rs` joins them on real-engine hosts only (fake-engine test hosts never download). No
  new crate dependency, no layer change, no ratchet change; the facade got shorter
  (`BrowserHelperConfig::for_host`).
- One single-flight per cache root, shared by html.preview's `executable()` and the helper's `ensure_headless_shell`
  (state `Installing(watch::Receiver)`). The install task runs to its end even when every caller stops waiting.
- Trigger: only `ScreenTabRequest::Open` routed to the helper, only when no browser is present and no
  `GOAT2_BROWSER_HELPER_EXECUTABLE` is set (an explicit path is never replaced by a download). The call waits until
  its deadline less 5 s (left for the helper launch), else answers `browser_not_installed` with a retryable
  "downloading" note. A failure is shown with its reason and not retried for 60 s.
- `GOAT2_BROWSER_AUTO_INSTALL=0` (also `false`/`off`/`no`) refuses without any network call, for the helper and
  html.preview alike.
- Staging cleanup is awaited on every path (success, size/digest mismatch, extraction error); the drop fallback
  remains for runtime shutdown. Extraction checks are unchanged.
- Linux AppArmor/sandbox guidance in the TS helper is untouched.

## Verification (head e5f9ef27bd)
- `cargo test --locked -p goat2-host-assets --lib`: 192 passed. New: one download for four concurrent callers then
  none for a cached shell; digest mismatch fails closed with no files left; auto-install off makes no request (local
  fake HTTP server, no internet).
- `cargo test --locked -p goat2-host-screen --lib`: 446 passed, 1 ignored. New `lazy_install_tests`: first open installs
  once and the helper launches with the cache root; cached or explicit browser never installs; four concurrent opens
  share one install; failure refuses with its reason and backs off; a slow install keeps running and the next call
  joins it. RED: with the hook disabled, 4 of the 6 failed (the 2 never-install cases passed, as expected).
- `cargo test --locked -p goat2-host-kit --lib chromium`: 8 passed.
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-assets -p goat2-host-screen --all-targets -- -D warnings` and
  `cargo clippy --locked -p goat2-host --lib -- -D warnings`: clean. `cargo fmt --all -- --check`: clean.
- `pnpm check:ratchets`: no failures (goat2-host-src-lines 14352 / 14355). `node scripts/check-discipline.ts origin/goat2
  HEAD`: 0 findings.

NOT RUN: `cargo test --workspace` and the goat2-host test suite (disk-preflight refused heavy builds on the lane VM at
37 GB free); a live download of the real 128 MB release on a browserless host (the pinned-download test runs only with
`GOAT2_TEST_INSTALL_DIR`); Windows/macOS runs.

## Review (Terra xhigh, round 1 on e5f9ef27bd): no P0/P1
- P2 fixed: `ensure_headless_shell` looked in every cache root, so with `GOAT2_CHROME_HEADLESS_SHELL_DIR` set to an empty
  folder it returned a shell from the data directory's root that the helper (told only the first root) never sees.
  It now checks and installs into the first root only (`helper_roots`; test
  `ensure_for_the_helper_installs_into_the_override_root_only`, browser_install 11 passed).
- P2 fixed: a failed staging cleanup is logged (no path); `remove_stale_dirs` removes it on the next install.
- P2 open (fix forward): an html.preview background failure can be replaced by a new helper install before preview
  reads it, so preview retries instead of showing the saved failure. GOAT 1 reported install readiness states
  (`packages/contracts/src/previewAutomation.ts` installs_on_open/installing/install_failed); GOAT 2 surface status
  still says `browser_not_installed` while the install runs.
