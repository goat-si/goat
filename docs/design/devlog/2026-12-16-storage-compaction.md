# Lossless local storage compaction

## Goal
An idle GOAT 2 data folder takes a fraction of its disk space and file count with every read, resume
and Auto Hub capture returning exactly what it returned before: sealed history for idle threads,
packed tool-output blobs, FTS5 index maintenance, wired to a background pass, `goat2 doctor --storage`
and Settings > Storage.

## Baseline & Audit Evidence
Baseline `origin/goat2` de5ec10b87 (2026-12-16).

- Reported (research thread, 2-week dataset): 3.4 GiB; `blobs/` 75% in 264k files, 56% of them
  <= 4 KiB; `goat.jsonl` 644 MiB; `search.sqlite` 286 MiB (FTS5 trigram 66%).
- Inferred from code: `crates/goat2-thread-store/src/blob/io.rs` (de5ec10b87) writes one synced
  `.txt` per tool output or patch; `segment.rs` compaction fires only past `compact_bytes` (64 MiB).
- Inferred from code: attachments share `blobs/` and are opened by path outside the store
  (`crates/goat2-host-engines/src/engine/codex.rs` attachment_path,
  `crates/goat2-host-ports/src/board/admission.rs`), so only `item.completed` blobs may be packed.

## Decisions
- Pack only blobs that an `item.completed` line names as its `blob` and that no other reference
  (attachment, upload, anything with a `blobs/` path) names; everything else stays a loose file.
- Pack format `blobs/.pack-v1.gpk`: ~256 KiB zstd L3 chunks with checksums, a zstd JSON index and a
  footer; every offset checked before use, a chunk decompressed whole and verified before a blob is
  cut from it (fail closed). The dot name is refused by `valid_blob_name`, so no `BlobRef` reaches
  the pack itself. `read_blob` prefers the loose file and falls back to the pack only on NotFound.
- Write order: partial (create_new) -> read back and compare every blob -> fsync -> rename -> dir
  fsync -> reopen and compare -> unlink loose files -> dir fsync. A damaged pack is never rewritten.
- Cold log seal reuses `Store::compact` with a cut at the newest complete checkpoint whose fold has
  no active run; existing segment recovery finishes an interrupted swap.
- Cold = no active run or in-flight input and card unchanged for 7 days (1 day when archived).
- Inlining small outputs into log lines was not done: it changes the `outputOmitted`/blob wire
  contract every client reads, and the pack removes the small-file cost for idle threads.
- Search: no cap on indexed text (it would drop hits); explicit compaction runs one FTS5
  `optimize` per table under a deadline. An incremental negative-merge optimize grew a real 39 MB
  index and was replaced.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| lane worktree branch | storage lane | thread-store cold storage | 375678fd46 (2026-12-16) |
| lane worktree branch | search worker + lane fix | FTS5 maintenance | 322d8fd92a, ec2c7f79dc (2026-12-16) |
| lane worktree branch | wiring worker | host pass, doctor, Settings, scan ceiling | f5c89edf1c..a1625bae36 (2026-12-16) |
| lane worktree branch | storage lane | search after a full pass, Auto Hub test, review fixes | 121f3a1e23..5018f14911 (2026-12-16) |

## Verification Proofs
- `cargo test -p goat2-thread-store` on ec2c7f79dc -> 445 passed, 0 failed.
- `cargo test -p goat2-thread-store --test cold_storage` -> 8 passed; with the pack fallback disabled
  (mutation) 7 of 8 fail.
- `cargo test -p goat2-host-search` on ec2c7f79dc -> 116 passed, 0 failed, 1 ignored.
- Scratch copy of 106 real threads (temporary example binary, not committed): 78 MiB -> 17.4 MiB on
  disk, 8,325 -> 523 files, 73 logs sealed, 7,978 blobs packed, 106/106 threads byte-identical
  (raw lines, every blob, fold) before/after and after reopen; slowest thread 77 ms.
- Consistent backup of a real 39 MB `search.sqlite`: compaction 39.51 MB -> 38.97 MB in 0.49 s.
- Auto Hub: `cargo test -p goat2-host-bot auto_hub::archive` -> 19 passed; the two-move test now
  compacts the session first (answer blob packed, history sealed, attachment loose).
- On 11fdadb0ad: `cargo test` of goat2-thread-store, -host-search, -host-store, -host-ports, -host-ws,
  -host-cli, -host-diagnostics, -host-bot, -host-core, goat2-contracts -> 225 suites, 3567 passed,
  0 failed. Clippy `--all-targets -D warnings` on those plus goat2-host, `cargo fmt --check`,
  `check-layers --manifests`, `check-discipline origin/goat2 HEAD` (0 findings), `pnpm check:ratchets`
  (host-core-src-lines 91492/91495) -> pass.
- On 5018f14911: thread-store, host-search, host-store, host-ports tests -> 60 suites, 1050 passed,
  0 failed; clippy and fmt clean; `git diff --check` against the merge base clean.
- Review (gpt-6.3-astra high): R1 4 P1 (soft-delete snapshot race, no idle recheck after the unlocked
  seal, offline doctor ran store recovery, non-durable Windows renames) fixed; R2 1 P1 (snapshot
  fallback on any gate error) fixed with a lock-only `with_thread_held`.
- NOT RUN: Windows and Linux runs; Electron app; full `cargo test -p goat2-host`; live 286 MiB index.

## Open Gaps
- P2 (fix forward): a build older than this one cannot read packed blobs after a downgrade (tool
  outputs and long messages show as missing until the newer build runs again). Next step: an unpack
  command or a release that ships the reader before the packer.
- The background pass packs at most 25 threads per 15 minutes; a large backlog is reached in about a
  day, or at once with Settings > Storage > Compact storage or `goat2 doctor --storage`.
- `goat2 doctor --storage` needs a running host; the search index is compacted only by a pass that
  reached every idle thread.
