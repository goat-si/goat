# Board tests on non-Unix targets

The Windows cross-lint job 152653591326 in run 49575855672 reported five unused
import and dead code errors on `de5ec10b87c8`. The attachment tests already
required Unix, but their helpers and imports still compiled on Windows.

On `goat/5824c497` at `544b0c86da`, the imports and helpers use the same guard
as their callers. The two types used only by `upload` share that guard to avoid
leaving new unused imports. The non-Unix refusal test and the portable host
persistence test keep their dependencies and assertions.

- `crates/goat2-host-ports/src/board/runtime_tests.rs:8,290,501`
- `crates/goat2-host-core/src/core/host_board_tests.rs:9,21,95,126,180`

At the base, `apps/web/src/forge/V1ThreadPrRows.browser.test.tsx:39-45` already
waits for the row and polls the hint text for five seconds after hover. The
inspection found no missing wait, so the browser test is unchanged.

## Verification on 544b0c86da

- `rustc --print cfg --target x86_64-pc-windows-msvc` confirmed that the target
  omits `unix`. For a local lint check, temporarily replaced `cfg(unix)` with
  `cfg(any())` and removed the `cfg(not(unix))` attribute in just the two test
  files. Native two-crate Clippy with `--all-targets --keep-going -- -D warnings`
  reproduced all five errors on the base and passed with the guards. Both
  files were restored after each check.
- Native `cargo clippy --locked -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings`
  passed with the original target selection.
- `cargo fmt --all -- --check`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` and
  `git diff --check origin/goat2 HEAD` passed. The host-core production line
  count remained 91,489 against a ceiling of 91,495.
- Direct Clippy with `--target x86_64-pc-windows-msvc` stopped before the tests.
  The C dependencies could not find the Windows SDK and CRT headers.
- NOT RUN: cargo-xwin (unavailable) and browser tests (inspection only).
- `cargo test --locked -p goat2-host-ports --lib board::` passed all 12 selected
  tests. `cargo test --locked -p goat2-host-core --lib host_board_tests` passed
  both selected tests. Neither run had failures or ignored tests.

## Paired phone hello on fe29da5f89

The same CI run reported a stale capability list in the phone integration suite.
The harness opens a host that provides boards
(`crates/goat2-host-core/src/core/commands/ws_host.rs:846-848`). Its hello
advertises `board_ws/1` after live access and before optional compression
(`crates/goat2-host-ws/src/ws/phone.rs:1073-1081,1101-1108`).

- On `544b0c86da`, `cargo test --locked -p goat2-host --test phone_ws` failed
  only at `crates/goat2-host/tests/phone_ws.rs:387` with 21 passes. The actual
  array had the extra Board capability.
- With the expected entry added at line 378 in `fe29da5f89`, all 22 tests passed.
  The same hello test passed separately with `GOAT2_CLIENT_WS_ZSTD=0`.
  The assertion still compares the entire ordered array.
