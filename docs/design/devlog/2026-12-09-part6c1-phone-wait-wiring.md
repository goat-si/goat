# Part 6C-1: phone wait, pressKey and releaseHid wiring

## Goal

Agents can wait on a phone screen and press keyboard keys through `screen.phone()`: `phone.waitFor(text)`,
`phone.waitGone(text)`, `phone.waitStable()`, `phone.pressKey(key)` and `phone.releaseHid()` work end to end
(goat2-phone engine and adapter, host phone port, cell prelude, catalog and phone-use skill), and a wait only
reports success after it really looked at the screen.

## Baseline & Audit Evidence

Baseline `6c49e20b8fe3` (audit), branch base `d61e5c523a` (no change in the touched crates between them).

- Observed (read): `PhoneCommand` has 13 variants (`crates/goat2-phone/src/protocol.rs:377`), the cell wire
  surface had 12 methods with none for PressKey, WaitFor, WaitGone, WaitStable, WaitAuth or ReleaseHid
  (`crates/goat2-host-screen/src/screen/phone_port.rs:36`, `crates/goat2-screen-cell/src/prelude.js:2262`).
- Observed (read): the engine's WaitFor/WaitGone arm returned Confirmed without observing
  (`crates/goat2-phone/src/engine.rs:1435` at `6c49e20b8fe3`).
- Observed (read): sidecar batches went to the daemon in one call (`crates/goat2-phone/src/adapter.rs:1025`).
- Observed (measured): prompt-budget 19592 B of 19592; this change adds no resident prompt text.
- Pre-build audit: Codex gpt-6.1-terra (high), 9 rounds, final round 0 P0/P1 on the 6C-1 scope.

## Decisions

- One wait loop (`crates/goat2-phone/src/wait.rs`) used by the adapter (sidecar and in-process devices) and the
  engine. A poll is used only between two inactive privacy-curtain snapshots with equal epochs; WaitGone
  confirms only on a complete observation (non-malformed, non-empty elements and explicit `false` for
  locked, secureScreenDetected and privacyCurtainActive); each observation is bounded by the wait deadline.
- Waits send no input: host replies are `Effect::NotSent` even when the device cannot confirm
  (`wait_unverified`), so a wait never taint-aborts a cell. pressKey and releaseHid keep honest effects.
- Engine batch stepping moved unchanged into `crates/goat2-phone/src/batch.rs`; the adapter runs sidecar
  batches that contain a wait step by step through it.
- waitAuth is not exposed to agents: its resume token is host-only and there is no human completion path
  yet (device UI lane plus the 6C-2 lane).
- The requested axPress refId bridge fix was not made: the physical iOS service resolves refs to labels
  before the bridge (`crates/goat2-host-device/src/physical_ios/phone_use.rs:470`). JxaHidAction and
  macos_bridge.rs do not exist on the base.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part6c1_phone_commands_wait_wiring | Part 6C-1 lane | phone verbs + wait loop | see PR (2026-12-09) |

## Verification Proofs

- Red-first: with the base `engine.rs` and `adapter.rs` and the new tests, 7 wiring tests fail
  (engine waitFor timeout, engine ref+snapshot drives the next tap, adapter waitGone polls, 4 sidecar wait
  and batch tests); with the change all pass.
- `cargo test` on goat2-phone, goat2-host-screen, goat2-screen-cell, goat2-host-mcp-catalog,
  goat2-host-skills; `cargo clippy ... -D warnings`; `cargo fmt --check`: results in the PR body.

NOT RUN: real device or simulator run of the new verbs; Windows and macOS builds (CI fast gate is Linux).

## Open Gaps

1. waitAuth for agents: closed by `goat2_part6_close_phone_device_seams_waitfor` (devlog
   `2026-12-09-part6-close-phone-device-seams-waitfor.md`): host token custody, and the person completes
   it on the phone itself (the host watches the phone go from locked or secure to unlocked).
2. Track 0 unwired-seam baseline: drop the Seam A keys for the five wired verbs once that audit lands.
3. 6C-2 (other lane): atomic boot reservation after idle kill, instance-bound emulator kill, physical iOS
   device actions routed to simctl.
