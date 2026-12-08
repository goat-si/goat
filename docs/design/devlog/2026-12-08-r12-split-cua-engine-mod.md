# PART_HOT W3 R12: split cua/engine/mod.rs below 1,000 lines

## Goal

Split `crates/goat2-host-cua/src/cua/engine/mod.rs` (3,907 lines at `75ade9b03c7`) into cohesive topic
submodules under `crates/goat2-host-cua/src/cua/engine/` so every production file is cleanly under
1,000 lines, with zero behavior change, zero public API change, exact test count preservation, and
no edits to `scripts/ratchets.json` or `cua/permissions.rs`.

## Baseline & Pre-Build Audit (P/A)

- Work class: **C3** (pure structural split of the CUA desktop engine covering `AppEngine`,
  emergency stop / activity handles, secure-input FFI / screenshot redaction, RAII guards, driver
  adapters, and batch dispatch).
- Base commit: `origin/goat2` at `75ade9b03c7263e30943ac5843ac05aecd99eec7`.
- Baseline tests: `cargo test -p goat2-host-cua -- --list` -> **656 tests** (0 doc-tests).
- Baseline ratchets: `rust-file-lines-over-1000` at `244 / 244`; no allowlist or script references
  `crates/goat2-host-cua/src/cua/engine/mod.rs` by path.
- Public items audited: `ApprovalDesk`, `PermissionGuide`, `EmergencyStopReport`,
  `ControlStateObserver`, `CuaAppEngine` remain defined in `mod.rs`; `app_error` and
  `secure_input_active` move to `errors_redaction.rs` and are re-exported with `pub use` in `mod.rs`.
- Platform `#[cfg]` audit: moved `#[cfg(target_os = "macos")]` / `#[cfg(not(target_os = "macos"))]`
  in `errors_redaction.rs` and `#[cfg(target_os = "linux")]` in `app_engine.rs` (`super::` rewritten
  to `crate::cua::` everywhere in moved child modules, including inside the Linux `cfg` block).
- Tracing audit: all `tracing::*!` calls specify explicit targets (`"goat2_host::cua::engine"` or
  `"goat2_host::cua"`), preserving exact log targets after moving.

## Split Layout (B)

| File (`crates/goat2-host-cua/src/cua/engine/`) | Lines | Responsibility |
| --- | ---: | --- |
| `mod.rs` | 754 | Module docs/wiring, re-exports, public traits/types (`ApprovalDesk`, `PermissionGuide`, `EmergencyStopReport`, `ControlStateObserver`), `Inner`, `CuaAppEngine` + `Drop`, shared constants/helpers, `#[cfg(test)] mod tests` |
| `activity_stop.rs` | 450 | `ActivityHandle`, `EngineStopHandle`, `MonitoredHumanEvent`, `record_monitored_human_input`, cursor/overlay pause helpers |
| `app_engine.rs` | 488 | `impl AppEngine for CuaAppEngine` (readiness, audited `call`, availability diagnostics, thin delegations for `preflight_batch` and `call_press_key_batch`) |
| `batch_preflight.rs` | 291 | `CuaAppEngine::preflight_desktop_batch_calls` (atomic desktop & browser-surface batch preflight; local `BatchMemberRef<'a>` type alias avoids `clippy::type_complexity` without suppression) |
| `driver_adapters.rs` | 451 | `ObserveVia`, `LaunchVia`, `UnlockedWaitVia`, `SettleVia` trait adapters |
| `errors_redaction.rs` | 435 | `app_error`, static refusal/error text, macOS `IsSecureEventInputEnabled` FFI / `secure_input_active`, screenshot redaction helpers |
| `guards.rs` | 361 | RAII guards (`ShownGuide`, `SecureWatch`, `CallSpan`, `InFlightGuard`, `CaptureOverlayGuard`, `OverlayToolGuard`, `OverlayActingGuard`) |
| `press_key_batch.rs` | 765 | `CuaAppEngine::call_press_key_batch_inner` (C3 `run_steps` batch fast-path) |

## Verification Proofs (C)

- String-literal fidelity check across `mod.rs` + 7 new modules vs `origin/goat2:crates/goat2-host-cua/src/cua/engine/mod.rs`: 423/423 literals byte-identical.
- `cargo fmt --check`: pass (exit 0).
- `cargo clippy -p goat2-host-cua -p goat2-host --all-targets -- -D warnings`: pass (exit 0, 0 warnings).
- `cargo test -p goat2-host-cua -- --list`: 656 tests; sorted list diff vs baseline empty.
- `cargo test -p goat2-host-cua`: 649 passed, 0 failed, 7 ignored (0 doc-tests); 0 `.dSYM` bundles.
- `pnpm run check:ratchets`: pass; `rust-file-lines-over-1000` dropped `244 -> 243 / 244` (`scripts/ratchets.json` intentionally left untouched to avoid parallel R6–R11 conflicts).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)` (exit 0 on `e12b44f57c410edfe7ffbbca5659626369402c77`).

NOT RUN: Linux/Windows cross-compilation (macOS host; non-macOS `#[cfg]` blocks manually audited for `crate::cua::` path correctness); full `cargo test --workspace`.

## Review

- Terra (`gpt-6.1-terra`, `reasoningEffort: xhigh`, `role: review`, `thr_4351aeeca0f4d9d1d74fec1d54c51f12`): **APPROVE (Round 1)** on `e12b44f57c410edfe7ffbbca5659626369402c77` vs `75ade9b03c7263e30943ac5843ac05aecd99eec7` — zero P0/P1 findings; static normalized line comparison confirmed only intended module/path/visibility changes, formatting, `BatchMemberRef<'a>` alias, and batch delegations; `#[cfg]` blocks, re-exports, and tracing targets verified; zero parity regressions identified.

## Active Branches / SHAs

| Branch | Scope | Code SHA |
| --- | --- | --- |
| `goat2_r12_split_cua_engine` | `cua/engine/mod.rs` split (<1,000 lines/file) | `e12b44f57c410edfe7ffbbca5659626369402c77` (pushed under `.2` release freeze; no PR opened) |
