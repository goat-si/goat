# Windows goat2-pen pipe children, Pen default-relays handoff test, cua-driver goat.9 on Win11 (2026-12-09)

Lane `goat2_win-pen-child-leak-and-cua`, base `origin/goat2` `fa78adffd9`, on a Windows 11 x64 machine.

## The 20+ goat2-pen children: root cause

The installed Nightly host on this machine had 21 `goat2-pen.exe` children: one `up` (the supervised node) and 20
`pipe ... @goat2` processes. Every pipe held an established relay session, so none was an orphan. Grouped by the
first characters of their `--node` argument (no full command line printed), they were exactly two per online GOAT
host of the mesh (10 hosts in `goat2-pen ls`), and no peer ever had more than two during 5+ hours of uptime with
reconnects. The two are the per-peer links PenLinks keeps open by design: `/mesh/cards`
(`crates/goat2-host-mesh/src/pen_links/tasks.rs`) and `/mesh/live-heads` (`pen_links/live_heads.rs`). Short RPC
streams (an `origin.report` opened a pair) ended within seconds.

So the count was bounded, and the bug was Windows-only cost: `crates/goat2-host-mesh/src/pen_dial.rs` opened host
streams through the node's control socket (`service.dial`, PERF-P1-01, #4338) on Unix only. Windows always fell back to
one `goat2-pen pipe` process per stream. The PERF-P1-01 devlog says the Unix gate was written without a Windows
target ("checked by reading, no Windows target installed here"); the Go node serves `service.dial` on its Windows
AF_UNIX control socket, and goat2-mesh already bridges that socket (`crates/goat2-mesh/src/pen/control_windows.rs`,
owner-only DACL check).

Fix: `pen_dial`'s `service.dial` client now builds for Windows on goat2-mesh's `connect` (re-exported
`ControlStream`), split with `tokio::io::split`; Unix keeps its `UnixStream` path unchanged. The fallbacks stay the
same (no socket, old node, busy, `GOAT2_PEN_UDS_DIAL=0`, `GOAT2_PEN_RELAYS`), plus a socket file that admits more
than this user. `pen/protocol/CONTRACT.md` "Service dial" no longer lists Windows as a fallback.

The supervised `up` child itself does not leak: a new Windows test kills it from outside (crash), waits for the
restart, stops the supervisor and finds no process of either generation alive, including the fake's `ping` grandchild
and `conhost` (the `OwnedChild` job closes on drop).

## Tests (Windows 11, this machine)

- `crates/goat2-host-mesh/src/pen_dial_windows_tests.rs` (new): a stand-in node on an owner-only AF_UNIX socket; the
  host opens `@goat2` with no goat2-pen to fall back to. Red first on `fa78adffd9`'s pen_dial.rs: both tests fail with
  `Pipe(Spawn(NotFound))`; green with the fix (stream bytes, FIN frame on shutdown, socket end on drop).
- `crates/goat2-host-mesh/src/pen_dial_e2e_tests.rs` now also builds on Windows. Run by hand with a scratch copy of the
  installed Nightly `goat2-pen.exe` (`pen 0.1.0-nightly.20261209.1`): `a_real_node_carries_the_hosts_service_stream_with_no_pipe`
  passed (200 KB echoed each way, the node counted it, no pipe started); no scratch Pen process left afterwards.
- `crates/goat2-host/tests/pen_supervisor_default_relays.rs`: Windows variants with a fake `goat2-pen.cmd`.
  `the_windows_pen_node_starts_with_the_channels_default_relays` is red with the `GOAT2_PEN_DEFAULT_RELAYS` line removed
  (`"... |"` vs `"... | 1"`), green with it; `no_supervised_pen_process_outlives_a_crash_restart_and_stop` green.

## cua-driver goat.9 on Windows 11

- `scripts/fetch-cua-driver.sh` (Git Bash) fetched `cua-driver-rs-0.73.1-goat.9-windows-x86_64-binary.zip` and passed
  its SHA256SUMS, pinned sha256 and attestation checks.
- `cua-driver --version`: `cua-driver 0.73.1-goat.9`; `manifest`: `binary_version 0.73.1-goat.9`, `schema_version 1`,
  MCP "direct runtime on Windows/Linux"; `list-tools` lists the Windows tool set.
