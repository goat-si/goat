# Phone Use: physical iOS field issues (#6367, #6350, #6352, #6347, #6348, #6349) and #5820

## Goal

An agent driving a physical iPhone through `screen.phone()` can leave a hung app, release a phone that
was unplugged, run cells long enough for physical-device latency without losing inputs in flight,
and gets refusals that say what happened and what clears them. Every GOAT-host-side cause in the
issues is fixed; what only the `agent-iphone` sidecar can fix is listed below for
`lidge-jun/agent-iphone`. #5820 (Linux Android emulator bind) is re-checked.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `a8a8b7db1a` (2026-12-18); merged forward to `5ff904673e` before review.
- Reported (issue bodies, physical iPhone 15 Pro Max, iOS 27.3, 2026-12-18): #6367, #6350 (plus the
  reporter's comment that `device.close` worked), #6352, #6347, #6348, #6349.
- Reported (#5820 comments): alpha.14 Linux sidecar needed GLIBC 2.38/2.39; alpha.16/17 pins fixed
  `phone_bind`; a later Ubuntu 22.04 run saw `phone.observe` refused `transport_error`.
- Inferred from code at the baseline:
  - #6367: `crates/goat2-phone/src/adapter/foreground.rs` mapped every failed foreground read
    (probe error, probe or background observe naming no app) to `foreground_app_unknown`, even for
    the single Home press that `actions.rs` already marks `allow_unlocked_home_escape`; that flag
    only covered the secure-screen case.
  - #6348: `phone.observe()` refused only on the global curtain or a hold
    (`check_explicit_privacy_curtain`) and reported the daemon's own `privacyCurtainActive`, while
    every input handler checked `PrivacyCurtainGate::is_active`, which also covers the per-device
    curtain a pause raises (`crates/goat2-host-device/src/physical_ios/native_backend_media.rs`
    `native_pause_device`). So observe said `false` while input was refused.
  - #6350: `handle_bind` refused `device_not_found` for a phone no longer listed, so no binding
    existed to call `releaseControl()` on; the lease lives in the daemon.
  - #6352: `limits.cellWallMs` max 30000 in `crates/goat2-contracts/src/screen_run.rs`, the cell
    runtime's limit parser (`crates/goat2-screen-cell/src/protocol.rs`) and
    `packages/contracts/src/screenCode.ts`; only waits and batch steps checked the cell deadline.
    Provider MCP tool timeouts are 65 min (`crates/goat2-engine-codex/src/protocol/client.rs`,
    `crates/goat2-engine-claude/src/engine/factory.rs`), so a longer cell is not cut off there.
  - #6349: an `openApp` whose daemon call failed was a transport error (unknown outcome, taint)
    with no look at the foreground.
  - #6347: a daemon `stale_observation` refusal receipt had no host mapping and surfaced as
    `phone_refused`.

## Decisions

1. #6367 (lane): a single, non-batch `press('home')` whose foreground read failed or named no app
   goes ahead only when the last observation showed no lock and no app the sensitive-app policy
   denies, and the daemon's own `lock_state` (no accessibility read, 3 s bound, bound to the same
   daemon peer) says unlocked (`crates/goat2-phone/src/adapter/home_escape.rs`). Locked, unknown
   lock, a denied app, batches and every other input stay refused with nothing sent. The live
   foreground probe still runs first, so a known denied app is still refused; the escape only
   replaces the refusal after that probe fails. A coordinating thread suggested skipping the probe
   for Home altogether; not taken, because the only foreground left would be the cached one, which
   weakens the excluded-app guard the owner asked to keep.
2. #6367: a slow read (timeout or busy error, an `ax_timeout`-class code, or 3 s or more) refuses the
   new code `app_unresponsive` with `foregroundReadMs`; others keep `foreground_app_unknown`.
3. #6349: an uncertain `openApp` reads the foreground once (8 s bound,
   `crates/goat2-phone/src/adapter/open_app.rs`); the requested app in front of an unlocked device
   settles it as done with `activationMs` and no taint. Anything else keeps the unknown outcome.
4. #6348: observe reports the host curtain as `privacyCurtainActive: true` plus
   `privacyCurtainTrigger` (`emergency_stop`, `protected_step`, `paused`); the refusal text names
   the trigger and what clears it (`crates/goat2-host-screen/src/screen/phone_engine_curtain.rs`).
   Observe still answers on a paused phone (refusing it would hide when the agent may continue).
