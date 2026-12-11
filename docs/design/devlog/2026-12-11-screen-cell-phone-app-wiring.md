# Screen-cell phone and app prelude wiring

## Goal
Agents can fill secrets on phone login screens and in native desktop apps from goat_screen_run, and
read refusals they can act on:

- `phone.fillSecret(handle, mode?, target?)` sends the secure field (or keypad) as `refId`, so a text
  fill on an unlocked phone is no longer refused for lack of a target.
- The phone sidecar's secret-fill refusals (`secure_target_required`, `target_not_secure_field`,
  `keypad_target_required`, `no_secure_target_detected`, `STALE_OBSERVATION`, `secret_scope_mismatch`)
  on prepare and on an act fill reach the cell as their own codes with nothing sent, instead of
  `transport_error` / `unknown_outcome` plus taint. On commit they keep their code but stay unknown
  and tainted.
- `app.fillSecret(target, secretRef)` and `app.fillLogin(secretRef, usernameTarget?, passwordTarget?)`
  are exported by the prelude (the host side already existed).
- `app.hover` receipts keep the hovered element's AXHelp text as `helpText`.

## Baseline & Audit Evidence
Baseline `origin/goat2` at c216b865b0 (2026-12-11). Findings read from code at that commit:

- `crates/goat2-screen-cell/src/prelude.js` phone `fillSecret` sent only `handle`, `mode` and the
  current snapshot; the host handler already parsed `refId`
  (`crates/goat2-host-screen/src/screen/phone_engine_handlers.rs` `handle_fill_secret`) and the
  sidecar adapter already forwarded it to `prepare_fill_secret`.
- `crates/goat2-phone/src/sidecar/uds.rs` `map_uds_error` mapped unknown codes to
  `PhoneError::Transport`; a mutating act or a commit with a transport error is `Unverifiable` /
  `Unknown` and taints the session (`adapter_helpers.rs` `sidecar_error_receipt`,
  `adapter/actions.rs` commit branch). Observed with the new tests before the fix:
  `left: Some("transport_error")` and `left: Unverifiable`.
- `crates/goat2-host-screen/src/screen/app_port/tests.rs` listed `app_fill_secret` and
  `app_fill_login` as pending prelude exports; `crates/goat2-host-cua/src/cua/engine/call.rs`
  dispatches both to `secret_fill.rs`.
- `crates/goat2-host-cua/src/cua/engine/hover.rs` kept the driver result map, but the prelude copied
  only `hovered` / `hoverRoute` into the receipt.

### Owner device screenshot path (item 5)
`DeviceService::screenshot` (`crates/goat2-host-device/src/device/service_ops.rs:256` at c216b865b0)
**is reachable by agents**: the MCP path `device.screenshot` (`goat_device_screenshot`,
`crates/goat2-host-mcp/src/mcp/handlers.rs:393`) dispatches to `handle_screenshot`
(`crates/goat2-host-mcp-dispatch/src/mcp/device_dispatch.rs:807`), whose backend calls
`self.host.devices().screenshot(..)` (same file, line 297). The hub proxy's screenshot route
(`crates/goat2-host-device/src/device/hub_proxy.rs:266`) is the owner UI path. Gates on the agent path,
read from code:

1. `access_refusal` (`device_dispatch.rs:188`): the phone-use skill is on, the caller's thread resolves
   to a project (or none), and agent device access is allowed for that project.
2. A device session must already be open in the caller's own thread (`device.open`, which runs the
   same `access_refusal` before and after boot and refuses paused devices); otherwise
   `device_not_open`.
3. Physical iPhone: `PhysicalIosService::screenshot_png` calls `ensure` before and after the capture
   (paused device or raised privacy curtain refuse), and the native backend withholds pixels when the
   curtain epoch moved during the capture, and on a locked, unknown-lock or secure screen
   (`native_backend.rs:495`, `native_backend_media.rs` `daemon_capture_png`).

These are the same read gates `screen.phone().observe({ screenshot: true })` applies
(`crates/goat2-host-ports/src/phone_policy.rs` `check_readiness`), with one difference: the MCP path
does not check the computer-use emergency stop (`computer_use_emergency_stopped`). That is a read, not
input, and the path is outside this lane's crates, so it is recorded as an open gap and was not
changed here.

