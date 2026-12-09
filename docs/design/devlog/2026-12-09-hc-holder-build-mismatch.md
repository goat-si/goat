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

1. Reactive (every OS). `open_with` is the only `terminal.run` call site (open, agent open, TUI open, restart all go
   through it). When `terminal.run` fails with an `HcError::Rpc` whose message contains
   `is not current for core build`, the host runs `hc server restart` from the hc it starts cores from
   (`program_to_start`: the data dir's stable copy on macOS), sets up the new connection as `connect_client` does
   (diagnostics, `events.subscribe`, label watcher), and runs the same `terminal.run` once more. The restart is done
   whatever runs in the core: the core cannot open anything in this state, and `server restart` keeps running programs
   (evidence above); `server.stop` is never used. Bounded: one restart per failing open, and at most one until a
   `terminal.run` succeeds again (`holder_mismatch_restart_tried`, cleared on success), so a restart that does not
   help leaves the original error (with hc's hint) instead of a restart loop.
2. Proactive (every update path). `adopt_core` (first contact by a caller that may start a core, once per host
   start, the flag `older_core_restart_tried` shared) also restarts the core when the hc this host runs was replaced
   after the core started: the change time of `config.hc_program` (symlinks followed; Unix `max(mtime, ctime)`,
   Windows `max(created, modified)`) is later than `now - server.status.uptime_ms` (2 s slack). Same guards as #4477:
   zero running terminals (else keep it; step 1 covers the next open), a version not newer than ours, a count that
   fails or a status without `uptime_ms` keeps the core. The never-start paths (close, reap) mark their connection
   pending whenever the check has not run yet (today only when the version is older).
   Every server update ends in a host start from the new version (`install-goat2-server.sh`/`.ps1` restart the
   service, `goat2-host update` restarts the host, the desktop app relaunches), so this runs at the first terminal
   use after each update, before any `terminal.run`. The installer scripts are left alone: they would have to repeat
   hc's endpoint resolution (`HC_SOCKET`, config `socket`, `XDG_RUNTIME_DIR`), the macOS stable-copy choice
   (TCC) and the idle count in sh and PowerShell, and a core they restart from `current/hc` would be the next update's
   stale core again.
3. Tests (red first), `crates/goat2-host-terminal/src/terminal/tests.rs` with a fake-core switch that answers
   `terminal.run` with the hc 0.1.22 mismatch error until the fake `hc server restart` ran:
   - mismatch -> one `server restart`, the open succeeds on the new connection;
   - mismatch with someone's live terminal -> still restarted, nothing killed;
   - a restart that does not help -> the open fails with the core's message, one restart only; a second open does
     not restart again;
   - proactive: idle core started before the hc file changed -> restarted at first contact; core started after it ->
     kept; busy -> kept; no `uptime_ms` -> kept;
   - real hc (ignored, Linux, `GOAT2_HC_SMOKE_BIN` + `objcopy`): the lidge reproduction above through
     `TerminalService::open`, with a person's live terminal surviving.
4. Gates: `cargo fmt --check`, `cargo clippy -p goat2-host-terminal --all-targets -- -D warnings`,
   `cargo test -p goat2-host-terminal`, the real-hc ignored tests on lidge, `pnpm check:ratchets`,
   `node scripts/check-discipline.ts origin/goat2 HEAD`; Terra xhigh C-gate review.

## Verification Proofs

(filled in as the work moves)

## Open Gaps

- NOT RUN (planned): macOS and Windows real-hc runs (no such host in this lane); the Linux run with the build id
  removed stands in for the file-identity path both use.
