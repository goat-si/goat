# Overnight clean 1: base clippy and test gates at 0 failures (2026-12-10)

Lane `Overnight-Clean-1`, branch `goat2_overnight-clean1-base-clippy-tests`, based on `origin/goat2` `c4a7d510bc`.
Goal: the overnight full CI starts from 0 pre-existing failures on Linux, macOS and Windows. Test and
fixture fixes only, plus one Windows-only `Drop` impl; no assertion was weakened.

## Failures and root causes (each red on the base first)

| Failure | Where it failed | Root cause | Fix |
|---|---|---|---|
| `d017_bring_to_front_foreground_lease_*`, `d017_unconfirmed_bring_to_front_*` | Linux, `stale_reference` on the first modifier click | Off macOS a raw `[x, y]` click must come from a screenshot whose window basis the driver proved (`crates/goat2-host-cua/src/cua/desktop/target_points.rs` `click_at_basis`); the tests clicked with no screenshot | The fake driver answers a capture with a 64x64 picture and its `window_basis`; off macOS each test takes one screenshot after binding. macOS path and assertions unchanged |
| `a_handoff_target_of_a_newer_kind_is_never_written` | Linux | #5054 made `phone` a known handoff kind, so the "newer kind" was accepted | Uses kind `watch` and asserts it parses as `HandoffTarget::Unknown` |
| `MobileBotLiveStatusFooter.test.tsx` | suite failed to load (`SyntaxError: Unexpected token 'typeof'`) | Since #5070 the footer's Active Work pill imports `MobileSlackLogo` (react-native-svg); only the pill's own test mocked it | Same `./MobileBotSvgChips` mock as `MobileBotActiveWorkPill.test.tsx` |
| `clippy -D warnings`, `crates/goat2-host/tests/remote_computer_use.rs` | macOS and Windows (dead code) | `OfflineOps` used only by a Linux-gated test | Gated `cfg(target_os = "linux")` |
| `clippy -D warnings`, `goat2-host-forge` `status.rs` `drop(copy)` | Windows (`drop_non_drop`), stopped the goat2-host build | The non-Unix `IndexCopy` is an empty enum with no drop glue | The fallback gets `impl Drop { match *self {} }`, like the Unix copy that releases its pin on drop |
| `screenshot_safety_blocker_during_capture_keeps_driver_cursor_hidden` | 3/50 under CPU load (devlog `2026-12-10-p6-p308-capture-stop-frame-and-demo-badge.md`) | The test closed its gate socket with the fake driver's `in` unread; closing a Unix socket with unread data resets the peer, so a fake that reached `recv()` late died and the engine saw transport loss (`downstream_failure`). Proven with temporary instrumentation: the envelope read "daemon closed connection without response" and the fake never logged after `recv()` | Read `in` before arming the stop, as `ax_privacy_tests.rs` already does |

`crates/goat2-host-core/src/core/commands/computer_use_install_tests.rs` was already gated for non-Linux by #5073; macOS clippy confirms it.

## Verification

- Linux (cc-02): `cargo clippy --locked -p goat2-host-cua -p goat2-thread-store -p goat2-host-core -p goat2-host --all-targets -- -D warnings` exit 0;
  `cargo test --locked -p goat2-host-cua -p goat2-thread-store --no-fail-fast` exit 0, 0 failed (cua lib 759 passed, 10 ignored);
  `cargo fmt --all -- --check` exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings;
  `cargo test --locked -p goat2-host --test remote_computer_use` 5 passed;
  mobile `vp test run --project unit --project react src/features/goat-bot/` 134 files, 1202 tests passed.
- macOS (lane Mac, rustc 1.95.0) at `b0e4883c75`: the same clippy command, 0 warnings, exit 0.
- Windows (rustc 1.95.0) at `5f1e8f793e`: `cargo clippy --locked --keep-going -p goat2-host-forge -p goat2-host-cua -p goat2-thread-store -p goat2-host-core -p goat2-host --all-targets -- -D warnings`, 0 warnings, exit 0.
- Load (4-core Linux VM, 4 busy loops, `RUST_TEST_THREADS=4`, one test process at a time): capture test 2/50 and 1/50 failing at the base, then 50/50 and 200/200 after the fix; both d017 tests 50/50.
- Review: Codex `gpt-6.1-terra` xhigh, round 1: 0 P0/P1, no actionable P2/P3.
- NOT RUN: `cargo test` on macOS and Windows for these crates (the d017 tests are `cfg(unix)`; the macOS path is unchanged); full `ci:full`.