- A private `serve --socket \\.\pipe\cua-driver-smoke-win-pen` daemon (standard permission mode): `list_windows` found a
  scratch Notepad window; `get_window_state` read it (26 UIA elements, `elements_complete: true`, screenshot), marked
  `observation_complete: false` with `offscreen` because the window extended past the screen. Daemon stopped and
  Notepad closed afterwards.
- Windows-only gaps for follow-up (not fixed here): every CLI call prints a telemetry notice on stderr and telemetry
  is on by default; `call` needs a running daemon (`cua-driver serve`), so a bare `cua-driver call` on a fresh box
  fails with "daemon is not running on \\.\pipe\cua-driver".

## Other Windows notes

- `cargo fmt --all --check` fails on Windows before checking (`os error 206`, command line too long); ran
  `cargo fmt -p goat2-host-mesh -p goat2-mesh -p goat2-host --check` instead.
- Fixed on the way, both failing on `fa78adffd9` on Windows only: `code_join_tests.rs` had an unused import and fn
  outside `cfg(unix)` (clippy `-D warnings` failed), and `pen_node_tests.rs`
  `launchd_definition_is_repointed_at_the_bundled_file_and_reloaded` expected a JSON path with raw backslashes.
- `pnpm check:ratchets` needs `NODE_OPTIONS=--experimental-strip-types` on this machine's Node 22.14 (its child
  `node --test` runs otherwise fail on `.ts`); with it: pass.

## Verification (Windows 11, head of the branch)

- `cargo test --no-fail-fast -p goat2-host-service -p goat2-host-cua -p goat2-mesh -p goat2-host-mesh`
  (`RUST_TEST_THREADS=4`): 399 / 540 / 177 / 157 passed, 0 failed.
- `cargo test -p goat2-host --test pen_supervisor_default_relays`: 2 passed.
- Flake proof: the supervisor tests and `pen_dial::windows_tests` 50 runs each with 8 busy loops on 16 cores:
  0 failures, no `ping` left.
- `cargo check --workspace --all-targets`: ok. `cargo clippy -p goat2-host-service -p goat2-mesh -p goat2-host-mesh
  --all-targets -- -D warnings` and `cargo clippy -p goat2-host --test pen_supervisor_default_relays -- -D warnings`:
  ok. `node scripts/check-discipline.ts`: 0 findings.

## Review

Independent review (Codex `xai/grok-4.7`, xhigh) of `056d233844`: no P0/P1. A drop without FIN aborts the node's
session; the owner-only refusal comes before any byte and falls back to the pipe. GOAT 1 had no Windows service.dial
(`penPlatformGate.ts:70` @ `916b5ccc1b2` refuses Windows). Fixed in `b1f9df6013`: the stand-in node no longer counts a
read timeout as the end (it counts EOF or a reset: under load the bridge's close arrives as a reset), and a socket
others can reach gets no connection and the host falls back to the pipe (new test). `pen_dial::windows_tests` 100 runs
under 8 busy loops: 0 failures.

Follow-up (P2, not fixed here): on Windows `poll_flush`/`poll_shutdown` complete once bytes are in goat2-mesh's 64 KiB
bridge buffer, not on the AF_UNIX socket, so a drop while the node is not reading can lose up to one buffer of flushed
bytes and the FIN after SEND_GRACE (`crates/goat2-mesh/src/pen/control_windows.rs`). A dropped stream is an abort
either way, so this only matters for a half-close followed at once by a drop to a stalled node.

NOT RUN: Unix runs of the changed pen_dial and supervisor tests (no Unix machine in this lane; the Unix code path is
unchanged apart from type aliases). NOT RUN: a rebuilt, installed Nightly showing 0 pipe children live (this lane does
not replace the app it runs inside). NOT RUN: `python3 scripts/v1-lift.py --check` on Windows (the script builds v1
paths with `os.path.normpath`, so `git cat-file` gets backslash paths and fails; this diff touches no v1 file, the
Linux Repo Hygiene job runs it). NOT RUN: `cargo fmt --all --check` (see above).