## Decisions
- Secure-target refusals travel as `PhoneError::PolicyDenied { code }` with their own code (new
  `crates/goat2-phone/src/refusal.rs`), so the public `PhoneError` enum and its serde shape stay
  unchanged. `STALE_OBSERVATION` maps to `StaleSnapshot` (cell code `stale_reference`) and
  `secret_scope_mismatch` to `SecretScopeMismatch`.
- The fill mapping (`map_fill_uds_error` in `sidecar/uds.rs`) applies only to `prepare_fill_secret`,
  `commit_fill_secret` and an `act` carrying a `fill_secret` command. Batches, taps and other RPCs keep
  the generic `map_uds_error`, so an unknown error there stays a transport error, unknown and tainted
  (review round 1, P1: a batch may have run earlier steps before a later error).
- Every `commit_fill_secret` error stays unknown and tainted, with the sidecar's code kept as the raw
  code: the commit carries the secret and nothing in this repository proves the sidecar refuses before
  the first keystroke (review round 1). Target checks belong to prepare, which never carries the
  secret.
- `app.fillSecret` / `app.fillLogin` take observed elements only (number, name, role/id, `obs.ref(n)`);
  points are refused in the cell, because the host types a secret only into an element it can
  resolve. The low-level `screen.app_fill_secret` / `screen.app_fill_login` refuse element keys and
  fill the focused field only.
- `helpText` is folded to one line and capped at 512 characters in `hover.rs` before it reaches the
  cell.
- The turn action log labels `app_fill_secret` / `app_fill_login` "fill secret", like the tab and
  phone fills (`crates/goat2-contracts/src/turn_item/sanitize.rs`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_p1-screen-cell-phone-app-wiring | P1 screen-cell wiring lane | this entry | 2240d81441, 669157d894 + this devlog commit on d6eb089514 (2026-12-11, bundle, not pushed) |

## Verification Proofs
Failing-first, observed on this branch before each fix:
`cargo test -p goat2-phone --lib secret_fill_refusal` (3 failed: `transport_error` / `Unverifiable`),
`cargo test -p goat2-host-screen --lib fill_target_tests` (2 failed: `phone_refused`; cell refused the
handle in slot 2), `cargo test -p goat2-screen-cell --test app_secret_fill` (2 failed),
`cargo test -p goat2-host-cua --lib hover` (1 failed: `helpText` null).

After the fixes (Linux lane machine; branch rebased onto origin/goat2 d6eb089514, commits 2240d81441 and 669157d894, all suites re-run there):

- `cargo test -p goat2-phone --lib` -> 86 passed.
- `cargo test --no-fail-fast -p goat2-host-screen -p goat2-host-cua` -> host-screen lib 560 passed
  (1 ignored), host-cua lib 799 passed (10 ignored), every other test binary ok.
- `cargo test --no-fail-fast -p goat2-screen-cell -p goat2-host-skills -p goat2-contracts
  -p goat2-host-mcp-catalog` -> all ok except `tests/isolation.rs`
  `isolation_filters_threads_started_before_apply`, which also fails 4 of 6 runs on the baseline with
  this branch stashed (pre-existing flake, unrelated to the prelude); after the tab.fillLogin change
  `--test review_regressions --test app_secret_fill` -> 53 + 2 passed.
- `cargo clippy` on the seven touched crates `--all-targets -- -D warnings` -> clean;
  `cargo fmt --all --check` -> clean; `pnpm check:ratchets` -> exit 0;
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Independent review (gpt-6.1-terra, high): round 1 found one P1 (fill-code mapping applied to batch
  and tap RPCs; commit errors reported as nothing sent), fixed in 669157d894; round 2: no P0/P1.

NOT RUN: macOS and Windows builds and tests; a real phone sidecar or device; the act-path fill
refusals depend on the sidecar refusing before typing (it is outside this repository; production host
fills use the two-phase prepare/commit path); full `cargo test --workspace`.

## Open Gaps
- `device.screenshot` does not refuse while the computer-use emergency stop is active (P3, read only);
  next step: decide with the device-lane owner whether `access_refusal` should check it.
- `phone_fill_login` is still host-only (no prelude method).
- AXList multi-select through newline-separated `setValue` is documented as the driver's behavior;
  NOT RUN here (no macOS host on this lane machine).
