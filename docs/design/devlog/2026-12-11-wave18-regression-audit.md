# Wave 18 regression audit: sidecar waitStable and ref actions on the pinned agent-iphone

## Goal

Continuous regression audit of `5875445e10..ead7c44d6c` on `goat2` (#5239, #5240, #5241, #5242, #5245, #5243,
#5246, #5247, #5248, #5244), with every P0/P1 candidate proven against live source and fixed RED->GREEN.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `ead7c44d6c` (Wave 17 ended at `5875445e10`).
- Three read-only Codex `gpt-6.1-terra` (high) review slices: A (#5247 flatten, #5246 R8), B (#5243, #5244 phone),
  C (#5248 remote, #5240, #5241, #5242), plus a second round each for B and C to close coverage gaps. The lead
  checked #5239 (test-only) and #5245 (`pnpm check:ratchets`: `host-core-src-lines` 119679 / 119679).
- The production sidecar is `agent-iphone v0.1.0-alpha.13` (`crates/goat2-phone/src/pin.rs`), the newest release.
  Observed on its darwin-arm64 release binary (SHA256SUMS verified) in `--mock` mode:
  - `act --mock --command '{"type":"wait_stable","stableMs":100,"timeoutMs":1000}'` answers
    `{"method":"phone.waitStable","stableMs":100,"timeoutMs":1000}`: no `locked`, `secureScreenDetected` or
    `privacyCurtainActive`.
  - `status` is `method_not_found` and `ping` carries no `capabilities`, so the host negotiates no
    `backgroundObserve`; yet `observe` with `background: true` answers with its own snapshot ID and leaves the
    interactive sequence alone (`snap_mock_0001`, `snap_mock_bg`, then `snap_mock_0002`).
- Observed end to end with `Goat2PhoneAdapter::with_sidecar_socket` against `agent-iphone serve --mock`
  (unlocked through its fill-secret passcode flow), probe not committed:

  | Path | `5875445e10` | `5df35ee502` (#5243) | `ead7c44d6c` | this branch |
  |---|---|---|---|---|
  | observe, then ref tap, twice | Confirmed | Refused `stale_snapshot` | Refused `stale_snapshot` | Confirmed |
  | `waitStable` on an unlocked clear screen | not probed | not probed | Refused `privacy_curtain_active` | Confirmed, `settled: true` |

## Decisions

- P1 (#5244): `act_with_locked_options` sent `WaitStable` to the sidecar and refused any confirmed reply without
  explicit clear flags (`crates/goat2-phone/src/adapter/actions.rs`), so every sidecar waitStable failed as a
  privacy curtain. Fix: sample sidecar devices with `wait::wait_until_stable` over `background: true`
  observations (`observe_background_for_wait` in `crates/goat2-phone/src/adapter/state.rs`: the same redaction
  and policy check as `observe`, nothing written to the snapshot cache); every frame must carry explicit clear
  flags, and the reply names no snapshot. The fix review (round 1) caught that sampling through `observe` made
  each frame the caller's snapshot, so a bare `@eN` action after waitStable could target a frame nobody saw.
  `wait_until_stable` now ends a wait whose
  last frames all lacked clear evidence as `privacy_curtain_active` (as it already did for transient curtains),
  which keeps the existing flagless assertion of `sidecar_wait_stable_fails_closed_on_curtained_receipt_or_host_curtain`.
- P1 (#5243): after the pre-mutation foreground probe, `merge_background_probe_into_cache` cleared the caller's
  snapshot unless the sidecar advertised `backgroundObserve`, and the host then refused the ref action as
  `stale_snapshot` (`crates/goat2-phone/src/adapter/state.rs`). The host cannot tell a sidecar that honored
  `background: true` without advertising it (the pinned one) from one that ignored it. Fix: always keep the
  caller's snapshot and cover tree (only the security and foreground fields merge, as before); the daemon checks
  every snapshot ID it receives and refuses one it no longer holds, which is what `5875445e10` shipped.
- Existing #5243 test expectations changed accordingly, and only for the hypothetical daemon that ignores
  `background: true`: `background_observe_negotiation_and_legacy_desync_fail_closed` and
  `swipe_rechecks_newly_appeared_secure_box_and_first_legacy_tap_fails_closed` still end in `stale_snapshot`
  with nothing sent, now refused by the daemon (one act RPC carrying `snap_0001`) instead of the host.
- Not fixed here (P2, fix forward): portal-part import guard retired with `check-v1-graph.mjs` rule 4 and not
  replaced (#5247; no current file imports a Base UI portal part directly); Tailwind `@source` list is not checked
  for new files (#5247); `stableMs == timeoutMs` passes validation but cannot settle (#5244); fingerprint of
  frames without elements can look stable (#5244); stale secure boxes kept across a probe can block a swipe until
  the next observe (#5243); slot order in shadow-DOM text waits (#5242); late Always-allow carry is lost on a host
  restart before the follow-up runs (#5240, fails closed); `v1-seam-pkg-v1-imports` ceiling 201 vs 79 measured.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave18-regression-fixes` | Wave 18 audit lead | `crates/goat2-phone`, this entry | see PR (2026-12-11) |

## Verification Proofs

- RED on `ead7c44d6c`: `sidecar_wait_stable_settles_from_clear_observations_not_the_daemon_reply` (Refused
  `privacy_curtain_active`) and `unadvertised_sidecar_honoring_background_probe_keeps_ref_taps_and_fills_working`
  (Refused `stale_snapshot`, reason "legacy foreground probe invalidated cached snapshot"); both GREEN after the fix.
- RED on `d225e65940` (the first waitStable fix): `sidecar_wait_stable_frames_never_become_the_callers_snapshot`
  (the reply carried the sampled `snap_w_1`); GREEN after background sampling.
- Live against alpha.13 `--mock` with the final branch: locked screen, waitStable Refused `privacy_curtain_active`;
  unlocked, waitStable Confirmed (`settled: true`, `clearFrames: 3`, no snapshot), the cached snapshot stays the
  observed `snap_mock_0003` and the next bare `@e1` tap is sent and confirmed on `snap_mock_0003`.
- `cargo test -p goat2-phone`: 110 passed, 0 failed. `cargo clippy -p goat2-phone --all-targets -- -D warnings`,
  `cargo fmt --all -- --check` and `node scripts/check-discipline.ts origin/goat2` (0 findings): clean.
- `cargo test -p goat2-host-screen -p goat2-host-device`: 543 and 303 passed, 0 failed, with
  `device::tests::erase_and_shutdown_reject_bulk_simctl_selectors_and_undiscovered_uuids` skipped: it fails the
  same way on `ead7c44d6c` on this Mac (it reaches the local `simctl`), unrelated to this change.

## Open Gaps

- #5241 (bot move): slice C matched 3112 test attributes before and after and found no missing test name, but did
  not prove every moved body, route and migration behavior-preserving.
- Real hardware: the alpha.13 probes ran in its `--mock` mode; NOT RUN on a physical iPhone or Android device.
