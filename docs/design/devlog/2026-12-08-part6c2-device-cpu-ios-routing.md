# Part 6C-2: emulator CPU guard, physical iOS action routing

Lane `goat2_part6c2_qemu_ios_hid_fixes`, base `origin/goat2` `6c49e20b8fe3`.

## P: wiring contract (measured with rg on the base)

| Layer | File | Today | Change |
|---|---|---|---|
| Typed action entry | `crates/goat2-host-device/src/device/mod.rs` `DeviceService::run_action` | resolves from `state.devices`, which includes physical iOS rows (`record_physical_ios_devices`), then calls `operations::run_action` with only the platform | refuse `physical && Ios` with `device_action_unavailable/unsupported` before readiness and after resolve, same as `prepare_shutdown_device` |
| simctl runner | `crates/goat2-host-device/src/device/actions.rs` `run_action` | every non-Android platform goes to `xcrun simctl` | unchanged; the service never hands it a physical UDID |
| Emulator spawn args | `crates/goat2-host-device/src/device/android_env.rs` `build_emulator_extra_args` -> `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS` (`local_host.rs`) | `-gpu host` on macOS/Windows, software GPU on headless Linux, `-no-snapshot-save`; no core cap | add `-cores min(4, host cores)` unless the operator's existing value already sets `-cores` |
| Idle reclaim | `mod.rs` `reclaim_idle_if_due` (sweeper) | stops the idle hub and physical iOS streams; never stops emulators | **cut from this PR** (see Scope cut below) |
| Stream at 0 viewers | `hub_proxy.rs` per-connection proxy, `serve_emu_idle.rs` | upstream stream closes with the last viewer (`proxy_tests.rs` and `seam_tests.rs` assert `active_streams() == 0`) | no change; existing tests are the regression guard |

`JxaHidAction` / `crates/goat2-phone/src/macos_bridge.rs`: never existed in goat2 (`git log -S JxaHidAction` empty on every ref); it lives in `lidge-jun/agent-iphone`. Skipped, confirmed by the coordinator.

## A: pre-build audit (Terra gpt-6.1-terra, high; owner cap 3 rounds)

- Round 1 FAIL: lease admission raced the reclaim check; hub could stop first and strand the emulator; quoted `-cores` override missed. Fixed: exclusive hub claim (blocks lease admission) + lease-free shutdown under it; hub stop waits while an idle GOAT-booted emulator runs; tokens unquoted before the override check.
- Coordinator handoff from lane 6C-1: E1 reopen during teardown must not double-boot (open waits on the claim, boots afresh); E3 kill must be instance-bound.
- Round 2 FAIL: leases between sweeps did not restart the idle clock; serial + AVD name is no instance identity. Fixed: idle start raised to the hub's last lease activity; guest `/proc/sys/kernel/random/boot_id` recorded when GOAT boots the emulator and required to match under the claim (unreadable or different = never reclaimed).
- Round 3 FAIL (one P1): activity read before the claim. Fixed: the claim refuses unless the hub's last activity still equals the sweep's read (`exclusive_claim_refuses_after_a_lease_came_and_went_since_the_sweep_read`). Cap reached, verified in the C-gate instead of a fourth A round.

## B: Red-first proof

- Before the fix (scaffolding only): `run_action_refuses_physical_ios_instead_of_routing_to_simctl` failed with "Failed to spawn xcrun" (physical UDID reached simctl); `idle_goat_booted_emulator_is_reclaimed_before_the_hub_and_others_stay_up` failed (hub stopped, emulator never reclaimed); `hub_lease_protects_idle_goat_booted_emulator_from_reclaim` failed (no reclaim); both arg tests failed without `-cores`.
- Tests added after a fix were proven by mutation (guard removed, test fails, guard restored): E1 claim `stopping`, E3 AVD-name match, lease-between-sweeps clock, boot-id match, claim activity check.
- Stream at zero viewers: no change; `proxy_tests.rs` and `seam_tests.rs` already assert the upstream stream closes (`active_streams() == 0`) with the last viewer.


## C: final review (Terra gpt-6.1-terra, xhigh)

- Round 1 on `951756a7b6` FAIL. P1: the boot id was checked before a shutdown path that still awaited keep-awake restore and could fall back to a delayed serial-only `adb emu kill`. Fixed: `reclaim_idle_emulator` checks the boot id, restores keep-awake, checks it again as the last step, then sends one hub request (`operations::shutdown_android_via_hub`) with no adb fallback (test `idle_reclaim_rechecks_the_instance_right_before_the_kill`, mutation-proven). Residual bound: the hub request itself addresses the serial; a person would have to stop GOAT's emulator and start the same AVD on that console port within one local request. P2: persistent failures kept the hub alive; reclaim now gives up after 3 attempts (test `failing_idle_reclaim_gives_up_and_lets_the_hub_stop`).

## Scope cut: automatic idle emulator reclaim (C round 2)

C round 2 on `e21bbb8df0` kept a P1: the guest `boot_id` is restored from a Quick Boot snapshot, so two instances started from the same snapshot can share it, and the hub's shutdown request addresses only the serial (up to a 45 s timeout). No process-instance-bound shutdown exists in goat2 (the external `expo-device-hub` owns the emulator process), so automatic reclaim cannot be made safe here. Per the owner's cap (cut scope after the last round) and the reviewer's recommendation, the reclaim, its exclusive hub claim, boot-id plumbing and tests were removed; the PR keeps the physical iOS `run_action` fix and the `-cores` cap. Follow-up: idle emulator reclaim needs a hub (or GOAT-spawned emulator) API that stops a specific process instance, for example by PID from the emulator discovery file plus process start time.

## Verification

See the PR description for the exact head, commands and results.
