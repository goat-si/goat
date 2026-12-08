# CUA Escape tap, respawn cap, front modal windows and window_not_key guidance

## Goal
Four computer-use bugs found while driving 26 macOS apps are fixed and pinned by regression tests:
the driver's own synthetic Escape no longer trips the global emergency stop, approving many apps
in a minute no longer trips the crash-loop breaker, untitled front modal windows are visible to the
agent, and a `window_not_key` refusal gives recovery advice that does not loop.

## Baseline & Audit Evidence
Baseline `goat2` 025fedd378 (2026-12-08). Bug reports came from live runs (reported); the file and
line names in those reports were partly stale, so each cause was re-found in code (inferred from
reading code, then proven by red-first tests, observed).

- Escape: the helper hello carries `inputMonitoring`, but `HelperHello::parse` in
  `crates/goat2-host-cua/src/cua/driver.rs` dropped it, and the readiness probe in
  `crates/goat2-host-cua/src/cua/status.rs` took Input Monitoring only from the driver's answer.
  `escape_tap_available` therefore stayed false in helper mode and
  `apps/desktop/src/cua/cuaSafetyBridge.ts` registered a bare global Escape, which also fires on
  the driver's synthetic Escape.
- Respawn cap: `crates/goat2-host-cua/src/cua/engine/session.rs` charged every start, including the
  restart of a healthy driver to widen its manifest after an app approval, against 6 starts per
  60 s, and checked the cap only after shutting the running driver down.
- Front modals: the host dropped the driver's `z_index`, accepted only layer-0 windows and bound the
  first window in the array (the pinned driver lists titled windows first), so app-modal panels
  (layer 8) were missing from launch binding, `otherWindows` and `candidateWindows`.
- window_not_key: `crates/goat2-host-cua/src/cua/refusal_routing.rs` advised `app.menu`, which the
  driver refuses with the same code. The 2.2-2.5 s stall comes from the key-window scope inside the
  external pinned driver (bounded waits of about 2 s plus about 0.9 s of retries, inferred from the
  driver source at its pinned tag); the host only had one redundant window read on that path.

## Decisions
- Through a helper, `escapeTapAvailable` is true only while the current driver's helper overlay
  channel reports `{"escapeTap":true}`, which the helper sends once the tap's run loop source is
  attached and the tap is enabled. The hello's `inputMonitoring` and the permission probes only
  record the grant (a new grant may arm one restart); a closed channel, a stopped driver or a new
  start resets the flag to false, and an older helper that never reports keeps the desktop's bare
  Escape fallback. Round 1 trusted the hello's preflight; independent review rejected that because a
  failed tap would have left no Escape stop at all (coordinator, after review rounds 1 and 2).
- Restart reasons: `Start` and `Recover` (lost connection, timeout suspect, session recycle,
  cancelled capture) are charged to the respawn cap; `Reconfigure` (healthy driver, wider manifest,
  new grants or Escape tap) is not. The crash-loop cooldown still refuses a reconfigure before the
  running driver is touched (coordinator, this lane).
- Windows are ordered by `z_index` when present, array order otherwise; app-modal panels at least
  40 px on each edge count as app windows (the driver's own threshold).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave_m_cua_esc_crashloop_modal` | Wave-M | four fixes above | fbca3639db (2026-12-08, independent review APPROVE; devlog-only commit on top) |

## Verification Proofs
On f99faa0eb8 (round 1), macOS, with `SDKROOT` set to the 26.5 Command Line Tools SDK for each cargo command
(the default 27.0 SDK does not link with the installed linker on this machine):
- `cargo test -p goat2-host-cua -p goat2-host-screen -p goat2-host-skills -p goat2-host-mcp-catalog`:
  goat2-host-cua lib 665 passed, 1 failed, 7 ignored. The failure,
  `screen_recording_guide_gate_shows_once_per_session_in_engine_and_surfaces_bundle_error`, also
  fails in the full run on base 025fedd378 (648 passed, 1 failed) and passes 3/3 when run alone on
  f99faa0eb8: pre-existing and load dependent.
- Red-first: each new test failed on the pre-fix code for the reason it targets (respawn_cap_*,
  front modal and other-window tests, helper hello / status input monitoring tests, window_not_key
  guidance and readback reuse tests).
- `cargo clippy -p goat2-host-cua -p goat2-host-screen -p goat2-host-skills -p goat2-host-mcp-catalog --all-targets -- -D warnings`: exit 0.
- `cargo fmt --check`: exit 0.
- `node --test src/cua/cuaSafetyBridge.test.ts` (apps/desktop): 14/14 pass.
On c42e0d8d78: `cargo test -p goat2-host-cua --lib` 670 passed, 1 failed (the same pre-existing load
flake), clippy and fmt clean. On fbca3639db: `scripts/test-computer-use-helper.sh` all 9 suites pass
(HumanInput 31 checks), `swiftc -typecheck` of every helper source clean; `pnpm check:ratchets` pass
(prompt budget 18846 / 18846); `pnpm -r typecheck` exit 0; `apps/desktop` tests 1187/1190 under load, the
2 `DesktopShellEnvironment` login-shell failures pass 24/24 when run alone.
NOT RUN: live check on a Mac with the signed helper and the real driver (Maps, Stocks); Windows and
Linux runs; 50-run load proof of the new fake-driver tests on an idle lane machine.

## Open Gaps
1. The key-window scope stall and the driver's own "Window menu" hint live in the external driver;
   fix them there.
2. `crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts` still lists `foreground: true` as a
   fallback for Tier 2 refusals.

## Follow-up: Linux Full CI (run 48074309827 on 19c4e671530b)

`the_readiness_probe_through_a_helper_never_makes_the_tap_available` failed on Linux at
`escape_tap_tests.rs:336` ("the readiness probe asked the helper"). Root cause: the test, gated
`cfg(unix)`, calls `AppEngine::readiness`, which on Linux refuses a headless session
(`probe_linux_session_gate`: no display, session bus or private XDG_RUNTIME_DIR) before any probe
starts, so the fake helper is never asked. Production code has no regression: the unchanged test passes
on Linux under a fake `DISPLAY`/`DBUS_SESSION_BUS_ADDRESS`/`XDG_RUNTIME_DIR`. The test is now
`cfg(target_os = "macos")`, like the macOS-only helper and the other end-to-end readiness test in
`readiness_redaction_tests.rs`. Proof on Linux: `cargo test -p goat2-host-cua --lib` 665 passed,
7 ignored; clippy `--all-targets -D warnings` clean.
NOT RUN: the macOS run of the regated test (post-merge run on the other OS).
