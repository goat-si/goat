# Phone Use `v0.1.0-alpha.25` & `v0.1.0-alpha.26` Hardening + Sidecar Pin

- **Date:** 2026-12-22
- **Target repo:** `goat-si/goat` (`base: goat2`, `crates/goat2-phone`, `crates/goat2-screen-cell`)
- **Pinned sidecar release:** `goat-si/agent-iphone-releases` tag `v0.1.0-alpha.26` (built from `lidge-jun/agent-iphone` `main` commit `2f78f7849511502d873f99ce3f100e2f89f95740`, PR `#93`, self-hosted release workflow run `51121475138`; supersedes `v0.1.0-alpha.24` and intermediate `v0.1.0-alpha.25` at `5675308` / `5d9d922`)

## Summary of Changes

### 1. Sidecar Release (`v0.1.0-alpha.25` + `v0.1.0-alpha.26`, `lidge-jun/agent-iphone`)
- **Physical iOS (17–26 & 27+):**
  - First-party DTX wire framing (`dtx_wire.rs`, `keyed_archive.rs`) with pre-allocation 64 MiB cap, `id`-correlated replies, `NSError` decoding, and `hostAPIVersion`/`hostApiVersion` `@7` responses.
  - Read-only iOS 17–26 `LegacyAuditShim` (`legacy_shim.rs`) with PID stability verification before/after tree walk, `Traits`-before-`Value` security read order (unreadable traits scrub text and mark secure; `Value` never requested for secure nodes), empty action handles, pre-wire `NotSent` action refusal, and fail-closed lock classification (`classify_legacy_shim_envelope` never promotes unproven shim observations to `Unlocked`).
  - Physical iOS `open_url` + `payloadURL` launch support with strict fail-closed lock gating (allowing unknown-lock transient AX errors only when CoreDevice explicitly reports `isPasscodeRequired == false` and backlight is `ActiveOn`).
  - Persisted `0600` RSD host UUID (`wire/host_id.rs`), software tunnel MSS cap (`mtu.min(8192) - 60`), Wi-Fi screenshot 45s timeout + bounded transient retry, fail-closed multi-display touchscreen selection, `HardwareButton::AppSwitcher` + 60ms IndigoHID close drain, AX negative-cache circuit breaker (`wire/ax_breaker.rs`), exact-path system-UI PID rules, `mp4_recorder` IRAP `16..=23`, Lockdown/Orientation timeouts + `stop_session()`, `localOnly: true` pasteboard writes, and Smart Insert tolerance.
- **iOS Simulator & Vision:**
  - Fixed ASCII, Korean, and emoji `phone.type()` overwriting placeholder `UILabel`s and failing to fire UIKit/React Native editing callbacks; isolated `DirectAsciiText` secret path so secrets of any length never touch the pasteboard.
  - Device-bound `<libproc.h>` child-PID enumeration + `p_starttime` pinning (`target_process_changed`), `SimFramebuffer` `displayClass == 0` selection + in-process landscape rotation, resident `installedApps` cache, iOS 27 class-name batch fix, trait bits 3/21/47, UTF-8 `__CF_USER_TEXT_ENCODING`, split/floating iPad keyboard gap guard, Xcode 27 `capabilities.plist` parser + Apple-signed Xcode auto-discovery, and bounded `SimctlCli` / `sim_ops`.
  - Round 5 huge-tree depth/node cutoff fallback (`ax_tree_timeout` / `ax_tree_too_large`), hidden-wrapper `.searchable` hit-test inclusion (preserving secure-subtree truncation and `underlyingHasSecure`), and guarded AutoFill menu handling (ignoring pre-existing buttons and returning `Unknown` + taint if input was already dispatched).
  - Vision: `OMP_THREAD_LIMIT=1` + unsharp 2x retry, 4-thread non-spinning ORT, iPad landscape `2.8%` status-bar filter.
