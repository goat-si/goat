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
- The hello's `inputMonitoring` is the helper's own preflight and wins over the driver's
  `check_permissions` answer in helper mode (coordinator, this lane).
- Restart reasons: `Start` and `Recover` (lost connection, timeout suspect, session recycle,
  cancelled capture) are charged to the respawn cap; `Reconfigure` (healthy driver, wider manifest,
  new grants or Escape tap) is not. The crash-loop cooldown still refuses a reconfigure before the
  running driver is touched (coordinator, this lane).
- Windows are ordered by `z_index` when present, array order otherwise; app-modal panels at least
  40 px on each edge count as app windows (the driver's own threshold).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave_m_cua_esc_crashloop_modal` | Wave-M | four fixes above | f99faa0eb8 (2026-12-08, pre-review) |

## Verification Proofs
On f99faa0eb8, macOS, with `SDKROOT` set to the 26.5 Command Line Tools SDK for each cargo command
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
NOT RUN: live check on a Mac with the signed helper and the real driver (Maps, Stocks); Windows and
Linux runs; 50-run load proof of the new fake-driver tests on an idle lane machine.

## Open Gaps
1. The hello reports the Input Monitoring preflight, not whether the helper's Escape tap really
   started. If the tap fails to start despite the grant, the desktop holds no Escape stop and the
   person stops from the tray or the Stop button. Next step: the helper reports its tap state.
2. The key-window scope stall and the driver's own "Window menu" hint live in the external driver;
   fix them there.
3. `crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts` still lists `foreground: true` as a
   fallback for Tier 2 refusals.
