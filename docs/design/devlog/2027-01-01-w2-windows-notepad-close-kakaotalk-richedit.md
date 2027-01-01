# W2: Windows Notepad CloseButton Confirmation (#8257) & KakaoTalk RichEdit Guidance (#8258)

## Goal
1. **#8257**: Clicking an intentional close control on Windows 11 Notepad (`CloseButton` / `"Close Tab"` / `"Close Window"`, localized Korean equivalents, or `alt+f4` / `ctrl+w`) returns `confirmed` (with `observed:window_closed` and `observed:expected_dismissal`) when post-click `list_windows` proves the bound window closed cleanly, while keeping unexpected crashes on non-close controls and Save-prompt cancellations as `unknown_outcome`.
2. **#8258**: Root-cause why KakaoTalk for Windows (`KakaoTalk.exe`) `RichEdit Control` (`id=1006`) keeps `"메시지 입력"` placeholder state and a disabled Send (`전송`) button under background `type()`/`setValue()` (even inside `bringToFront()`), ship accurate GOAT-side runtime guidance in `app.note` and skills references, and hand off exact driver-level requirements to lane W4 without cutting a separate `cua-driver` release.

## Baseline & Audit Evidence
- Baseline commit: `6d2304fbcf` (`goat2`, 2027-01-01).
- Pinned driver source inspected (reported/inferred from `goat-si/goat-cu-src` @ `1eeacb274246043cd5fbb7657787ece16e0cdad7`, `cua-driver 0.87.0-goat.1`):
  - `rust/crates/platform-windows/src/tools/list_windows.rs` omits `enumeration_complete` and `authoritative_window_ids` (returns `windows`, `current_space_id: null`, `_legacy_windows`).
  - `rust/crates/platform-windows/src/tools/type_text.rs` and `set_value.rs` write via UIA `ValuePattern.SetValue` / `PostMessage WM_CHAR` without triggering foreground `WM_KEYDOWN`/`EN_CHANGE`, succeeding in background without returning `background_unavailable`.
- GOAT host findings (observed in code at `6d2304fbcf`):
  - `crates/goat2-host-cua/src/cua/desktop/expected_change.rs:43-90`: `DISMISS_LABELS` omitted `"Close Tab"` / `"탭 닫기"` / `"Close Window"` / `"창 닫기"`, did not check WinUI3/WPF `AutomationId` (`CloseButton`, `PART_CloseButton`, etc.), and `press_key` only checked macOS `cmd+w`/`cmd+q`.
  - `crates/goat2-host-cua/src/cua/desktop/window_closure.rs:45-84`: `authoritative_ids` required `enumeration_complete == true` and `authoritative_window_ids`, causing every Windows `list_windows` payload from `cua-driver 0.87.0-goat.1` to classify as `WindowClosure::Unproven`.
  - `crates/goat2-host-cua/src/cua/engine/input.rs:841`: `prove_expected_change` only ran on `ambiguous_error.is_some() || result.category == DispatchCategory::Partial`, missing non-error `effect: "unverifiable"` dismissals (UIA `Invoke` returning `S_OK`).
  - `crates/goat2-host-cua/src/cua/engine/expected_change.rs:14-73`: single immediate `list_windows` probe without a brief settle poll for async WinUI3 HWND teardown or early abort when a new Save dialog appears.
  - `crates/goat2-host-cua/src/cua/desktop/input_plan.rs:278-286,421-429`: plain `click`/`type`/`setValue`/`press` intentionally stay on `delivery_mode: "background"` inside `bringToFront()` unless pre-dispatch `background_unavailable` is returned.

