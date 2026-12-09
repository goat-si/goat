# herdr-core (`hc`) refuses every new terminal after an update replaced its file (#4756)

## Goal

After a GOAT 2 update, `terminal.open` must never stay stuck on
`no holder: holder build <id> ... is not current for core build <id> ... (draining=false)`.

## Baseline & Audit Evidence

- Baseline `origin/goat2` `3f0af70281`.
- Reported (#4756): on every fleet machine a core started by an earlier Nightly kept running after the
  host updated to `20261209.1`, and every terminal open failed with the message above until the core was killed by hand.
- herdr-core v0.1.22 source (Apache-2.0, herdrdev/herdr-core `v0.1.22`): `client::build_id` is taken once at startup:
  the ELF build id on Linux, else `platform::file_identity` of the executable path (`dev:ino:mtime:size` on Unix,
  `creation:last_write:size` on Windows). The core spawns each holder from its remembered path
  (`client::spawn_detached`), and `runtime/holders.rs` `take_over` refuses a holder whose build differs with exactly
  this message (hint: "run hc server restart on this machine, then retry").
  A core whose file was replaced (a `current` symlink swap, a rename over the data dir's stable copy, an extracted
  `hc.exe`) therefore refuses every new holder: macOS and Windows always, Linux only when the bytes differ.
- Observed (lidge, Linux x86_64, isolated `HC_SOCKET`/`XDG_*` session, hc 0.1.22 with `.note.gnu.build-id` removed so
  Linux uses the file identity as macOS does): core started from `bin/hc`; `bin/hc` replaced by rename; `hc run --bg`
  -> exit 5, `no holder: holder build 66306:54418145:1796806212:8279176 / login None is not current for core build
  66306:54418136:1796806211:8279176 / login None (draining=false)`. `hc server restart` from the new file -> opens work.
- Observed (same setup, a live `cat` terminal t1 before the swap): `hc server restart` keeps t1 live in the old holder
  (`holders[0].current=false, terminals=1`), `hc send t1` still reaches it, and the next open gets a new current holder.
  So `server restart` is herdr-core's own handoff: it never ends a running program.
- All nine Nightlies installed on lidge ship byte-identical `hc` (one sha256), so the Linux ELF build id hides the
  bug there; the macOS reports carry the `dev:ino:mtime:size` identity.
- Inferred from code: `crates/goat2-host-terminal/src/terminal/service.rs` `adopt_core` (#4477) restarts an idle core
  only when its *version* is older; here both are 0.1.22, so nothing restarts it, and `open_with` returns the
  core's error as it is.

## Plan

C3 (terminal core lifecycle, one crate: `crates/goat2-host-terminal`). No contract, store or UI change.
Revised after plan audit round 1 (Codex terra xhigh: FAIL, three P1s, two P2s; answers inline).

1. Reactive (every OS). `open_with` is the only `terminal.run` call site. hc's refusal
   (`HcError::Rpc` whose message contains `is not current for core build`) is definitive: the core refuses before it
   creates a record (observed: `live 0, finished 0` after the refused run), so running again cannot duplicate a
   terminal. No other error is retried (a `Closed` or timed-out run may have taken effect).
   - Single flight (audit P1-1): recovery takes the connection lock. When the cached connection is no longer the one
     the refused run used (another caller already restarted or reconnected), it only runs again on the current one.
     Otherwise it runs `hc server restart` from `program_to_start` (the data dir's stable copy on macOS), connects,
     sets the connection up as `connect_client` does (diagnostics, `events.subscribe`, label watcher) and caches it;
     `server.stop` is never used. Other users of the old connection see `Closed` exactly as on any core restart or
     lost connection today: attached views reattach (`watch_labels`/subscribe paths), close and reap report their
     usual core error. Each open runs at most twice.
   - Bound (audit P1-3): at most one mismatch restart per 30 s per host (time of the last one, under the connection
     lock). A refusal inside that window, with no newer connection to retry on, returns the core's error with its
     hint; a later replacement (the next update) or a transient restart failure is retried after the window.
   - TUI opens (audit P1-2): `open_tui` keeps its fence marker for the whole call and binds a new relay for each
     attempt, so the relay's 15 s handshake never runs across a restart; the first attempt's relay is dropped with its
     refused run (the launcher was never started).
2. Proactive (audit P2-1: no file timestamps). At the first contact by a caller that may start a core
   (`adopt_core`, once per host start, sharing `older_core_restart_tried`), a core that started before this host
   process (`server.status.uptime_ms` > this service's age), has no current holder (`server.status.holder` null:
   the next open must spawn one from the core's file, the only moment the mismatch can bite), counts zero running
   terminals, and is not newer than this host's `hc` is restarted onto this host's `hc`. Missing or malformed fields
   keep it. A core that still has a current holder keeps serving opens through that holder and is left alone; when
   that holder is gone later, step 1 handles the refusal. The never-start paths mark their connection pending whenever
   this check has not run (today only when the version is older).
3. Update paths (audit P2-2). The fix lives in the host, so it acts whenever a host built from this change runs:
   after `install-goat2-server.sh`/`.ps1` restarts the service, after `goat2-host update` switches `current` and the
   service restarts, after the desktop app relaunches. Staged installs (`--no-start`, a pending update) change nothing
   until that host starts. The installer scripts and `crates/goat2-host-service/src/update` are not changed: they would
   repeat hc's endpoint resolution (`HC_SOCKET`, config `socket`, `XDG_RUNTIME_DIR`), the macOS stable-copy choice
   (TCC) and the idle count in sh and PowerShell, and a core they restart from `current/hc` would be the next
   update's stale core again.
4. Tests (red first), `crates/goat2-host-terminal/src/terminal/tests.rs`, fake core answering `terminal.run` with
   hc 0.1.22's refusal until the fake `hc server restart` ran:
   - refusal -> one `server restart`, the open succeeds; also with someone's live terminal (nothing killed);
   - a restart that does not help -> the core's error, one restart; a second open inside the window does not restart;
   - two concurrent opens refused -> one restart, both succeed;
   - a TUI open refused -> one restart, the TUI launches through a fresh relay;
   - proactive: old idle holder-less core -> restarted at first contact (also via close first); a current holder,
     a running terminal, a newer version, a core younger than the host, or a status without `uptime_ms` -> kept;
   - real hc (ignored, Linux, `GOAT2_HC_SMOKE_BIN` + `objcopy`): the lidge reproduction through `TerminalService::open`.
5. Gates: `cargo fmt --check`, `cargo clippy -p goat2-host-terminal --all-targets -- -D warnings`,
   `cargo test -p goat2-host-terminal`, the real-hc ignored tests on lidge, `pnpm check:ratchets`,
   `node scripts/check-discipline.ts origin/goat2 HEAD`; Terra xhigh C-gate review.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_hc_holder_build_mismatch` | lane FIX-HC-HOLDER-BUILD (#4756) | `crates/goat2-host-terminal`, this entry | see PR |

## Verification Proofs

- Plan audit (Codex terra xhigh): round 1 FAIL (P1: concurrent restarts, TUI relay deadline across a restart,
  permanent one-shot flag; P2: timestamp heuristic, installer claim), round 2 PASS-WITH-FIXES with no new P1. Its P2s are
  in the plan above: the #4477 older-version rule is unchanged and runs on its own, a refused open restarts whatever
  the core's version, and the tests cover a later retry after the window.
- Red first: with `service.rs`/`client.rs` at the baseline (fake core switch kept, the window setter calls removed)
  all six new tests fail: `an_open_refused_for_a_replaced_hc_restarts_the_core_and_runs_again`,
  `a_refused_holder_restarts_the_core_at_most_once_per_window`, `concurrent_refused_opens_restart_the_core_once`,
  `a_refused_tui_open_launches_after_the_restart`,
  `an_idle_core_from_before_this_host_without_a_holder_moves_to_this_hosts_hc` and the real-hc
  `real_hc_replaced_file_open_restarts_the_core_and_opens`.
- `cargo test -p goat2-host-terminal` -> 71 passed, 3 ignored (real hc), before the C-gate fixes. `cargo test -p goat2-host-core --lib terminal::`
  -> 18 passed, 1 ignored.
- `GOAT2_HC_SMOKE_BIN=<hc 0.1.22> cargo test -p goat2-host-terminal --lib terminal::tests::real_hc -- --ignored
  --skip real_hc_older` -> 2 passed, five runs in a row (Linux x86_64); no isolated core left running afterwards.
- `cargo clippy -p goat2-host-terminal --all-targets -- -D warnings` clean; `cargo fmt --all` no change;
  `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- C-gate review round 1 (Codex terra xhigh) on `abf59546ae`: PASS-WITH-FIXES, no P0/P1. Fixed forward: a cancelled
  recovery leaves the restart window as it was (`a_cancelled_recovery_leaves_the_restart_window_open`, which fails with
  the guard disabled), and the concurrent-open test asserts that both runs were refused before the one restart.
- Load proof (lidge, a busy loop on each of 16 cores, `RUST_TEST_THREADS=4`): the six new fake-core tests, 50 runs ->
  50 passed.
- After the fixes: `cargo test -p goat2-host-terminal` -> 72 passed, 3 ignored; clippy `-D warnings` and fmt clean;
  the real-hc tests pass again.
- NOT RUN: `real_hc_older_core_moves_to_this_hosts_hc_once_no_terminal_runs` (no hc 0.1.21 binary on this machine).

## Open Gaps

- NOT RUN: macOS and Windows real-hc runs, and a Windows compile (no Windows target on this machine; the PR's
  Windows cross-check covers the compile). The Linux run with the build id removed stands in for the file-identity path
  both use.
- Another caller's `terminal.run` in flight on the old connection when a restart lands gets `Closed` and is not retried
  (it may have taken effect), as on any lost core connection today.
- An open dropped while it waits for `hc server restart` kills that `hc` client (`kill_on_drop`); the next caller
  connects or starts a core as usual.
