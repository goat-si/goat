# Board W0 wiring: the host opens its thread boards

## Goal
The host opens the Wave 1 board engine once, over its threads folder, and exposes it as
`Host::board()`, so the Wave 2 lanes (MCP and membership, actor wake, bot-to-bot board, fleet hub)
can each build on it in their own files without touching how the host opens and without adding a
dependency, an `Inner` field or an `Inner` lock to `goat2-host-core`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `fbaff1a222` (board core #6077 and host-core headroom #6071 merged).
- Observed (reading code at the baseline): `FileBoardStore::open` touches nothing; a board folder
  `threads/<owner>/board/` appears only on `create_board` (`crates/goat2-board/src/store/file.rs`).
- Observed: the engine's `AttachmentAdmission::admitted` receives only the handle, with no board or
  owner, so a host verifier behind it could not keep one thread's post away from another thread's files.
- Observed: the effective wake policy is stored per board in the journal header and snapshot
  (`records.rs` `Snapshot.wake`, `handle.rs` `wake_policy()`), set once at `create_board`; the engine
  exposes no getter or setter for it, and `BoardSummary` does not carry it.

## Decisions
- The facade lives in `crates/goat2-host-ports/src/board/` (`runtime.rs`, `effects.rs`,
  `admission.rs`); host-core only holds it on `McpState` and opens it in `host_open.rs`.
- `StoreBoardService` now takes a `BoardAttachments` (`for_board(&BoardId)` returns the admission
  for one post), so admission is scoped to the board owner's thread. `NoAttachments` implements it.
- `ThreadBlobAttachments` admits only `<threads root>/<owner>/blobs/att_*` regular files: owner and
  blobs folders must be real folders, the file is checked with `symlink_metadata` and opened with
  `O_NOFOLLOW | O_NONBLOCK` (reparse point flag on Windows), a file over 8 MiB is reported unscanned
  (refused), and a file whose text the secret ruleset recognises is refused.
- `BoardEffectHub` is the service's only `BoardEffects`; listeners register and unregister at any
  time, run outside the hub's lock, and one panicking listener does not stop the others. Work a
  listener misses stays in the store's pending deliveries and wakes.
- The `goat2_board` types Wave 2 needs are re-exported from `goat2_host_ports::board`.
- Wake policy: `HostBoardRuntime::create_board(owner, partition, wake)` records the run's policy
  when the board is first created. Reading or changing it later needs an engine call (Open Gaps).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_board_w2_wiring` | W0-Wiring lane | host-ports board facade + host-core wiring | see PR (2026-12-15) |

## Verification Proofs
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ports --lib board::` -> 11 passed, 0 failed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib -- board serving_one_thousand_cold_cards_opens_no_thread_logs`
  -> 5 passed, 0 failed (includes `host_boards_open_lazily_and_persist_across_reopen`).
- `cargo clippy -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings` -> exit 0.
- `cargo fmt --check` -> exit 0. `check-layers` -> ok, 0 violations.
- `pnpm check:ratchets` -> exit 0: host-core-inner-fields 50/50, host-core-inner-locks 19/20,
  host-core-internal-deps 34/34, prompt-budget 15124/15129, host-core-src-lines 91166/91495.
- NOT RUN: Windows build of the `FILE_FLAG_OPEN_REPARSE_POINT` branch (CI `ci:rust-full` on Linux only).

## Open Gaps
1. Wake policy query and change: the engine has no `wake_policy(&BoardId)` or setter. The actor-wake
   lane adds them in `goat2-board` if it needs to change a board's policy after creation.
2. Upload handles: composer uploads store blobs as `blobs/<id>.<ext>` under ids that are not
   `att_*`. The MCP lane decides how an upload becomes a board handle (e.g. a `blobs/att_<id>` copy).
3. Clean shutdown does not call `HostBoardRuntime::flush` yet (the journal is durable; only the
   snapshot is rebuilt on open). The lane that owns host shutdown adds it.
4. No listener is registered yet: the actor-wake and live-delta lanes register theirs on
   `host.board().effects()`.
