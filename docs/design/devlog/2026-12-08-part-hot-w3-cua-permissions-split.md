# PART_HOT W3 continuation: split cua/permissions.rs into topic modules

## Goal

Split `crates/goat2-host-cua/src/cua/permissions.rs` (4,722 lines, the longest production Rust file in the repository at
baseline) into cohesive topic submodules under `crates/goat2-host-cua/src/cua/permissions/` with zero behavior change,
every production file cleanly under 1,000 lines, exact preservation of all public/internal APIs, `#[cfg(target_os = ...)]`
gates, error copy, and test names/counts, and `rust-file-lines-over-1000` lowered by 1 (244 -> 243).

## Baseline & Audit Evidence

- Baseline `origin/goat2`: `ce998517d2e710a5d75b05a5e8db9315928818c4` (2026-12-08).
- Observed baseline metrics:
  - `crates/goat2-host-cua/src/cua/permissions.rs`: 4,722 lines (lines 1-2846 production, lines 2847-4722 `#[cfg(test)] mod tests`).
  - `cargo test -p goat2-host-cua -- --list`: 656 tests (37 under `cua::permissions::tests::*`), 0 doc-tests.
  - `pnpm run check:ratchets`: `rust-file-lines-over-1000` 244 / 244, `os-side-effect-apis` 0 / 0, `windows-visible-child` 0 / 0.
- Audit findings (inferred from code + `rg`):
  - Zero `tracing::` calls, `macro_rules!`, `include!`, `file!`, `line!`, or `module_path!` in `permissions.rs`.
  - `scripts/lib/os-side-effect-allowlist.ts:43` allowlists `crates/goat2-host-cua/src/cua/permissions.rs` (`maxMatches: 2`,
    `OS-TCC`) for `AEDeterminePermissionToAutomateTarget` (`askUserIfNeeded=false` non-prompting Automation preflight).
    Moving `probe_automation_tcc` into `permissions/macos_diagnostics.rs` requires renaming that allowlist key in the same commit.
  - `probe_linux_preflight_from_env` carried `#[allow(clippy::too_many_arguments)]`; moving it adds a `discipline-allow`
    reason comment so `scripts/check-discipline.ts` (`suppression-reason`) stays at 0 findings.
  - Only 4 production `super::driver::` references (lines 1335, 1467, 2627, 2768) plus 1 doc link (1443) needed updating to
    `crate::cua::driver::` when moving into child modules.
  - `probe_linux_preflight_from_env` is only referenced outside `linux_preflight.rs` by unit tests, so its re-export in
    `permissions.rs` is gated with `#[cfg(test)]` to avoid `unused_imports` warnings.

## Decisions

- Keep `crates/goat2-host-cua/src/cua/permissions.rs` as the slim parent module (matching `cua/driver.rs` and `cua/helper.rs`),
  holding the module docs, submodule declarations, `pub use self::*::*` re-exports, `PlatformPreflightDiagnostics`,
  `probe_platform_preflight`, `probe_platform_preflight_with_status`, and `#[cfg(test)] mod tests;`.
- Mechanical line-sliced split across 5 cohesive production submodules + `tests.rs`, with 100% original line coverage verified
  by script (only visibility `fn -> pub(super)`, `super::driver:: -> crate::cua::driver::`, cross-submodule doc links,
  module headers/imports, and the `suppression-reason` comment on `#[allow(clippy::too_many_arguments)]` changed):

