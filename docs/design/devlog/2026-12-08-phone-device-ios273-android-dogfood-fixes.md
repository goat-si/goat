# Phone and device dogfood fixes: physical iOS 27.3 and Android (nightly 20261208.2)

## Goal

Agents and people can drive a physical iPhone on iOS 27.3 and an Android emulator through GOAT without
false lock reports, preview timeouts, lost control or oversized replies: the sidebar/PiP screenshot of a
physical iPhone answers within the client's timeout, `phone.claimControl()` works after a person used the
phone, `device.close({ shutdown: true })` stops an Android emulator, and `phone.observe` fits the cell's
return and image budgets.

## Baseline & Audit Evidence

Baseline `025fedd378` (`origin/goat2`, 2026-12-08).

- Reported (dogfood on nightly 20261208.2, physical iPhone iOS 27.3 and Android emulator): sidebar/PiP
  `/screenshot` 504 or false `device_locked`; `physical iOS keep-awake start failed` in the host log;
  daemon "Control is disabled" every 30 s; agent `control_lock_denied` after a sidebar tap; Android
  `device.close({ shutdown: true })` refused `unsupported`; a stale `emulator-*` entry in `open[]` after
  an external `adb emu kill`; dense WebView observe `reply_too_large`; second observe screenshot in one
  cell `image_too_large`; coordinate taps that did nothing.
- Inferred from code (at the baseline):
  - The idle sweeper held the physical iOS activity write lock across keep-awake revalidation, and
    screenshots wait on its read side (`crates/goat2-host-device/src/physical_ios/mod.rs`).
  - Keep-awake held a mutex shared by every device across an unbounded daemon call
    (`crates/goat2-host-device/src/physical_ios/idle.rs`).
  - An unconfirmed lock state (timeout, error, missing field) was reported `device_locked`
    (`crates/goat2-host-device/src/physical_ios/native_backend_media.rs`).
  - The host's physical iOS service kept a preempting control lease with no expiry after a person's input
    (`crates/goat2-host-device/src/physical_ios/native_backend.rs`).
  - Keep-awake without a lease omitted `readOnly: true`, which the pinned daemon (v0.1.0-alpha.7, source
    read at its release commit) requires.
  - Close with shutdown refused emulators GOAT did not boot, and closing by AVD name after an external kill
    missed the session on the old serial (`crates/goat2-host-device/src/device/mod.rs`).
  - Observe cut elements only by count (`crates/goat2-host-screen/src/screen/phone_engine.rs`), and the
    engine got the whole cell image budget (`crates/goat2-host-screen/src/screen/child/phone_call.rs`).
  - Coordinate taps sent touch begin and end back to back and answered `confirmed`.

## Decisions

- `device.close({ shutdown: true })` may stop an emulator a person started only while the closing thread
  is its sole holder (owner request). Shared devices keep the existing rule (simulators and GOAT-booted
  emulators, pinned by `crates/goat2-host-device/src/device/seam_tests.rs`). The shutdown runs before
  the sessions are dropped, behind a gate that refuses new opens, so a failed shutdown can be retried.
- An unconfirmed iPhone lock state is the retryable `lock_state_unknown` (HTTP 503); only a real lock
  signal is `device_locked`. Pixels and input stay withheld in every doubtful case.
- The service releases its own lease about 2 s after the person's last input (owner and epoch checked,
  retried until the daemon answers) instead of after every event, because a daemon release detaches
  virtual HID.
- A screenshot over the remaining cell image budget is re-encoded as a smaller JPEG (bounded steps, only
  after privacy checks) using the `image` crate with only its PNG and JPEG codecs
  (`docs/structure/40_deps.md`).
- Coordinate taps hold 80 ms and answer `verdict: "delivered"`, `screenVerified: false`.
- The Android accessibility duplicate (one labelled React Native node plus an unlabelled Compose node per
  button) is a separate mobile PR, #4573.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_wave_k_ios273_android_host_fixes` | host phone/device lane | host fixes above | see the PR (2026-12-08) |
| `goat2_wave_k_android_ax_dedupe` | same lane | mobile, PR #4573 | landed `b7174228fd` (2026-12-08) |

## Verification Proofs

Every fix has a unit test that failed on the code before it and passes after (named in each commit).
Run on the host branch on Linux: `cargo test -p goat2-host-device -p goat2-phone -p goat2-host-screen`,
`cargo clippy ... --all-targets -- -D warnings`, `cargo check -p goat2-host-device --no-default-features
--all-targets`, `cargo fmt --check`, `python3 scripts/check-layers.py --manifests`; results are in the PR.

NOT RUN: a physical iPhone on iOS 27.3 with the pinned daemon (sidebar screenshot latency, agent claim after
a sidebar tap, daemon log free of "Control is disabled"); an Android emulator (dense WebView observe, two
screenshots in one cell, close with shutdown, external kill then close by AVD name); macOS builds of the
host crates; the shutdown-failure retry path (it reaches the real `adb`).

## Open Gaps

1. Live re-check of every item above on the next nightly (physical iPhone and Android emulator).
2. The web preview client could honour `retryable` and `Retry-After` on physical iOS screenshots.
3. The duplicate "Screen activity" PiP card in the web preview sessions is a UI follow-up.
