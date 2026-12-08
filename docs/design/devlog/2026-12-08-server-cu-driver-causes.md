# Server computer use: typed driver-missing causes and a local verified install (#4145, #4147)

## Goal
- #4147: a host without a computer use driver says why for its platform and install kind, with a next step
  that works for that package, instead of "Install a GOAT 2 build that includes computer use".
- #4145: a server install has a supported, explicit, local way to get the pinned verified driver where that
  can work, and says so honestly where it cannot (macOS).
- #4146 boundary: installing never turns computer use on, never grants an OS permission, and is not
  reachable by a remote caller (it is a local `goat2` CLI command, not a host API).

## Audit (origin/goat2 3d5b73bc3f)
- `crates/goat2-host-cua/src/cua/engine/mod.rs` readiness: `resolve_probe()` returned a diagnostic that was
  dropped; every missing driver answered the generic text. `engine/readiness_wedge.rs` did the same for
  Windows/Linux; `engine/settings_overlay.rs` told packaged hosts to set `GOAT2_CUA_HELPER`/`GOAT2_CUA_DRIVER`,
  which packaged hosts ignore.
- `provision.rs` already lets packaged macOS and Linux servers fall through to the verified cache and the
  opt-in installer (#4195), but the only way to opt in was an env var on the service, and the hint named
  `scripts/fetch-cua-driver.sh`, which a server install does not have.
- macOS: `PermissionStatus::host_attributed_with_mode` (`permissions.rs`) accepts grants only when the host
  itself is a signed GOAT `.app`, even through the signed helper. A launchd `goat2-host` from the server
  archive is a bare binary, so a downloaded driver (or a copied helper) always ends `identity_unverified`.
  Supporting macOS server computer use needs a TCC trust-policy change; that is an owner decision.
- `screen.run` availability mapped a disabled setting to `no_host` and every other failure to
  `helper_unavailable`, with no code.

## Decisions
- New `crates/goat2-host-cua/src/cua/driver_setup.rs`: `DriverMissingCause` (unsupported platform, app helper
  missing, macOS outside the app, incomplete Windows bundle, not installed, unknown), classified from the host
  executable and platform. Every cause keeps `computer_use_driver_missing` (routing, audit and nothing-sent
  semantics unchanged) with its own message and fixed next step. Engines with no data dir (tests) keep the
  generic text.
- Readiness, the Windows/Linux readiness evaluator, the session-start error and the macOS
  `identity_unverified` branch for a host outside the app use the cause.
- `screen.run` app availability adds `code` and `nextStep` beside the v1 `reason` (additive JSON).
- `goat2 computer-use install-driver` (`crates/goat2-host-cli/src/cli/computer_use_cmd.rs`) runs
  `install_pinned_driver`: packaged Windows verifies its bundle and never downloads; Linux and unpackaged
  hosts reuse the verified cache or download, SHA-256 verify and atomically install the pinned archive; macOS
  and unknown platforms are refused with the reason. Output carries no host paths.
- macOS server support (a signed, team-pinned anchor for a bare server host, or a stable helper copy plus a
  relaxed attribution rule) stays open pending the owner's decision; #4145 stays open for it.

## Verification
Review: Codex `gpt-6.1-terra` xhigh, round 1 on `f332a63bc3`: no P0/P1. Three P2 fixed forward in the next commit:
a packaged Linux bundle with a broken driver entry now classifies as an incomplete bundle (and the bundle
next step names no Windows-only files); the CLI shows only a typed summary of a failed install (raw
provisioning errors can name host paths); on Windows the CLI refuses when no `goat2-host.exe` sits beside it
(a packaged host would never use a downloaded driver). The macOS wording now says GOAT's attribution rule,
not a macOS limit.

Red first (observed failing before the fix):
- `cargo test -p goat2-host-cua --lib -- real_host_without_a_driver` -> FAILED (generic text) before; ok after.
- `cargo test -p goat2-host-core --lib -- screen_run_app_availability_carries_the_exact_code_and_next_step` ->
  FAILED (no `code`/`nextStep`) with `screen_run.rs` reverted; ok after.
Gates: see the PR body for the exact commands and results on the final head.

NOT RUN: live Mac mini launchd reproduction; Linux and Windows runtime install of the real pinned archive
(covered by existing `provision.rs` tests with mock ops); TCC grants.
