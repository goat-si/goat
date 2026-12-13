# Phone Use on Ubuntu 22.04: pre-dispatch sidecar refusal and ABI guard (#5820)

Issue: [#5820](https://github.com/goat-si/goat/issues/5820). Base: `origin/goat2` at `7412d7243c3542e0cbb831676d739504baa765d2`.

## Problem

On Ubuntu 22.04 (glibc 2.35) `screen.phone()` bind of a booted Android emulator stopped at `phone_bind` with
`unknown_outcome` / `transport_error` / `possibleCommit: true` and "observe again". The pinned sidecar
`agent-iphone v0.1.0-alpha.14` (Linux x86_64 and arm64) needs `GLIBC_2.38`/`GLIBC_2.39`, so its `--version` check
fails during auto-install. `bc6654c385` (#5826) already made bind transport errors `NotSent`, but every cause still
read as a generic "not provisioned" refusal.

## Change

- `crates/goat2-phone/src/sidecar_failure.rs`: classifies a sidecar that cannot run into a kind
  (`sidecar_abi_unsupported`, `sidecar_launch_failed`, `sidecar_provision_failed`) and one `[a-z0-9_]` detail
  token (`glibc_2_39_required`, `exit_status_3`, `download_failed`, ...). It never keeps raw stderr or paths. The
  diagnostic travels inside `PhoneError::Transport` behind a fixed marker, so the shared serde enum and its exhaustive
  matches in other crates stay unchanged.
- `provision.rs`: `--version` drains stdout and stderr together and maps a failed exit, spawn error or timeout to
  `ProvisionError::Unrunnable`. Every provisioning error converted to `PhoneError` carries the marker.
  `sidecar.rs` / `sidecar/uds.rs`: spawn and readiness failures carry it too. All of these run before the first
  request is written.
- `crates/goat2-host-screen/src/screen/phone_engine_support.rs`: bind and discovery errors with the marker become
  `phone_unavailable`, `Effect::NotSent`, raw code = kind, detail = token, with a static message per kind. The ABI
  case says a retry will not help. `map_adapter_error` (input calls) is unchanged: transport errors stay
  `unknown_outcome`.
- Install lock: `InstallLockGuard` already unlocked on drop. A new test proves that two failed installs in a row
  neither wedge nor leave `.part-*` dirs or a cached binary, and that the lock can be taken afterwards.
- `scripts/release/verify-phone-sidecar-abi.ts` (+ `.test.ts`): reads the Linux pins from `pin.rs`, downloads them
  (or `--assets-dir`), verifies SHA-256 and audits the ELF with `verify-abi-floor.ts` against the release floor
  (glibc 2.28).

## Sidecar pin audit

`gh release list -R goat-si/agent-iphone-releases`: `v0.1.0-alpha.14` is the newest tag. `readelf --version-info` on
both Linux binaries of it: highest `GLIBC_2.39`. No compatible release exists, so the pin is unchanged.
`node scripts/release/verify-phone-sidecar-abi.ts` exits 1 for both Linux assets.

Follow-up (not in this change): rebuild `agent-iphone` for Linux x86_64 and arm64 on the glibc 2.28 floor (for example
a manylinux_2_28 / AlmaLinux 8 builder), publish a new immutable tag with the Android DEX, repin `pin.rs` and its pin
test, and run the script (exit 0) plus a booted-AVD bind/observe smoke test on Ubuntu 22.04. Until then Linux Phone
Use on glibc < 2.39 refuses bind with `sidecar_abi_unsupported` / `glibc_2_39_required`.

Other follow-ups from the C-gate (P3, not blocking): wire `verify-phone-sidecar-abi.ts` into the release prepare step in
the same change as the repin (it exits 1 on today's pin, so wiring it now would block every release); and remember an
unrunnable pinned archive per SHA so a host that cannot run it does not download and extract it again on every bind.

## C-gate

- Round 1, `codex` `anthropic/claude-opus-5-5` xhigh: no P0/P1. Fixed its P3s: the marker is accepted only at the
  start of a message (a sidecar's own error text cannot forge it); the readiness exit code waits up to 500 ms for the
  child to be reaped; a spawn `NotFound` for an existing file is `sidecar_abi_unsupported` / `loader_not_found`.
- Round 1, `antigravity` `gemini-4-neon` xhigh: P1, fixed. Real Unix hosts start the sidecar through
  `crates/goat2-host-device/src/physical_ios/native_daemon.rs` (`NativeDaemon`, the shared daemon from
  `shared_native_phone_daemon`), never through `SidecarTransport`'s own spawn, and its errors reached bind as
  "transport error: Device service unavailable". `NativeDaemon` now leads provisioning (except not-installed),
  spawn and readiness failures with the marker and passes them through `ensure_socket` unchanged, also from the
  start backoff. `supervisor_start_failure_keeps_the_sidecar_failure_reason` and
  `supervisor_early_exit_is_a_marked_launch_failure` fail on the previous `native_daemon.rs` and pass now. This is
  the one file outside the lane's listed crates; without it the fix would not reach production.
  Also fixed: P2 `--version` drains each pipe past its 4 KiB cap; P3 a verified cached binary that cannot load reports
  `Unrunnable` instead of `NotProvisioned` or a re-download (`verified_cache_that_cannot_load_reports_the_host_abi_failure`);
  detail tokens match the host refusal-code shape; the script rejects flags without values, resolves its own path
  and times out downloads.

## Verification

- `cargo test -p goat2-phone`: 130 passed. `cargo test -p goat2-host-screen -- --skip direct_cdp`: 553 passed. `cargo test -p goat2-host-device`: 333 passed.
- `cargo clippy -p goat2-phone -p goat2-host-screen -p goat2-host-device --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean.
- `node --test scripts/release/verify-phone-sidecar-abi.test.ts`: 4 passed.
- NOT RUN: the 30 `direct_cdp` real-browser tests of `goat2-host-screen` on this Linux machine. The browser exits
  before it is ready here, and it does the same on the unmodified base (`direct_cdp::process::tests::real_browser_launches_answers_and_leaves_no_orphans` fails identically).
- NOT RUN: an Ubuntu 22.04 VM bind/observe smoke test (no Jammy VM in this lane). The loader output is reproduced by a
  fake sidecar in `provision_failure_tests.rs`.
