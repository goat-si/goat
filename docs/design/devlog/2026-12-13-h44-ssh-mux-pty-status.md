# Part 8-03 §3.3: shared SSH mux, PTY handoff, port scan, status/resume

## Goal

H-44 shared SSH ControlMaster lifecycle, PtyFdHandoff, a bounded remote port scan, and native `terminal_status` / `terminal_resume` frames. Keep the H-45 typing lease and OSC 7501 from #5848. Do not add production lines under `crates/goat2-host-core/src/` and do not touch `apps/mobile/`.

## Decisions

- The mux registry lives in `crates/goat2-mesh` (layer 0). `crates/goat2-host-terminal` depends on it and is the process side (`spawn_master`). Host preparation stays on its own non-shared ssh (`ControlMaster=no` in `goat2-host-service`).
- Sockets sit in one private directory (0700 / owner-only ACL). A socket that is not private, or is a symlink, is not removed. At most 32 sockets. Control paths must fit OpenSSH's temporary suffix inside a 104-byte `sun_path`. Targets that are not a single token are refused, and the master argv is a fixed list, never a shell.
- Port scan connects to an `IpAddr` only, at most 32 ports, and matches a fixed banner prefix. Cancel is a stored flag, so it is visible before the scan is polled.
- `PtyFdHandoff` accepts one terminal descriptor, sets close-on-exec, and closes it on cancel or drop if it was not taken.
- `HostFrame::TerminalStatus` and `HostFrame::TerminalResume` are additive. The lease and OSC 7501 match arms are unchanged.

## Verification

- `cargo fmt -p goat2-mesh -p goat2-host-terminal -p goat2-host-ports -p goat2-contracts -p goat2-host-ws -- --check` exit 0.
- `cargo clippy -p goat2-mesh -p goat2-host-terminal -p goat2-contracts --all-targets -- -D warnings` exit 0.
- `cargo clippy -p goat2-host-ports -p goat2-host-ws --all-targets -- -D warnings` exit 0.
- `cargo test -p goat2-mesh --lib ssh_mux` 7 passed.
- `cargo test -p goat2-mesh --lib port_scan` 4 passed.
- `cargo test -p goat2-host-terminal --lib pty_handoff` 2 passed.
- `cargo test -p goat2-host-terminal --lib ssh_master` 2 passed.
- `cargo test -p goat2-contracts --test terminal_status_resume` 1 passed.
- `cargo test -p goat2-contracts --test generated generated_artifacts_are_current` passed after `GOAT2_CONTRACTS_BLESS=1`.
- `cargo test -p goat2-host-ports --lib` compiled the terminal websocket output (the status/resume frames typecheck). Filter `terminal::ws::output` ran 0 tests because those tests live in another module.
- `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- `git diff --stat -- crates/goat2-host-core apps/mobile` empty.
- Builds used `SDKROOT=MacOSX26.5.sdk` because this machine's default MacOSX27 SDK fails to link (`arm64e.x1` unknown to ld).
- NOT RUN: `pnpm run check:ratchets`. After the targeted Rust build, `df` showed 32 GB free. `scripts/disk-preflight.sh` refuses below 40 GB, and the ratchet script needs `node_modules` (`typescript`), which is not installed in this worktree.
- NOT RUN: a separate red commit. The new tests were added with the implementation and passed on the first green run.
- NOT RUN: workspace `cargo test` and Fast CI at the time of this note (Fast CI is the PR gate).