5. #6350: binding an explicit phone that is no longer connected releases a lease this thread still
   holds (owner `screen-cell:<thread>` and epoch, checked by the daemon) and the refusal points at
   `device.close({ deviceId, shutdown: false })` (`phone_engine_unplugged.rs`). A lease of another
   thread is never touched.
6. #6352: inputs need 10 s (physical phones) or 2 s (simulators, emulators, unidentified phones) of
   cell time left, else `deadline_exceeded` with nothing sent (`phone_engine_budget.rs`); control
   calls (claim, release, emergency stop, HID release, waitAuth) need none. A screen cell may ask for
   up to 120 s with `limits.cellWallMs`; the default stays 30 s and code cells stay at 30 s. The
   listed schema doc stays inside the prompt-budget ratchet.
7. #6347: `stale_observation` receipts map to their own refusal with a fixed recovery step. The
   daemon error envelope `STALE_OBSERVATION` on a non-fill input deliberately stays a transport
   error (existing fail-closed test `other_mutating_rpcs_keep_the_generic_mapping`); not changed.
   A suggestion to relax fresh secure-box screening for swipes was not taken: it is a security guard,
   and the refusal comes from the daemon's own freshness check.
8. #5820: delegated to a research child on a Linux lane machine; no host-side bug found (below).
9. Out of scope: #6351 (owned by OPT-14), #6346 (main-thread AX load; needs sidecar fields that do
   not exist yet).
10. Review round 1 (Codex gpt-6.3-astra, high; no P0, four P1, all fixed with fail-first tests):
    - The Home escape now follows only recognized read failures (accessibility busy, a timeout or
      unreadable-app answer); typed daemon refusals (`hard_denied_app`, curtain, sensitive window,
      control lock, device busy) keep their answer (`home_never_escapes_a_typed_daemon_refusal`).
    - The escape checks the foreground known before the read, which a bundle-less background read
      may have cleared (`a_read_naming_no_app_keeps_the_denied_app_seen_before`).
    - A `phone.batch` press step goes to the adapter as a batch step
      (`Goat2PhoneAdapter::act_batch_step`), so it never takes the escape
      (`hung_app_home_escape_is_single_press_only`).
    - `openApp` settles only on an explicit unlocked answer read from the daemon instance seen just
      before the launch (`open_app_transport_error_stays_unknown_without_an_unlocked_answer`).
    - P2 fixed: the unplugged release runs only after a discovery with no platform errors
      (`an_incomplete_discovery_never_releases_the_lease`); `app_unresponsive` and
      `stale_observation` survive the policy-error mapping of fallback taps. P3 fixed: the cell
      README. P2 left as follow-up: the input budget is checked when the call starts, not again
      right before the adapter dispatches after its foreground check; a slow check can still use
      up the margin.
