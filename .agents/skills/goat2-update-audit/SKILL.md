---
name: goat2-update-audit
description: "Run a read-only 7-point GOAT 2 fleet health audit across local and remote macOS/Linux hosts before release cuts or right after an update rollout, then fan out FAIL/WARN findings into file-disjoint parallel $cxc-loop fix lanes."
metadata:
  short-description: "Post-update & pre-release 7-point GOAT 2 fleet audit and parallel fix-lane dispatch."
---

# GOAT 2 Fleet Update Audit Playbook

A reusable, strictly read-only coordinator playbook for auditing every active GOAT 2 host in seconds and turning findings into parallel, file-disjoint `$cxc-loop` fix lanes.

## 1. When to Run

- **Pre-release cut:** right before cutting a GOAT 2 Nightly or Stable release, to catch storage bloat, Pen FD regressions, stuck dreaming approvals, host stalls, or auto-update drift before shipping.
- **Post-update rollout:** immediately after a release rolls out across local (`mbp-hub`) and remote macOS/Linux hosts, to confirm clean restarts, zero rollback failures, zero panic/BUSY storms, and healthy memory/CPU baselines.

## 2. Non-Negotiable Safety Rules

1. **Strictly read-only:** `scripts/goat2-fleet-audit.ts` never writes to or vacuums `~/.goat2*`, never kills processes, and never prints tokens, secrets, environment variables, or raw process command lines.
2. **Respect fleet host exclusions:** Before fanning out, check `host.status` and your fleet/memory exclusion policy. Skip any host explicitly excluded from automated runs, offline/unreachable hosts, or daily-driver hosts marked off-limits for heavy work (never run load probes on excluded hosts).
3. **Never touch live state during audit:** Do not run `VACUUM`, delete crash dumps, restart daemons, or edit `settings.json` during the audit pass. All remediation happens through reviewed code fixes or explicit owner-approved maintenance.

## 3. Parallel Fleet Fan-Out

Run `node scripts/goat2-fleet-audit.ts --json` in parallel across the local hub (`mbp-hub`) and every healthy, non-excluded remote Linux/macOS host.

```bash
# Local host (default ~/.goat2, or pass --home ~/.goat2-release / ~/.goat2-dev; optional --install-prefix <dir>)
node scripts/goat2-fleet-audit.ts --json

# Offline / fixture verification (no live process inspection; isolated from ~/.local/share/goat2-host)
node scripts/goat2-fleet-audit.ts --json --home /path/to/fixture --no-live-procs
```

- Fan out across remote hosts using parallel GOAT read-only tasks (`goat_run` / `task.create` targeting each non-excluded healthy host, or parallel read-only SSH calls where appropriate).
- Collect every host's JSON report (`schemaVersion: 1`) and merge into one fleet summary table showing `host`, `platform`, `overall`, and per-dimension status (`storage`, `pen`, `memory`, `cpuAndStalls`, `electron`, `host`, `autoUpdate`).
- Treat any host where `sqlite3` is absent as `SKIPPED` for SQLite freelist sub-checks rather than a false `PASS`.

## 4. The 7 Audit Dimensions & Thresholds

