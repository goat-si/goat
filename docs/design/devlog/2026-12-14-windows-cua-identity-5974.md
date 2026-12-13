# Windows CUA Host-Side App Identity Hardening (#5974)

## Goal
Stop Computer Use on Windows from falling back to ephemeral `pid <N>` approval keys (`"Allow GOAT to use pid 27016?"`) for non-Start-Menu / unpacked executables (such as unpacked Electron apps) when `cua-driver` reports `bundle_id: null` with either a populated `launch_path` (`0.73.1-goat.14+`) or both `bundle_id: null` and `launch_path: null` (`0.73.1-goat.13` / edge processes), while preserving fail-closed security boundaries for excluded apps (GOAT itself, credential managers, Windows Settings/security tools) and elevated/UIPI-restricted processes.

## Baseline & Audit Evidence
- **Baseline commit:** `39c89a0694695fc223d06b9a038abf55936528c0` (`origin/goat2`), 2026-12-14.
- **Work class:** C4 (Windows CUA app identity, approval persistence keying, host-process exclusion, UIPI/spoof safety).
- **Reported symptom (reported by coordinator on 2026-12-14, GitHub issue #5974):** On a Windows host, `screen.discover()` reported `{ bundle_id: null, launch_path: null, name: "electron.exe", pid: 40332 }` for an unpacked Electron app, causing Computer Use approval to fall back to ephemeral `pid <N>` (`"Allow GOAT to use pid 27016?"`) and forcing re-approval on every process restart.
- **Observed code findings (read at `39c89a0694`):**
  1. `crates/goat2-host-cua/src/cua/engine/bind.rs:171-202`, `222-235`, `251-261`, `281-300`, `365-374`, `491-560`:
     - Row identity extraction inspects only `bundle_id` and `executable`, ignoring `launch_path` populated by `cua-driver 0.73.1-goat.14+`.
     - When both `bundle_id` and `launch_path` are absent/null on Windows (`0.73.1-goat.13` or edge processes), `bind_app` has no Win32 `QueryFullProcessImageNameW` fallback and falls back to untrusted `name` or ephemeral `format!("pid {pid}")` (`bind.rs:529-532`).
     - `bind.rs:368` only suppresses pid-filtered `list_windows({ pid })` for unadmitted apps on Linux, so on Windows with `app_bundle.is_none()` and one matching row, `cua-driver` refuses `list_windows({ pid })` with `bounded_resource_outside_manifest` before `match_bind_window` runs.
     - `bind.rs:525` (`row_identity.or(bundle_id.clone())`) would allow caller-supplied `bundle_id` to override an unresolved Windows target.
  2. `crates/goat2-host-cua/src/cua/desktop/host.rs:35-42`, `45-81`, `300-313`:
     - `bundle_of(row)` checks only `bundle_id`, ignoring `executable`, `launch_path`, and Windows live PID fallback. Lease holder marking (`with_holders`) therefore misses rows keyed by Windows executable path and sets `holdersUnknown: true`.
  3. `crates/goat2-host-cua/src/cua/desktop/windows.rs:726-733`, `801-816`:
     - `match_bind_window` checks only exact string equality on `bundle_id` and `executable`, missing `launch_path`, Windows path normalization equivalence, and live Windows PID resolution on `0.73.1-goat.13`.
  4. `crates/goat2-host-cua/src/cua/approvals.rs:107-127`, `159-174` and `crates/goat2-host-cua/src/cua/desk_log{,.rs,/log_reads.rs,/late_cards.rs}`:
     - Ephemeral PID keys (`pid <N>` / `pid:<N>`) can persist into `AppApprovals.always` and durable `desk_log` `AcceptForSession` reads (`always_allowed_in`, `always_allowed_apps_in`, `mentioned_app_admitted_in`, `DeskEvents::witnesses`, `slim_desk_input`, `carry_late_answers`, `carry_app_always_allows`), creating a PID-reuse approval hijacking vector.
  5. `crates/goat2-host-cua/src/cua/pid_ownership.rs:156-191`, `281-324`:
     - `SystemProcessInspector::inspect` returns `None` on Windows, so `is_host_owned_pid` always returns `false` and `inspect_live_pid` returns `None`.
     - `classify_pid_ownership` lacks a `parent.start_time_us <= child.start_time_us` monotonicity check needed for Windows static `ppid` PID-reuse fencing.
  6. `crates/goat2-host-cua/src/cua/manifest.rs:303-309`, `355-363`, `511-561`:
     - `GOAT_EXCLUDED_EXECUTABLES` omits Windows GOAT desktop/host/helper binaries (`goat 2.exe`, `goat 2 (dev).exe`, `goat 2 (nightly).exe`, `goat2-host.exe`, `goat2-host`, `cua-driver-uia.exe`, `cua-cursor-theme.exe`, `cua-cursor-theme`, `goat2-pen.exe`, `goat2-pen`).
     - `PROTECTED_BUNDLE_PREFIXES` omits `windows.immersivecontrolpanel` (Windows 10/11 Settings UWP AUMID).
     - `excluded()` basename extraction does not strip NTFS alternate data streams (`:...`) or trailing dots/spaces (`taskmgr.exe::$DATA`, `regedit.exe.`).
  7. `crates/goat2-host-cua/src/cua/uipi.rs:91-151`, `229-239`, `308-342`:
     - `uipi::preflight` intentionally defers (`None`) on `TargetProbe::Unknown` or `own_facts() == None`, so it cannot be inverted as a fail-closed identity gate, and opening a second `OpenProcess` handle would create a PID-reuse TOCTOU gap. `uipi.rs` already has `win::own_facts()`, `win::facts(handle)`, and `win::window_owner(hwnd)` which can be exposed as `pub(crate)` fail-closed single-handle helpers.

## Decisions & Revised Architecture Plan (Post Dual A-Gate Round 1)
All P0, P1, and P2 findings from Dual A-Gate Round 1 (`8ffb3343`, `ee7472eb`) are incorporated below:

1. **Fail-closed single-handle Win32 token & HWND helpers (`crates/goat2-host-cua/src/cua/uipi.rs`):**
   - Expose `#[cfg(windows)] pub(crate) fn is_handle_same_or_lower_privilege(process_handle: *mut c_void) -> bool`:
     - Reuses `win::own_facts()` and `win::facts(process_handle)` with zero duplicate `advapi32` FFI.
     - Returns `true` **only** when `own_facts()` is `Some(own)` AND `facts(process_handle)` is `Ok(target)` AND `target.integrity_rid <= own.integrity_rid` AND `(!target.elevated || own.elevated)`. Fails closed (`false`) on `AccessDenied`, `Failed`, or `own == None`.
   - Expose `#[cfg(windows)] pub(crate) fn window_owner_pid(window_id: u64) -> Option<u32>` (reusing `win::window_owner`).

2. **Dedicated SSOT helper module (`crates/goat2-host-cua/src/cua/windows_identity.rs` + `windows_identity_tests.rs`):**
   - `normalize_windows_executable_path(raw: &str) -> Option<String>`:
     - Rejects empty/whitespace-only, any `c.is_control()` or `\u{2028}`/`\u{2029}`, and any trailing `\` or `/`.
     - If raw starts with `\\?\` (before slash conversion), rejects any `/` in the string; otherwise converts `/` -> `\` first and rejects `\\.\` (blocking `//./` and `\\./`).
     - Strictly accepts only:
       - Drive: `<ASCII-alpha>:\<rest>` (at least 1 component after `X:\`)
       - Extended drive: `\\?\<ASCII-alpha>:\<rest>` (rejecting `\\?\\...`, `\\?\Volume{...}`, `\\?\GlobalRoot\...`)
       - UNC: `\\<server>\<share>\<rest>` (at least 3 components: server, share, and >=1 file component)
       - Extended UNC: `\\?\UNC\<server>\<share>\<rest>` (ASCII case-insensitive `UNC`, >=3 components)
     - Validates every component: rejects empty components (consecutive separators), `.` / `..`, any `:` (blocks all NTFS ADS), invalid Win32 filename chars `< > " | ? *`, and any component ending in `.` or ASCII space.
     - Canonicalizes via `manifest::app_key` and verifies non-empty normalized path.
   - Single-handle live process probe (`LiveProcessProbe { image_path: String, same_or_lower_privilege: bool, start_time_us: u64 }`):
     - Opens **one** `HANDLE` via `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)` with RAII `CloseHandle` guard (rejects `pid <= 4`).
     - Verifies process is still alive via `GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE (259)` (prevents Windows zombie exited processes with open handles from appearing alive).
     - Reads `GetProcessTimes(handle, ...)` (`start_time_us > 0`, failing closed on failure).
     - Reads `QueryFullProcessImageNameW(handle, 0, ...)` with dynamic buffer growth from 1024 up to 32768 `u16`s on `ERROR_INSUFFICIENT_BUFFER (122)` (never silently truncates long paths).
     - Reads `uipi::is_handle_same_or_lower_privilege(handle)` on that exact same handle (zero TOCTOU).
   - `WindowsRowIdentity::{Stable(String), Excluded, Unresolved, StaleWindowOwner}` + pure injectable `resolve_windows_row_identity_with(...)`:
     - Optional HWND live-owner fence (when `requested_window > 0`): check `window_owner(requested_window)` before and after the single-handle probe; if `owner_before.is_some_and(|o| o != pid32)` or `(owner_before.is_some() && owner_after != owner_before)` or `owner_after.is_some_and(|o| o != pid32)` -> return `StaleWindowOwner` (`bind.rs` maps to `stale_reference`).
     - Checks `is_host_owned(pid)` first -> `Excluded`.
     - Checks `approvals::is_excluded` on all reported fields (`bundle_id`, `executable`, `launch_path`, `row.name`, `extra_names`) AND on the live kernel `image_path` **even if elevated/token-denied** -> `Excluded`.
     - If live probe succeeded and `same_or_lower_privilege == false` (elevated / UIPI-restricted / token denied): fail closed to `Unresolved` (never minting a `Stable` identity even if `launch_path`/`executable` was provided by the driver).
     - If live probe succeeded and `row` provided a Windows-path `executable` or `launch_path` whose normalized path disagrees with the live kernel normalized `image_path` (excluding UWP AUMIDs hosted inside `applicationframehost.exe`): fail closed to `Unresolved` (never trusting a stale/spoofed row path).
     - Rejects malformed Windows-path-like `bundle_id`s (e.g. `C:\..\evil.exe`, `\\.\pipe\x`, ADS/trailing-dot) and `is_ephemeral_pid_key` values rather than passing them through as opaque `BundleId`s.
     - Priority order for `Stable`: valid `bundle_id` (normalized if Windows path; preserved if UWP AUMID / reverse-DNS) -> normalized `executable` -> normalized `launch_path` -> live `image_path` (ONLY when `same_or_lower_privilege == true` AND basename != `applicationframehost.exe` so the shared UWP host never conflates Calculator/Settings/Security under one `AlwaysAllow` key).
     - Never promotes bare `name` / `app_name` to `Stable`.
   - Shared SSOT matcher `row_matches_app_id(row, wanted)` used by both `bind.rs` and `desktop/windows.rs`.

3. **Windows `ProcessInspector` & `is_host_owned_pid` (`crates/goat2-host-cua/src/cua/pid_ownership.rs`):**
   - Enforce `parent.start_time_us <= child.start_time_us` on every parent-child edge in `classify_pid_ownership` (protects Windows static `ppid` against PID reuse while keeping all existing macOS/unit tests passing).
   - Implement `SystemProcessInspector` on `#[cfg(windows)]` using the single-handle probe (`GetExitCodeProcess == STILL_ACTIVE`, `GetProcessTimes`, `QueryFullProcessImageNameW`, `uipi::is_handle_same_or_lower_privilege` mapping `true -> uid=0`, `false -> uid=1`) plus Toolhelp32 `ppid` lookup (with batch-snapshot helper so multi-row callers take at most 1 snapshot).
   - Dedicated pure injectable `is_windows_host_owned_pid_with(...)` (never using macOS's `SelfOrDescendant` walk that would falsely exclude `launch_app`-spawned apps whose parent chain is `cua-driver.exe -> goat2-host.exe`):
     - Excludes `self_pid`, `GOAT2_COMPUTER_USE_HOST_PID`, and any process whose normalized path matches `self_exe` or `GOAT_EXCLUDED_EXECUTABLES` (never generic `electron.exe` by basename).
     - Identifies GOAT desktop root PID(s): `parent_of(self_pid)` (only if `parent.start_time_us <= self.start_time_us` and basename is `goat 2*.exe` or `electron.exe`) plus `GOAT2_COMPUTER_USE_HOST_PID` (if basename is `goat 2*.exe` or `electron.exe`).
     - Walks up from `target_pid` (bounded depth <= `MAX_ANCESTOR_DEPTH`, verifying `parent.start_time_us <= child.start_time_us` per hop) **only while every node's normalized `executable_path == root.executable_path`**; returns `true` if the walk reaches `root.pid`. Covers main + direct + nested Electron children of this `GOAT 2 (Dev)` instance without ever excluding external Electron apps or `launch_app`-spawned apps.

4. **Host row identity & lazy lease matching (`crates/goat2-host-cua/src/cua/desktop/host.rs`):**
   - Extend `bundle_of(row)` to check `bundle_id` -> `executable` -> normalized Windows `launch_path` (pure, deterministic).
   - Make `app_of(rec)` lazy in `mark_held_rows` (invoked only when `named && pid_holder.is_none()`).
   - Add `with_holders_with_resolver(...)` (injectable) and wire `with_holders(...)` on Windows to skip non-running rows (`pid == 0 || running == false`) and lazily resolve missing row identities via single-handle `QueryFullProcessImageNameW` + non-elevated + non-`applicationframehost.exe` check for both `ListKey::Apps` and `ListKey::Windows` (`app_rows.is_some()`).

5. **Bind & window matching (`crates/goat2-host-cua/src/cua/engine/bind.rs`, `crates/goat2-host-cua/src/cua/desktop/windows.rs`):**
   - `bind.rs:368`: suppress pid-filtered `list_windows({ pid })` when `(cfg!(target_os = "linux") || cfg!(target_os = "windows")) && app_bundle.is_none()`.
   - `bind.rs:171-208`: validate/normalize Windows-path `bundle_id` (after `mentionId` validation); when `bundle_id.is_none()` and `name.is_some()`, pre-populate `app_bundle` only if all matching rows resolve to one identical `Stable(id)` (deferring to post-`match_bind_window` if multiple `electron.exe` instances differ or any row is excluded/unresolved).
   - `bind.rs:217-235` and `desktop/windows.rs:726-733`: use shared `windows_identity::row_matches_app_id`; on Windows when `requested > 0`, `bundle_id` is a valid Windows executable path, `pids.is_empty()`, and `listed` has running rows lacking `bundle_id`/`executable`/`launch_path` (`0.73.1-goat.13`), skip the early `target_missing` bail-out so `list_windows({})` + `match_bind_window` resolves the target window's live PID in O(1).
   - `bind.rs:491-560`: exhaustive match on `WindowsRowIdentity`:
     - `Excluded` -> `Err(app_excluded)`
     - `StaleWindowOwner` -> `Err(stale_reference)`
     - `Stable(id)` -> `row_bundle = Some(id.clone())`, `app_id = id`
     - `Unresolved` (on Windows) -> `row_bundle = None`, `app_id = format!("pid {pid}")` (never `.or(bundle_id)` or `.or(name)`).
   - `bind.rs:545`: compare `app_bundle` vs `app_id` via `app_key` (avoiding duplicate prompt/restart on case/slash differences).
   - Keep `desktop/windows.rs` (948 lines) `< 1,000` lines by delegating to `windows_identity` (~10 lines) and placing all new tests in `windows_identity_tests.rs`.

6. **Approval & durable `desk_log` ephemeral PID hardening + `manifest.rs` exclusions:**
   - `crates/goat2-host-cua/src/cua/approvals.rs`:
     - Add `pub fn is_ephemeral_pid_key(app: &str) -> bool` matching trimmed ASCII-case-insensitive `^pid(?::|\s+)\s*\d+$`.
     - In `answer()`: if `is_ephemeral_pid_key(app)` and `answer == AppAnswer::AlwaysAllow`, downgrade to `AppAnswer::AllowOnce` in `this_run` only (never insert into `self.always`).
     - In `verdict_in_run()`: guard `self.always` lookup with `!is_ephemeral_pid_key(&key)`.
     - In `snapshot()` and `restore()`: strip `is_ephemeral_pid_key`.
   - `crates/goat2-host-cua/src/cua/desk_log.rs`, `desk_log/log_reads.rs` (953 -> ~958 lines, `< 1,000`), `desk_log/late_cards.rs`:
     - Ignore `is_ephemeral_pid_key` in `always_allowed_in`, `always_allowed_apps_in`, `mentioned_app_admitted_in`, `DeskEvents::witnesses`, `slim_desk_input`, `carry_late_answers`, and `carry_app_always_allows`.
   - `crates/goat2-host-cua/src/cua/manifest.rs`:
     - Strip NTFS ADS (`:...`) and trailing dots/spaces from `basename` inside `excluded()`.
     - Add `"windows.immersivecontrolpanel"` to `PROTECTED_BUNDLE_PREFIXES`.
     - Add `"goat 2.exe"`, `"goat 2 (dev).exe"`, `"goat 2 (nightly).exe"`, `"goat2-host.exe"`, `"goat2-host"`, `"cua-driver-uia.exe"`, `"cua-cursor-theme.exe"`, `"cua-cursor-theme"`, `"goat2-pen.exe"`, `"goat2-pen"` to `GOAT_EXCLUDED_EXECUTABLES`.

7. **Coordination boundaries:**
   - Zero changes to `crates/goat2-host-core/src/` (net prod lines = 0 <= 0).
   - Zero changes to `crates/goat2-host-cua/src/cua/engine/approve_list.rs` or `crates/goat2-host-cua/src/cua/engine/input.rs` (sibling lane #5976) or cross-thread MCP files (sibling lane #5975).
   - Every touched Rust file `< 1,000` lines.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/win-coord-5974-windows-cua-identity` | #5974 (Windows CUA identity) | `goat2-host-cua` Windows identity, `approvals.rs`, `desk_log/*`, `desktop/host.rs`, `pid_ownership.rs`, `uipi.rs`, `bind.rs`, `windows.rs`, `manifest.rs` | `18855aea30` + C-Gate Round 1 fixes (2026-12-14) |

## Verification Proofs
- Baseline discipline check (`2026-12-14`, commit `39c89a0694`):
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)` (exit 0).
- Dual A-Gate Round 1 (`2026-12-14`, 2x `antigravity / gemini-4-neon`):
  - Reviewer #1 (Security & Identity): `REQUEST_CHANGES` (3 P0, 3 P1, 2 P2) -> all addressed.
  - Reviewer #2 (Integration & Cross-OS Regression): `REQUEST_CHANGES` (2 P0, 3 P1, 3 P2) -> all addressed.
- Dual A-Gate Round 2 (`2026-12-14`, 2x `antigravity / gemini-4-neon`):
  - Reviewer #1 (Security & Identity): `APPROVE` (0 P0/P1; both optional P2 notes also implemented: `LiveProbeOutcome::AccessDenied` vs `Unavailable`, and `applicationframehost.exe` blocked across `executable`/`launch_path`/live image).
  - Reviewer #2 (Integration & Cross-OS Regression): `APPROVE` (0 P0/P1).
- RED proof (before fix, `2026-12-14`):
  - `cargo test -p goat2-host-cua --lib -- windows_launch_path_without_bundle_id_yields_stable_identity_for_holders ephemeral_pid_keys_never_persist_as_always_allow` -> `FAILED. 0 passed; 2 failed` (confirmed `bundle_of` returned `None` for Windows `launch_path` with `bundle_id: null` and `AppApprovals` persisted `"pid 27016"` in `AlwaysAllow` snapshot).
- GREEN & Phase C checks (`2026-12-14`, after implementation):
  - `cargo test -p goat2-host-cua --lib -- cua::windows_identity:: cua::approvals:: cua::desktop::host:: cua::desktop::windows:: cua::pid_ownership:: cua::manifest:: cua::uipi:: cua::desk_log:: cua::engine::tests::` -> `ok. 112 passed; 0 failed; 4 ignored` (includes live Windows `QueryFullProcessImageNameW`, `SystemProcessInspector`, `is_host_owned_pid`, and spawned `cmd.exe` ready-line/kill tests).
  - `cargo test -p goat2-host-cua` -> `717 passed; 3 failed; 8 ignored` (the 3 failures are pre-existing unrelated macOS-path-on-Windows tests in untouched `open_file.rs:636`, `open_file.rs:742`, and `launch.rs:888` checking `/tmp/disk.dmg` with `Path::is_absolute()`).
  - `cargo clippy -p goat2-host-cua --tests -- -D warnings` -> exit 0 (0 warnings).
  - File size cap: all 13 touched/new Rust files `< 1,000` lines (max `desk_log/log_reads.rs` = 958, `desktop/windows.rs` = 955).
  - `crates/goat2-host-core/src/` net prod lines = `0` (`<= 0`).
- Dual C-Gate Round 1 (`2026-12-14`, 2x `antigravity / gemini-4-neon`, commit `18855aea30`):
  - Reviewer #1 (Security & Win32 FFI): `REQUEST_CHANGES` (0 P0, 2 P1, 4 P3) -> fixed `ApplicationFrameHost.exe` waiver & bare-name rejection, made `uipi::is_handle_same_or_lower_privilege` `unsafe fn` with null/`INVALID_HANDLE_VALUE` + `uiAccess` guards, added `GetProcessTimes` exit-timestamp check, `QueryFullProcessImageNameW` `size == 0` guard before `GetLastError()`, and `manifest.rs` trailing-separator trimming.
  - Reviewer #2 (Integration, Cross-OS & Discipline): `REQUEST_CHANGES` (0 P0, 2 P1, 2 P2, 1 P3) -> deferred Windows pre-approval/admission in `bind.rs` until post-live-verification, rejected `ApplicationFrameHost` caller `bundleId`, suppressed `list_windows` filter whenever `app_bundle.is_none()` across all OSes (macOS fix), made `bind.rs` `pids` scan field-only (`row_matches_app_id_fields`) and `desktop/host.rs` `ListKey::Windows` lazy, and deduplicated `pid_ownership.rs` `SystemProcessInspector::inspect`.
- Fresh post-fix checks (`2026-12-14`):
  - `cargo test -p goat2-host-cua --lib -- cua::windows_identity:: cua::approvals:: cua::desktop::host:: cua::desktop::windows:: cua::pid_ownership:: cua::manifest:: cua::uipi:: cua::desk_log:: cua::engine::tests::` -> `ok. 112 passed; 0 failed; 4 ignored` (includes live Windows `QueryFullProcessImageNameW`, null/`INVALID_HANDLE_VALUE` sentinel test, and spawned `cmd.exe` ready-line/kill test).
  - `cargo clippy -p goat2-host-cua --tests -- -D warnings` -> exit 0 (0 warnings).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)` (exit 0).
  - File size cap: all 13 touched/new Rust files `< 1,000` lines.
  - `crates/goat2-host-core/src/` net prod lines = `0` (`<= 0`).
- NOT RUN: Dual C-Gate Round 2 (in progress), macOS/Linux host test runs (Windows host only).

## Open Gaps
1. Dual C-Gate Round 2 `APPROVE` verdicts from both independent `antigravity / gemini-4-neon` reviewers.
2. Push branch, open Ready PR (`Fixes #5974`, 0 `ci:*` labels, `merge=false`), link PR, report via `origin.report`.