11. Review round 2 (same reviewer; no P0, four P1 paths, all fixed; the repo allows no third
    round, so the remaining escape paths were re-checked by hand):
    - A read that names no app no longer overwrites a known app in the cached observation, so a
      denied app keeps guarding later presses (`a_read_naming_no_app_keeps_the_denied_app_seen_before`,
      now with a third press).
    - Escape eligibility reads the daemon error code (the part before `:`) or the exact local
      timeout (`UDS_TIMEOUT`); the free-form message is never searched (`secure_screen_detected`
      with "timeout" in its text stays refused).
    - A read that names no app must clear the curtain explicitly (`privacyCurtainActive: false`)
      for the escape, on both the probe and the background-observe paths
      (`home_never_escapes_a_read_that_reports_the_curtain`).
    - `openApp` dispatch is bound to the daemon peer measured before it, the same one the
      settling readback must come from.
    - Residual, accepted: when the foreground read fails outright (timeout, accessibility busy),
      the device's own curtain state is unknown; the host curtain is checked, and the daemon
      checks its own before dispatch.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/phone-use-issues-6367-6350-6352-5820` | this lane | all host fixes above | see PR |

Commits: `457b0ff388` (#6367, #6349), `569778814d` (#6348, #6350, #6352, mappings),
`f9927f3d70` (prompt budget), merge of `origin/goat2` `5ff904673e`.

## Companion `agent-iphone` changes (sidecar only)

- #6367: `act {button: "home"}` sent without `expectedForegroundBundle` must not run its own
  accessibility foreground pre-check (or must tolerate its timeout); `lock_state` must keep answering
  without reading the foreground app's tree. Coordinate gestures should fall back to a cheaper
  foreground source (process list) when the AX probe times out instead of refusing `ax_timeout`.
- #6347: coordinate gestures should not depend on snapshot freshness (or re-check only the element
  under the point); ref taps should re-resolve against a fresh tree when role, label and frame still
  match; the `stale_observation` refusal should name the changed element or region.
- #6348: `probe_foreground`, `observe` and `act` must read one curtain state, and a curtain refusal
  should name its trigger (secure field, notification, a person touching the device).
- #6349: the daemon's `openApp` should confirm by the foreground bundle and report activation time,
  and recover its AX session after an app switch so the next observe does not time out.
- #6350: the daemon should drop the control lease of a device that disappears (or after a short
  grace) and accept `control release` for a device it no longer lists.

## #5820 research (child task, Linux lane machine, Ubuntu 24.04, KVM, at `a8a8b7db1a`)

- Observed: the shared AVD booted (`sys.boot_completed=1`), the pinned alpha.17 daemon listed the
  emulator and a sidecar-only observe returned a snapshot with 7 elements, effect done.
- Observed: the cached x86_64 binary and a downloaded arm64 archive match their pinned SHA-256s;
  `readelf` shows a maximum of GLIBC_2.28 and no RELR for both, below Ubuntu 22.04's glibc 2.35.
- Inferred from code: Linux SDK discovery checks `ANDROID_HOME`, `ANDROID_SDK_ROOT` and the default SDK
  folder before PATH; bind transport failures map to nothing sent; observe has a 45 s budget and the
  known refusal mappings. No host bug found; no code change.

## Verification Proofs

Fail-first (each red with the fix stashed or reverted, green with it):
- `cargo test -p goat2-phone --lib home_escape_tests`: 5 failed before (`foreground_app_unknown`), 5 pass.
- `cargo test -p goat2-phone --lib open_app_tests`: 2 failed before, 3 pass (the third is the
  negative case and passes both ways).
- `cargo test -p goat2-host-screen --lib ios_field_tests`: 4 failed before, 4 pass.
- `cargo test -p goat2-host-screen --lib stale_observation_and_app`: red with the mappings removed, green.
- `cargo test -p goat2-screen-cell --bins screen_cells_may_raise`: red before, green.
- `cargo test -p goat2-contracts --test screen_contract` (cellWallMs row now 120000): red before, green.
- `packages/contracts` vitest `src/screenCode.test.ts`: red with a 30 s maximum, 7/7 green.

Suites and gates (merged tree unless noted):
- `cargo test -p goat2-host-screen -p goat2-phone -p goat2-screen-cell --no-fail-fast -- --skip direct_cdp`: 976 passed, 0 failed.
- `cargo test -p goat2-contracts`: all pass.
- `cargo clippy -p goat2-phone -p goat2-host-screen -p goat2-screen-cell -p goat2-contracts -p goat2-host-skills --all-targets -- -D warnings`: exit 0.
- `cargo fmt --all --check`, `git diff --check`, `python3 scripts/check-layers.py` (cargo metadata and
  `--manifests`), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings),
  `pnpm check:ratchets` (all pass after the merge; before it, `rust-file-lines-over-1000` was 135/134
  from a base file fixed upstream).

NOT RUN: the `direct_cdp` real-browser tests in `goat2-host-screen` (no Chrome or Chromium on the
lane machine; untouched code). NOT RUN: workspace-wide clippy and tests. NOT RUN: a physical iPhone
run of any fix. NOT RUN: Ubuntu 22.04 end-to-end GOAT-host bind and observe for #5820.

## Open Gaps

1. The sidecar pieces above (`agent-iphone`), then a pin bump here.
2. A physical-iPhone check of the home escape, the openApp settlement and the curtain trigger.
3. #5820 stays open until an Ubuntu 22.04 GOAT-host run on a current nightly (collect `cause=` on failure).