| File | Lines | Scope |
| --- | ---: | --- |
| `crates/goat2-host-cua/src/cua/permissions.rs` | 127 | parent facade, re-exports, `PlatformPreflightDiagnostics`, `probe_platform_preflight*`, `#[cfg(test)] mod tests;` |
| `crates/goat2-host-cua/src/cua/permissions/signature.rs` | 666 | GOAT bundle IDs, Developer ID Team-ID pin policy, `CodeSignatureInfo`, `codesign` & `plutil` verification, `run_bounded` |
| `crates/goat2-host-cua/src/cua/permissions/macos_diagnostics.rs` | 412 | Gatekeeper (`spctl`) assessment + `SpctlAssessmentCache`, Automation TCC preflight (`AEDeterminePermissionToAutomateTarget`), Input Monitoring |
| `crates/goat2-host-cua/src/cua/permissions/status.rs` | 683 | `HostTcc` attribution, `Permission`, `PermissionStatus`, `WindowsPermissionStatus`, `LinuxPermissionStatus`, not-ready errors, `ScreenRecordingGuideGate`, grant steps |
| `crates/goat2-host-cua/src/cua/permissions/windows_preflight.rs` | 348 | `WindowsPreflightSnapshot`, `evaluate_windows_preflight`, Win32 desktop/WTS probes, `probe_windows_preflight*` |
| `crates/goat2-host-cua/src/cua/permissions/linux_preflight.rs` | 678 | `LinuxPreflightSnapshot`, `XDG_RUNTIME_DIR` & GNOME checks, `evaluate_linux_preflight`, `linux_session_gate`, live Linux probes |
| `crates/goat2-host-cua/src/cua/permissions/tests.rs` | 1,865 | unit tests (moved from inline `mod tests`, dedented 1 level with `use serde_json::json;` added and 7 `rustfmt` line-wrapping reflows; all 37 tests and assertions preserved; excluded from production ratchets) |

- Rename `"crates/goat2-host-cua/src/cua/permissions.rs"` to `"crates/goat2-host-cua/src/cua/permissions/macos_diagnostics.rs"`
  in `scripts/lib/os-side-effect-allowlist.ts`.
- Lower only `rust-file-lines-over-1000` in `scripts/ratchets.json` from `244` to `243`; leave unrelated lowerable ratchets untouched.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_r8_split_cua_permissions` | R8 split cua/permissions | Pure structural split of `cua/permissions.rs` (release-freeze: pushed to origin, PR held) | `f522892a394` (code split, Terra APPROVED, 2026-12-08) |

## Verification Proofs

Observed fresh on macOS (arm64) over baseline `ce998517d2e710a5d75b05a5e8db9315928818c4`:

- `cargo fmt --check` -> exit 0.
- `cargo check -p goat2-host-cua -p goat2-host --all-targets` -> exit 0, 0 warnings.
- `cargo clippy -p goat2-host-cua -p goat2-host --all-targets -- -D warnings` -> exit 0, 0 warnings.
- `cargo test -p goat2-host-cua -- --list` -> 656 tests, 0 doc-tests; sorted diff against baseline list is empty.
- `cargo test -p goat2-host-cua` -> exit 0 (`649 passed; 0 failed; 7 ignored`; all 37 `cua::permissions::tests::*` passed).
- `cargo check --workspace --all-targets --locked` -> exit 0, 0 warnings.
- `pnpm run check:ratchets` -> exit 0 (`rust-file-lines-over-1000` 243 / 243, `os-side-effect-apis` 0 / 0, `windows-visible-child` 0 / 0, 67/67 `scripts/lib` tests passed).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)` on `f522892a394`).
- Independent review: Codex `gpt-6.1-terra` (`xhigh`, round 1 on `f522892a39456d0102d28fccf309ce942b47637e`) -> **APPROVE** (0 P0/P1 findings; 1 P3 devlog wording note addressed here).

NOT RUN: Native Linux and Windows `cargo check`/`cargo test` builds (host is macOS; all `#[cfg(target_os = "linux")]` and
`#[cfg(target_os = "windows")]` gates, imports, and `pub(crate)` re-exports were audited to ensure zero unused imports or
visibility errors on those targets); full `cargo test --workspace`.

## Open Gaps

None. Branch will be pushed to `origin` under release freeze without opening or merging a PR until the coordinator lifts the freeze.
