# MCP per-window / per-model provider quota visibility

- **Branch**: `feat/mcp-per-model-quota-windows` (base `926123a41db899da8841f7dc9f732b7680381e9d`)
- **Class**: C3 (shared MCP projection across `goat2-host-engines`, `goat2-host-ports`, `goat2-host-core`, `goat2-host-mcp`, and `goat2-host-mcp-catalog`)

## Problem

`scheduler.status` (`crates/goat2-host-ports/src/mcp/scheduler_status.rs` `quota_entry_from_windows`) collapsed `ProviderUsageSnapshot.windows` into `{ instanceId, busiestPercent, exhausted, resetsAt, checkedAt, stale }`, hiding per-model / per-family quota buckets (for example Antigravity Gemini 5h/Weekly vs 3P buckets, or OpenCode per-model budgets). `provider.list` did not expose live quota windows either.

## Design & Decisions

1. **Single shared projection** (`crates/goat2-host-engines/src/providers/mcp_usage.rs`):
   - `project_usage_windows` projects bounded (`MAX_QUOTA_WINDOWS_PER_PROVIDER = 16`, `MAX_QUOTA_MODEL_IDS_PER_WINDOW = 16`, `MAX_USAGE_TEXT_CHARS = 128`), secret- and email-safe window entries (`{ id, kind, label, usedPercent, exhausted, resetsAt?, modelIds?, modelIdsOmitted? }`).
   - Redacts stored secrets (both substring `>= 6` chars and exact-match `< 6` chars) and credential patterns **before** whitespace collapsing and 128-character truncation, so no stored secret crossing the cut can leak partially.
   - When capped, prioritizes exhausted and highest-usage windows before restoring provider order, emitting `windowsOmitted`. Counts both capped and dropped unsafe model IDs in `modelIdsOmitted`.
   - Clamps open-enum `UsageWindowKind::Unknown(_)` to `"other"` and omits `ProviderUsageStatus::Unknown(_)`.
   - `provider.list` exposes compact `usage` (`{ checkedAt, status?, windows, windowsOmitted? }`) on non-compact rows while keeping `provider.list { compact: true }` lean (zero bytes added).
   - `scheduler.status` keeps all existing summary keys backward-compatible, adds `windows` (and optional `windowsOmitted`), passes host `redaction_values` into both local and remote quota projection plus `redact_host_value` defense-in-depth in `crates/goat2-host-core/src/mcp/schedule.rs`, and flows automatically to remote Pen 2 hosts via `PeerHostStatus`.
2. **Outbound MCP budget protection**:
   - Added `compact_scheduler_status` in `crates/goat2-host-ports/src/mcp/scheduler_status.rs` (re-exported via `outbound.rs` and wired beside `compact_host_status` in `crates/goat2-host-mcp/src/mcp/server_handler.rs` and `remote_mcp_policy.rs`) so multi-host fleets stay within Antigravity's 8 KiB and default 32 KiB caps: pass 1 strips `windows` from remote hosts first (recording `windowsOmitted`), and pass 2 removes `windowsOmitted` markers if still over cap while keeping all summary fields intact.
3. **Catalog metadata**:
   - Updated `crates/goat2-host-mcp-catalog/src/catalog/schedule.json` (`windows` optional for older peers and budget compaction; strict `additionalProperties: false` on nested objects; added `windowsOmitted`/`modelIdsOmitted`) and `crates/goat2-host-mcp-catalog/src/catalog/provider.json` (`description` 381 / 400 UTF-16 code units; clarified `modelIds` scope in both guides).

## Independent Review (Opus 5.6)

- **Round 1 (`REQUEST_CHANGES`)**: flagged 2 P1s (8 KiB / 32 KiB fleet cap overflow; `test-bloat-ratio` discipline cap), 4 P2s (window cap prioritization, open-enum safety, stored secrets, optional `windows` for older peers), and 5 P3s.
- **Round 2 (`REQUEST_CHANGES`)**: verified P1-1 and P2-1..P2-4; flagged remaining P1-2 (`check-discipline.ts` requires committed HEAD) and new P2-5 (128-char truncation before stored-secret redaction) plus P3-6..P3-9.
- **Round 3 (`APPROVE` on `9d2c146296`)**: 0 P0/P1/P2 findings. Applied remaining P3-10 (`!lbl.contains("opaque")`) and P3-11 (13-host second-pass compaction assertion) follow-ups cleanly.

## Verification

- `cargo fmt -- --check`: PASS (exit 0)
- `node scripts/mcp-catalog-codegen.ts --check`: PASS (in sync)
- `node scripts/check-discipline.ts 926123a41db899da8841f7dc9f732b7680381e9d`: PASS (`discipline: 0 finding(s)`)
- `pnpm check:ratchets`: PASS (exit 0, including `host-core-src-lines` under ceiling)
- `cargo test -p goat2-host-mcp-catalog`: PASS (44 passed, 0 failed)
- `cargo test -p goat2-host-engines --lib providers::mcp`: PASS (5 passed, 0 failed)
- `cargo test -p goat2-host-ports --lib mcp::scheduler_status`: PASS (1 passed, 0 failed)
- `cargo test -p goat2-host-mcp-dispatch --lib provider_list_compact`: PASS (7 passed, 0 failed)
- `cargo test -p goat2-host --test mcp_schedule scheduler_status`: PASS (2 passed, 0 failed)
- `cargo test -p goat2-host --test mcp_provider`: PASS (3 passed, 0 failed)
- `cargo clippy -p goat2-host-mcp-catalog -p goat2-host-engines -p goat2-host-ports -p goat2-host-core -p goat2-host-mcp -p goat2-host-mcp-dispatch --tests -- -D warnings`: PASS (exit 0)
- `cargo test -p goat2-host-mcp --lib`: 636 passed, 1 pre-existing failure on base `926123a41d` (`mcp::describe::tests::tier1_describe_output_schema_opt_in_and_screen_topics_work`: `screen.run topic=tab exceeded 7,500 B cap: 7679 B`, unrelated to `provider.list` / `scheduler.status`).
- `NOT RUN:` full workspace `cargo test --workspace` locally (Stage 1 PR Fast Gate CI runs on exact PR HEAD).
