# Windows workspace Clippy

## Goal

Make `cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets --locked -- -D warnings` exit 0 for the whole workspace, on top of the engine-crate fixes in [2026-12-08-windows-engine-clippy.md](./2026-12-08-windows-engine-clippy.md) (PR #4476), so the strict Windows cross-lint release gate can pass. No behavior change on Linux or macOS.

## Baseline

- Base `c04f588d4e` (`origin/goat2_fix_win_clippy_cleanup`, PR #4476 head). Toolchain: cargo-xwin 0.24.2 (the release workflow's pinned tarball), Rust 1.95, clang 18 and `llvm-ar` from LLVM 18.
- Without `-D warnings` and with `--keep-going` the first run reported one deny-by-default error, `clippy::never_loop` at `crates/goat2-host-assets/src/html_render/browser_install.rs:535`. That error stopped every crate depending on `goat2-host-assets`, so the list grew over three rounds: 157 diagnostics already on the base across 20 crates (largest: host-assets 30, host-forge 21, host-projects 23, host 21, host-core 20). Another 18 came from imports that the new gates left unused, and those were fixed in the same change.

## Decisions

- `browser_install.rs`: on non-Unix the symlink loop always returned on its first pass. It now rejects an archive with any symbolic link before the loop, and the Unix loop is unchanged. Windows still refuses such archives with the same message.
- `browser_capture.rs`: the CDP client (`Cdp` and its helpers and constants) is now `cfg(any(unix, test))`. Unix captures with it, and the in-memory pipe tests keep running on Windows. `Cdp::reset` (pool reuse) is Unix-only.
- `remote_update.rs`: `Slot::Leader` holds `Box<StagedArtifact>` because `PathBuf` is 8 bytes larger on Windows, which pushes the variant past `large_enum_variant`.
- Items whose only callers are already Unix-gated get `#[cfg(unix)]` or `#[cfg(all(test, unix))]`: imports, constants, test fakes and `cfg(test)` seams. Modules made only of Unix tests are gated whole (`git_actions/progress_tests.rs`).
- `let mut` bindings mutated only inside a `#[cfg(unix)]` block (`DirBuilder::mode`, Unix-only `push`) keep `#[cfg_attr(not(unix), allow(unused_mut))]`, the same form as #4476. Three narrow allows carry a comment: `ScriptOutcome` (`dead_code` on non-Unix, where the script runner always errors), the tracked-script destructuring in `projects/scripts.rs` (`unused_variables`) and `permissions_set_readonly_false` in `clone_fallback.rs`, which clears the Windows read-only attribute before a delete.
- Fields read only on Unix are Unix-only: `InternalData::{data, worktrees}` (Windows compares the folded copies) and `RealPenProcess::graceful_stop_timeout` (Windows has no graceful stop).
- `crates/goat2-host/src` stays at its line ratchet ceiling (14730) by merging one `cfg(test)` and `cfg(unix)` pair.

## Verification (head `a86956715a`)

- `cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets --locked -- -D warnings` exited 0 with no warnings.
- Linux `cargo clippy --workspace --all-targets --locked -- -D warnings` exited 0.
- `cargo fmt --check` exited 0, `pnpm run check:ratchets` exited 0 and `node scripts/check-discipline.ts` reported 0 findings.
- Linux `cargo test -p goat2-host-assets --lib`: 184 passed, 0 failed. `cargo test -p goat2-host-mesh --lib remote_update`: 16 passed, 0 failed.
- Independent review (Codex gpt-6.1-terra, xhigh, read-only) of \`c04f588d4e..a86956715a\`: no findings, PASS.

NOT RUN: Windows test execution (cross-lint only, no Windows runner on this machine); macOS Clippy (Unix gates used `cfg(unix)` and match the existing callers' gates).

