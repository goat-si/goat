# Memory retention and SQLite journal limits

The `perf/fix-memory-wal-leak-sweep` branch started at `f4bd9ea6d89c54b419e068854b5301c0cda58c1c`.
Comparing changed paths with the commits unique to Train 14 at `151ee9f0abe63844555f24d6629a83be0f825520` showed no overlap.

## Observed failures and decisions

- At the base, the performance guards counted nine missing SQLite settings and four BLOB casts. New artifact KV files reported auto-vacuum mode 0. At `ad9d1eb18d`, `crates/goat2-host-store/src/artifacts/sqlite.rs:113` configures empty files before applying the journal. The new limits govern retained space after WAL reset. Long-lived readers can still hold a larger WAL. No new full vacuum or schema migration runs on open.
- Missing receipts and clears accumulated thread IDs outside the resident-thread limit. At `7856a661d7`, `crates/goat2-host-memory/src/memory/receipts.rs:100` bounds misses separately so a scan cannot displace active turns. A failed disk removal now reaches the caller at `crates/goat2-host-memory/src/memory/service/thread_purge.rs:44`. A directory in place of a receipt previously let the purge report success.
- At the same commit, `crates/goat2-host-memory/src/memory/service/background.rs:367` gives the service ownership of recurring workers. A regression test observed notification handles surviving the last service reference before this change. Reading the dream scheduler and adaptive GC showed delayed ticks and a bounded idle interval. No change to the schedule was needed.
- At `15f8c7a8ea`, the project-key fixture checks distinct path bytes directly when macOS refuses its non-UTF-8 directory with EILSEQ. Filesystems accepting the names still exercise the two symlinks.
- At `5e15a4f20f`, `crates/goat2-host-memory/src/memory/receipts/persist.rs:232` restores merged IDs before deriving references from entries. A review-driven regression reproduced a different ID list after reload at the 64-ID cap. It passed after the ordering fix, as did the worker lifetime, purge failure, missing-thread and inflated-receipt checks.

## Verification

Independent read-only review of `5e15a4f20f` found no P0 or P1. Compared with GOAT 1 at `bd37d35b33:apps/server/src/persistence/Sqlite.ts:82-90` and `916b5ccc1b2:apps/server/src/memory/TurnMemoryReceipts.ts:52-56,158-166`. The Rust stores retain their own connection settings and receipt format.

On that code, `cargo fmt --all -- --check`, locked Clippy with all targets and warnings denied for the seven affected crates, `node scripts/check-perf-guards.ts`, `pnpm check:ratchets`, `pnpm check:parity` and `node scripts/check-discipline.ts origin/goat2 HEAD` passed. Both SQLite counts reached zero. The two TypeScript checks for hot map subscriptions and loop concatenation also reported zero.

Six temporary Rust integration probes passed against the production connection setup for offline trust, site notes, auto-resume, scheduled tasks, MCP keys and artifacts. Each opened fresh and legacy files twice, verified the connection limit and auto-vacuum policy, preserved a Unicode sentinel in the legacy case and measured a ten-byte string containing an embedded NUL. The probes were removed. Permanent tests cover a fresh KV database and the MCP connection.

An initial macOS run failed on SQLite's refusal to follow a temporary directory symlink. Resolving the path then exceeded the Unix socket path limit in a phone fixture. Both checks worked with the short physical temporary directory. See the PR verification record for the complete seven-crate run.