| # | Check ID | What It Checks | Key `WARN` / `FAIL` Triggers |
|---|---|---|---|
| 1 | `storage` | `~/.goat2` subdir sizes (`providers/antigravity`, `threads`, `worktrees`, `desktop`, `desktop/Cache`, `cache/repo-map`), `crashes/pending/*.dmp`, read-only SQLite `auto_vacuum` / freelist ratio (`remote_cards.sqlite`, `search.sqlite`, `usage-ledger-cursor.sqlite3` + stale `.json`, `hub-transfer.sqlite`) | `FAIL` on >=5 GiB `providers/antigravity` or `threads`, >=25 GiB `worktrees`, >=10 crash dumps, or >=50% SQLite freelist (>=50 MiB reclaimable) |
| 2 | `pen` | `goat2-pen` live FDs vs `RLIMIT_NOFILE` soft cap, `pen/daemon.log` `EMFILE`/`os error 24` & storm counts, `push-relay.json`, 24h `logs/host.jsonl` `503`/`4408`/`4429`/`4430` & Pen hello refusal storms | `FAIL` if `RLIMIT_NOFILE <= 512`, `EMFILE`/`os error 24 > 0`, `4430 > 0`, >=20 hello refusals, or >=50 error storm lines |
| 3 | `memory` | `settings.json` `memoryDreamRequireL1Approval`, `memory/.dream/pending_l1_approval.json` existence & age, `memory/MEMORY.md` & `USER.md` freshness, `memory/episodic/YYYY-MM-DD/<deviceId>.md` shard layout | `FAIL` if pending L1 approval age > 24h or >=10 malformed episodic entries |
| 4 | `cpuAndStalls` | Live CPU% of GOAT ecosystem processes (`goat2-host`, `goat2-pen`, Electron Main/Renderer/GPU, `antigravity-acp`, `--memory-embed-worker`) + 24h `logs/stalls.ndjson` actor/`event_loop` stalls & `maxPollMs` | `FAIL` if `maxPollMs >= 5000`, >=100 actor/`event_loop` stalls/24h, `memory_limit > 0`, or single process >=90% CPU |
| 5 | `electron` | Main/Renderer/GPU RSS & counts, orphaned `chrome_crashpad_handler`, `desktop/Local Storage/leveldb` size & `goat2.cards.v2.*.refused`, 24h `logs/desktop.log` watchdog `renderers=0` & `child process gone` | `FAIL` if Main >=1 GiB / Renderer >=2 GiB / GPU >=1 GiB, >=3 orphaned crashpad handlers, Local Storage >=200 MiB, or >=20 `renderers=0` |
| 6 | `host` | `goat2-host` RSS/threads/FDs, `--memory-embed-worker` RSS (`WARN > 300 MiB`, `FAIL > 500 MiB`), 24h panics, SQLite BUSY/LOCKED, openraft WARN storms, leaked `goat2-activate` shells | `FAIL` on any panic, embed worker >500 MiB, host RSS >=1 GiB, >=10 SQLite BUSY/LOCKED, >=100 openraft WARNs, or >=2 leaked `goat2-activate` shells |
| 7 | `autoUpdate` | Running `host.json` version vs `versions/` & `current/*/.goat2-version`, `auto-update.log` (`RestartSec` / rollback failures), `auto-update.json` failures, `worktree-cleanup-preview.json` stuck at `seenAt=null` | `FAIL` on rollback/`RestartSec` refusal, >=3 consecutive update failures, or `seenAt=null` preview stuck > 24h |

## 5. Grouping Findings into File-Disjoint `$cxc-loop` Fix Lanes

Group every `FAIL` (blocking cut) and prioritized `WARN` finding into **100% file-disjoint parallel lanes** so no two lanes edit the same crate or app files:

| Subsystem Lane | Triggered By (`code` prefix) | Typical Disjoint File Scope |
|---|---|---|
| **Reclaim & Storage** | `storage.dir.*`, `storage.crash_dumps` | `crates/goat2-host-diagnostics/src/reclaim/**`, `crates/goat2-host-diagnostics/src/storage_*` |
| **SQLite Compaction** | `storage.sqlite.*`, `storage.stale_usage_ledger_json` | `crates/goat2-host-mesh/src/remote_links.rs`, `crates/goat2-host-search/**`, `crates/goat2-host-engines/src/providers/usage_ledger/**`, `crates/goat2-host-bot/src/bot/auto_hub/transfer/**` |
| **Pen / Mobile Connectivity** | `pen.*` | `pen/**`, `crates/goat2-pen-*/**`, `crates/goat2-host-mesh/src/pen_links/**`, `crates/goat2-host-ports/src/push/**` |
| **Memory & Dreaming** | `memory.*` | `crates/goat2-memory/**`, `crates/goat2-host-memory/**` |
| **CPU Spin & Host Stalls** | `cpu.*`, `stalls.*`, `host.*` | `crates/goat2-host-kit/src/stall.rs`, `crates/goat2-host-core/**`, `crates/goat2-host/src/logging.rs` |
| **Electron / Renderer** | `electron.*` | `apps/desktop/src/**`, `apps/web/src/host/**` |
| **Auto-Update & Worktree Preview** | `autoupdate.*` | `crates/goat2-host-service/src/service/**`, `crates/goat2-host-service/src/update/**`, `crates/goat2-host-worktree/src/worktree/cleanup_preview.rs` |

## 6. Dispatch & Pre-Cut Gate

1. Launch one isolated worktree lane (`thread.launch` with `workspaceStrategy: { type: "worktree", baseRef: "goat2", startFromOrigin: true }`) per affected subsystem with a `$cxc-loop` Lane Packet naming:
   - Exact finding JSON excerpt (host, check ID, metric values — redacted).
   - Strict disjoint file scope.
   - Required red-first regression test + verification commands.
   - Merge policy (`authority.merge = false` while coordinator tracks PRs serially, or explicit freeze status).
2. Track all fix PRs until every `FAIL` finding has a green PR (fast CI + required opt-in `ci:*` slices on exact head SHA).
3. After fixes land and roll out, re-run `node scripts/goat2-fleet-audit.ts --json` across the same fleet to confirm **0 `FAIL`s** before cutting the release.