## Decisions
- **Keep `window_intent.rs` untouched** (preserves exact v1 `golden.json` parity including `CTRL+Q` -> `null` and `click "close"` -> `null`); extend dismissal detection for WinUI3 labels, `AutomationId`, and exact `alt+f4`/`ctrl+w` chords in `crates/goat2-host-cua/src/cua/desktop/expected_change.rs`.
- **Fail-closed Windows closure fallback**: in `crates/goat2-host-cua/src/cua/desktop/window_closure.rs`, only accept unmarked Windows `list_windows` payloads when `cfg!(windows)` AND neither `enumeration_complete` nor `authoritative_window_ids` is present AND `truncated != true` AND `degraded_reason` is null/absent AND every entry has valid `window_id`/`pid`. Non-Windows platforms and any explicitly marked payload keep strict `enumeration_complete == true` + `authoritative_window_ids` semantics.
- **Bounded close settle + Save-dialog early abort**: `crates/goat2-host-cua/src/cua/engine/expected_change.rs` polls up to `[60, 120, 200]` ms (bounded by `ctx.deadline`) on `WindowClosure::Present`, aborting immediately if a new same-PID window (e.g. Save prompt) appears relative to `before_window_ids`; `crates/goat2-host-cua/src/cua/desktop/observe/run/windows.rs` refreshes `bound.bound_windows` from trusted `other_windows` listings so the pre-click window baseline stays current.
- **Driver coordination (W4)**: Do NOT cut a separate `cua-driver` release in W2. Ship GOAT-side #8257 fix (`Fixes #8257`) + #8258 runtime guidance (`Refs #8258`), and track driver-side RichEdit handling + Windows `list_windows` `enumeration_complete`/`authoritative_window_ids` parity in lane W4.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/windows-notepad-close-kakaotalk-richedit` | W2 | #8257 close confirmation + #8258 Windows KakaoTalk guidance | pending commit (2027-01-01) |

## Verification Proofs
- **Failing-first red proof** (observed before production edits):
  - `cargo test -p goat2-host-cua --lib only_dismissing_and_value_writing_inputs_expect_a_change` -> FAILED (`Close Tab`: `left: None, right: Some(Dismissal)`).
  - `cargo test -p goat2-host-cua --lib windows_notepad_close_button_confirms_only_when_window_closes_cleanly` -> FAILED (`AppError { code: "unknown_outcome" }`).
  - `cargo test -p goat2-screen-cell --test notes notes_return_app_and_browser_guidance_on_win32_windows_and_linux` -> FAILED (missing `1006` / RichEdit guidance).
- **Post-fix & post-format verification** (observed):
  - `cargo test -p goat2-host-cua --lib only_dismissing_and_value_writing_inputs_expect_a_change` -> 1 passed, 0 failed.
  - `cargo test -p goat2-host-cua --lib windows_listing_fallback_only_accepts_complete_unmarked_listings` -> 1 passed, 0 failed.
  - `cargo test -p goat2-host-cua --lib windows_notepad_close_button_confirms_only_when_window_closes_cleanly` -> 1 passed, 0 failed (all 4 modes: error+gone, S_OK unverifiable+delayed teardown, Save dialog early abort, non-close Apply crash stays `unknown_outcome` with 0 close polls).
  - `cargo test -p goat2-host-cua --lib desktop_ports_match_v1_golden` -> 1 passed, 0 failed.
  - `cargo test -p goat2-screen-cell --test notes` -> 3 passed, 0 failed.
  - `cargo test -p goat2-host-skills --lib computer_use_skill_claims_match_production_codebase_across_all_os_profiles` -> 1 passed, 0 failed.
  - `cargo clippy -p goat2-host-cua -p goat2-screen-cell -p goat2-host-skills --all-targets -- -D warnings` -> exit 0 (0 warnings).
  - `rustfmt --edition 2024 --check` on all 8 modified `.rs` files -> exit 0.
  - `node --experimental-strip-types scripts/check-discipline.ts` -> exit 0 (`discipline: 0 finding(s)`).
  - `PY_PYTHON=3.10 NODE_OPTIONS=--experimental-strip-types node scripts/check-ratchets.ts` -> exit 0 (`RATCHETS_EXIT=0`).
- `NOT RUN:` Live KakaoTalk interactive send test on Windows desktop (safety rule requires explicit coordinator slot scheduling and positive verification of "나와의 채팅"; #8258 GOAT-side changes are guidance/docs only, and driver-level RichEdit fix is routed to W4).
- `NOT RUN:` Full workspace `cargo test --workspace` (per lane scope; Stage 1 CI runs cross-platform Rust/TS checks on the PR head).

## Open Gaps
1. **P1 (tracked by lane W4, `cua-driver`)**: Full driver-level fix for #8258 in `goat-cu-src` (`platform-windows/src/tools/type_text.rs`, `set_value.rs`, `win32/edit.rs`) so `RichEdit` buffer-backed placeholders clear and notify `EN_CHANGE` / enable Send without requiring a manual foreground keystroke wake-up.
2. **P2 (tracked by lane W4, `cua-driver`)**: Emit `enumeration_complete: true` and `authoritative_window_ids` from `platform-windows/src/tools/list_windows.rs` for full wire parity with macOS/Linux (GOAT host now handles both current 0.87.0-goat.1 and future authoritative Windows payloads).
