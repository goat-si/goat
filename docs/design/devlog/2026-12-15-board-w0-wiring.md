# Board W0 wiring: the host opens its thread boards

## Goal
The host opens the Wave 1 board engine once, over its threads folder, and exposes it as
`Host::board()`, so the Wave 2 lanes (MCP and membership, actor wake, bot-to-bot board, fleet hub)
can each build on it in their own files without touching how the host opens and without adding a
dependency, an `Inner` field or an `Inner` lock to `goat2-host-core`.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `fbaff1a222` (board core #6077 and host-core headroom #6071 merged);
  `09aa59ea84` merged into the branch before the PR.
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
- `ThreadBlobAttachments` resolves a handle through the owner thread's upload record
  (`AttachmentBlobIndex`, implemented by `AttachmentUploads::stored_upload`), which names the stored
  file `blobs/<id><ext>`, so composer uploads (ids `att_*`) ride on posts as they are. The file is
  opened by walking held folders from the threads root without following links
  (`goat2_host_assets::files::anchored`). Windows has no such walk, so it admits no attachment
  (fails closed). A file over 8 MiB is reported unscanned (refused), and a file whose text the
  secret ruleset recognises is refused.
- A post's uploads are kept from the upload sweep the way a thread's own inputs keep theirs:
  `BoardAttachments::hold_for_post` marks them sent (`AttachmentUploads::resolve_for_send` with a
  per-post key) before the post is written; a refused post gives the marks back (`undo_sent`), an
  I/O failure keeps them (the event may be written), and a crash between the two keeps them.
- `BoardEffectHub` is the service's only `BoardEffects`; listeners register and unregister at any
  time, run outside the hub's lock, and one panicking listener does not stop the others. Delivery is
  best effort and documented as such: no replay for late or panicking listeners, and concurrent
  commits on one board may arrive in either order; consumers order by `seq` and reconcile from the
  store's pending deliveries and wakes or by re-reading after their last `seq`.

## Review
- Round 1 (gpt-6.1-terra high, on `374daed9b6`): FAIL. P1 directory checks did not protect the open
  from a folder swapped for a link; P1 real uploads (`blobs/<id><ext>`) were not found. Both fixed in
  `d486c22968` (anchored open; resolution through the upload record) with a swap regression test that
  fails against a plain path open, and a host test that posts a real upload. P2 effect order and P2
  recovery wording: the hub's contract now states best effort, order by `seq` and reconciliation.
- Round 2 (same reviewer, on `2bb9320e2c`): FAIL. P1 Windows still checked parents by name; P1 a
  posted upload was never marked kept, so the 24 h sweep could delete a blob a board event names;
  P3 listener comment and panic log overstated recovery. Fixed: Windows fails closed; posts hold their
  uploads (above), proved by a host test that sweeps 25 h later and restarts, which FAILED with the
  hold disabled; comment and log aligned. No third round (two-round limit); left for the PR checks.
- The `goat2_board` types Wave 2 needs are re-exported from `goat2_host_ports::board`.
- Wake policy: `HostBoardRuntime::create_board(owner, partition, wake)` records the run's policy
  when the board is first created. Reading or changing it later needs an engine call (Open Gaps).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_board_w2_wiring` | W0-Wiring lane | host-ports board facade + host-core wiring | see PR (2026-12-15) |

## Verification Proofs
On the branch after merging `09aa59ea84`:
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-ports --lib board::` -> 11 passed, 0 failed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib -- board serving_one_thousand_cold_cards_opens_no_thread_logs`
  -> 6 passed, 0 failed (`host_boards_open_lazily_and_persist_across_reopen`,
  `posted_uploads_survive_the_sweep_and_a_restart` with real uploads).
- Sweep test with `hold_for_post` temporarily returning no hold -> FAILED as expected.
- Swap test against a plain `File::open` of the path (temporary mutation) -> FAILED as expected.
- `cargo clippy -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings`, `cargo fmt --check`,
  `check-layers`, `check-discipline` and `pnpm check:ratchets` -> exit 0. Ratchets: host-core Inner
  fields 50/50 and locks 19/20 (+0), internal deps 34/34 (+0), prompt budget +0; host-core production
  lines +18 by the ratchet's counter (`host_mcp.rs` +12, `host_open.rs` +6).
- NOT RUN: a Windows build (no Windows target on this machine); the Windows `open_blob` only refuses.

## Open Gaps
1. Wake policy query and change: the engine has no `wake_policy(&BoardId)` or setter. The actor-wake
   lane adds them in `goat2-board` if it needs to change a board's policy after creation.
2. Attachments are admitted from the board owner's uploads only. A member thread posting its own
   file to the owner's board needs a hand-off into the owner's uploads (the MCP lane decides how).
3. Clean shutdown does not call `HostBoardRuntime::flush` yet (the journal is durable; only the
   snapshot is rebuilt on open). The lane that owns host shutdown adds it.
4. No listener is registered yet: the actor-wake and live-delta lanes register theirs on
   `host.board().effects()`.
5. Windows admits no board attachment until a handle-relative, reparse-safe walk exists there.
