# Sidecar pin: agent-iphone alpha.14 (2026-12-11)

Bumps the bundled `agent-iphone` sidecar from `v0.1.0-alpha.13` to `v0.1.0-alpha.14` on `origin/goat2` `b1f35bd14d`.
The release is built from agent-iphone `eeec31314f75b5f9612299421bd8e36c116a4f49` (agent-iphone #46 to #53), release run
`48773891251`. The binary still reports `agent-iphone 0.1.0`, so `SIDECAR_VERSION` is unchanged.

## Release

- The release run built every platform, but its publish step skipped the upload ("releases token secret is not set") and
  exited 0, so `goat-si/agent-iphone-releases` had no `v0.1.0-alpha.14`. It was published by hand from that run's
  artifact (as alpha.13 was), after `sha256sum -c SHA256SUMS` passed on the artifact.
- The published release was downloaded again: all seven assets are byte-identical to the artifact and pass
  `sha256sum -c` against the published `SHA256SUMS`; the `classes.dex` inside the linux-x86_64 archive has the
  same hash as the standalone one.

## Pin locations

- `crates/goat2-phone/src/pin.rs` and `crates/goat2-phone/src/sidecar_tests.rs`: tag, five archives, `classes.dex`
  and their SHA-256s, each taken from the published `SHA256SUMS` (name and hash checked as pairs).
- Comments that describe the pinned sidecar's behavior: `crates/goat2-phone/src/adapter/state.rs`,
  `crates/goat2-phone/src/adapter_input_tests.rs`, `crates/goat2-phone/src/wait_sidecar_tests.rs`.
- `docs/structure/40_deps.md` names no agent-iphone release, so it is unchanged.

## Wire compatibility

- New `status` method, and `ping` now carries `capabilities`: `foregroundBinding`, `atomicSwipeMotion`,
  `atomicSwipeMotionEdge`, `tapPoint`, `probeForeground`. alpha.13 had no `status` and a bare `ping`.
  `SidecarTransport::probe_capabilities` now reads `foreground_binding` and `atomic_swipe_motion_edge` as true;
  `dispatchSecurityGuard`, `atomicSwipeSecureScreening` and `backgroundObserve` stay unadvertised, so the host
  keeps its live foreground probe before every mutating action and keeps the caller's snapshot after a
  `background: true` probe (alpha.14 still honors it without advertising it).
- What changes in the host: a swipe with an edge or `place` motion is sent as one atomic `act` Swipe with `motion`
  and `edge` (field names and snake_case values match the sidecar's `PhoneCommand::Swipe`), and the single
  Home-button escape from an unlocked secure screen is allowed, because the sidecar now enforces
  `expectedForegroundBundle`. It does so with a live foreground probe on `act`, `batch` and `live_input`, and
  refuses a mismatch with `foreground_changed` and nothing sent. Fake-sidecar tests in `adapter_input_tests.rs`
  already cover both paths with these capability flags.
- New codes: `ax_timeout` (an accessibility snapshot past its deadline; it was `transport_error` before),
  `target_obscured_by_ime` (Android tap inside the keyboard), and `fallbackTapPoint` / `nextStep` in a
  `target_covered` refusal's detail. A UDS error `ax_timeout` maps to `PhoneError::Transport` exactly like
  `transport_error` did (fail closed). Receipt codes the host does not name reach the cell as `phone_refused` with
  nothing sent and the raw code kept. The three `target_covered` reason strings that `cover.rs` matches are unchanged.
  No host change is needed; surfacing `fallbackTapPoint` to the agent is a possible follow-up.

## Verification

- Live, linux-x86_64 `v0.1.0-alpha.14` (hash matches `pin.rs`) under `serve --mock` on a scratch socket, driven
  through `Goat2PhoneAdapter::with_sidecar_socket` by a temporary test (not committed):
  - locked screen: edge swipe, ref tap and the adapter's keypad fill are refused `device_locked`, nothing sent;
    waitStable is refused `privacy_curtain_active`.
  - after a two-phase keypad fill (`prepare_fill_secret` / `commit_fill_secret`): observe then ref tap, twice, both
    Confirmed on their own snapshots; an edge `place` swipe is Confirmed by the sidecar's atomic Swipe (its detail
    echoes `edge: bottom`, `motion: place`); waitStable is Confirmed with `settled: true`; an `act` with a
    wrong `expectedForegroundBundle` is refused `foreground_changed`, nothing sent; the session stays untainted.
  - raw `wait_stable` act still answers without security flags, as the host's sampling assumes.
- NOT RUN: physical iPhone, iOS Simulator or Android device runs of alpha.14; the darwin and windows binaries were
  checked only by hash.