- **Android, Guards, Daemon, MCP & CLI:**
  - Round 3 `FLAG_SECURE`: factual `flag_secure_window` / `flag_secure_allowed_by_host` reporting and pre-cache AX code/non-interactive redaction (opt-in `--allow-flag-secure-ax-text` defaults to `false`).
  - Round 4 Android QA fixes: warm `openApp` default (`fresh_open_app = false`), removed auto-`KEYCODE_BACK` on `Swipe` + live `ime_box` crossing refusal (`target_obscured_by_ime`), multi-chunk `>200`-char focus-safe typing, canonical keycode normalizer (`pressKey('1')` -> `KEYCODE_1`), empty-clear `Done`, explicit 1dp reason, `AxBridge.java` metadata + `density` + 4-tier BFS cap, pooled read-only Channel A DEX (`adb/read_pool.rs`) + `TCP_NODELAY`.
  - Shared `is_enter_key` guard covering Android keycodes (`66`/`160`/`23`), iOS/Simulator `"ret"`, raw `"\n"`/`"\r"`, and `+` chords across `button`, `pressKey`, and `live_input` (with `live_input` non-hardware buttons now enforcing observed/non-secure/risk-policy checks).
  - Authoritative-geometry bounds rejection on both iOS and Android, `UdsError.dispatched`, `security_metadata_unavailable` input refusal, Round 5 `home` escape on unreadable/curtained screens (still refusing locked, lock-unknown, paused/e-stopped, excluded-app, and secret-entry states), payload-digest idempotency, cross-daemon control lock, MCP `2025-06-18` + native image blocks, `doctor` host permissions, and `mcp install/uninstall`.

### 2. GOAT Host & Screen-Cell Integration (`crates/goat2-phone`, `crates/goat2-screen-cell`)
- **`crates/goat2-phone/src/pin.rs` & `crates/goat2-phone/src/sidecar_tests.rs`:** Pinned `v0.1.0-alpha.26` with verified SHA-256 digests for `darwin-arm64`, `linux-x86_64`, `linux-arm64`, `windows-x86_64`, `windows-arm64`, and `classes.dex`.
- **`crates/goat2-phone/src/adapter/foreground.rs`:** Preserved `screen_not_readable` refusal error code (instead of masking as `policy_denied`).
- **`crates/goat2-phone/src/sidecar/`:** Mapped `accessibility_busy` to untainted `Busy` strictly when `UdsError.dispatched == Some(false)`; `None` and `Some(true)` stay `Transport` + taint.
- **`crates/goat2-phone/src/guards/toggles.rs`:** Promoted factual top-level `flagSecureWindow` and `flagSecureAllowedByHost` without inventing missing security flags; explicit `flagSecureWindow: false` overrides nested host-permission signals; cleared leftover `FLAG_SECURE` banners only on already-relaxed replies.
- **`crates/goat2-phone/src/guards/surface_leak.rs`:** Tightened Android status-bar icon exemption to require valid `density` scale (rejecting DPI > 8), `<=48dp` band, SystemUI ownership, and full denied-app matching across all package/bundle keys.
- **`crates/goat2-phone/src/adapter/actions_surface.rs` & in-process paths:** Enforced exact bundle-ID validation on `openApp` and `openUrl` (`invalid_argument` on non-bundle-ID strings).
- **`crates/goat2-phone/src/adapter/live_evidence.rs`, `home_escape.rs`, `foreground.rs`, `src/home_escape_tests.rs`:** Allowed unlocked `home` escape on `ax_tree_timeout` / `ax_tree_too_large` / `screen_not_readable` while screening live probe and background-observe evidence for denied apps (`foregroundBundle` + `allBundles`), secure screens, password fields, hard banners/curtain signals, and post-lock-query host curtain changes, and caching denied apps until a clean observation.
- **`crates/goat2-screen-cell/src/prelude.js`:** Added `flagSecureWindow` and `securityMetadataUnavailable` to the withheld-screenshot diagnostic message.

## Audits & Convergence Loop

- **Phase A Plan Audits (Opus 5.6 `high`, 2 rounds):** Closed all 2 P0 and 14 P1 Round 1 blockers plus 8 narrow Round 2 amendments before Phase B build.
- **Phase C Red-Team Diff Reviews (Opus 5.6 `high`, 4 domain reviewers, 2 rounds each):**
  - Review 1 (`phone-protocol` & `phone-ios`): Round 1 found 1 P1 (`open_url` unknown-lock transient exception) -> fixed + regression tested -> Round 2 **`APPROVE`**.
  - Review 2 (`phone-sim` & `phone-vision`): Round 1 found 1 P0 (non-macOS `host_developer_dir` cfg gate) + 4 P1s (post-dispatch `text_field_not_focused` honesty, permanent Paste button Escape guard, `classifyMissingReply` ambiguous `Vanished`, `dropUnprovenNodes` secure-subtree preservation) -> fixed + regression tested -> Round 2 **`APPROVE`**.
  - Review 3 (`phone-android`, `phone-guards`, `phone-daemon`, `phone-mcp`, `phone-cli`): Round 1 found 2 P1s (`live_input` button data-key/secure-field/risk-policy bypass, `is_enter_key` missing iOS/Simulator `ret`/newline/chord spellings) -> fixed + regression tested -> Round 2 **`APPROVE`**.
  - Review 4 (`goat2-phone` & `goat2-screen-cell`): Round 1 found 2 P1s (probe and background-observe `home_escape` early returns skipping denied-app / secure-screen / sidecar-curtain screening) + 2 P2s -> fixed via unified `adapter/live_evidence.rs` + 6 regression tests -> Round 2 **`APPROVE`** (31 Home-press scenarios verified against both branch and `HEAD`).
- **Deferred P2/P3 Notes (non-blocking, tracked for follow-up):**
  - `phone-ios`: authentication-surface check on push/negative-StandBy fast paths; mid-gesture foldable display-change contact cancel; live iOS 27 hardware verification of single-touchscreen ID match; cumulative byte budgets on DTX/keyed-archive decoding.
  - `phone-sim`: post-tap `secure_screen_detected` receipt tainting; merging `droppedSecure` before `treeHasChildren` on empty re-read; snapshot-path hidden-wrapper secure scan.
  - `phone-android` / `phone-daemon`: pre-tree `FLAG_SECURE` probe on public screenshot API; `fast_ops.rs:159` `flag_secure_seen` propagation; live `Text` unobserved-screen parity; `--direct` cross-daemon lock integration.
  - `goat2-phone`: `detect_sensitive_surface_leak_excluding_unattested` on refused read path; nested `control.paused` extraction in `live_evidence.rs`.

## Verification Proof

### `lidge-jun/agent-iphone` (`2f78f7849511502d873f99ce3f100e2f89f95740`)
- Self-hosted PR `#93` CI (`5fb4b42`): **6/6 PASS** — `Repo Hygiene` (12s), `Rust Fast Gate (Linux)` (fmt, check, clippy `-D warnings`, full Linux workspace unit tests, mock demo/doctor, cargo-deny; 3m34s), `macOS Build (darwin-arm64)` (48s), `Windows Cross-Build (windows-x86_64)` (1m24s), `Windows Cross-Build (windows-arm64)` (1m24s), `PR Fast Gate` (8s).
- Local macOS verification (`5fb4b42`): `cargo test --workspace --locked` **PASS (0 failed)**; `bash scripts/check-hygiene.sh` **PASS (6/6)**.
- Release workflow (`51121475138`, `2f78f78`): all 7 assets (`darwin-arm64`, `linux-x86_64`, `linux-arm64`, `windows-x86_64`, `windows-arm64`, `classes.dex`, `SHA256SUMS`) built on self-hosted runners, SHA-256 verified (`shasum -a 256 -c SHA256SUMS`), and published to `goat-si/agent-iphone-releases` tag `v0.1.0-alpha.26`.
- Live hardware spot-checks against freshly built `alpha.26` binary:
  - Physical iPadOS 18.6.2 USB `observe --direct`: `LegacyAuditShimClient::observe()` succeeded in 512ms (`foregroundBundle` resolved cleanly, non-empty hierarchy + numeric traits, fail-closed `Unknown` lock state without hanging 15–16s).
  - iOS 27.0 Simulator: `observe` returned populated UI tree; Settings `.searchable` hidden-wrapper fix verified live (4/4 fills including Korean returned `Done`).

### `goat-si/goat` (`crates/goat2-phone`, `crates/goat2-screen-cell`)
- `bash scripts/disk-preflight.sh`: PASS.
- `cargo fmt --check`: PASS.
- `cargo test -p goat2-phone -p goat2-screen-cell`: **PASS** (252 `goat2-phone` + 191 `goat2-screen-cell` = 443 passed, 0 failed; updated pin test `pin_metadata_matches_public_releases_repo_and_pins_v0_1_0_alpha_26` verified).
- `cargo clippy -p goat2-phone -p goat2-screen-cell --all-targets -- -D warnings`: PASS (0 warnings).
- Earlier verification on Slice D before final `pin.rs` bump: `cargo test -p goat2-host-device` (387 passed), `cargo test -p goat2-host-skills` (103 passed).

### NOT RUN
- `NOT RUN:` Full `goat-si/goat` workspace tests and `pnpm check:ratchets` locally (covered by PR opt-in CI labels `ci:rust-test`, `ci:rust-full`).
- `NOT RUN:` Live physical iOS 27.3 touchscreen-ID check (no physical iOS 27.3 handset attached on this host).
- `NOT RUN:` Live locked/Cover Sheet capture on physical iPadOS 18.6.2 (kept fail-closed in `classify_legacy_shim_envelope`).
- `NOT RUN:` Live end-to-end Android 15 emulator test with newly published `v0.1.0-alpha.26` `classes.dex` inside a rebuilt `goat2` desktop host binary (existing host daemon runs the previously installed sidecar until the PR lands).
