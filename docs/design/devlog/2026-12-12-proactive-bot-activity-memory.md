# Proactive Bot Activity Memory & Morning/Contextual Briefings

## Goal
Enable GOAT 2's personal Bot to incrementally harvest high-signal work activity from recent Threads, GitHub (`goat2-host-forge`), and explicitly opted-in Slack & Discord channels into fenced durable project memory (`projects/<slug>.md`) and structured activity state, delivering quiet-hours-aware Morning Briefings and anti-spam Contextual Nudges across Web/Desktop and Mobile with zero public auto-replies, one-shot human-confirmed draft replies, and full reverse controls.

## Baseline & Audit Evidence
- **Baseline commit:** `origin/goat2` @ `ed016bc5e47` (2026-12-12).
- **Branch:** `feat/proactive-bot-activity-memory`.
- **Disk preflight (observed now):** `scripts/disk-preflight.sh` -> ok, 515 GB free, kache 2.4.0 healthy.
- **Codebase audit findings (observed now from workspace reads):**
  - Bot runtime & services: `crates/goat2-host-core/src/core/host_bot.rs:10-28` (`Inner.bot` holds `Arc<dyn BotRuntime>`), `crates/goat2-host-bot/Cargo.toml:15-16` (`layer = 6` above `goat2-host-core`, `goat2-host-forge`, `goat2-host-channels`, `goat2-host-memory`).
  - Thread store zero-scan APIs: `crates/goat2-thread-store/src/store/read.rs:101-152` (`Store::find`, `Store::cards_after`), `crates/goat2-contracts/src/card.rs:551-1003` (`ThreadCard` with `card_seq`, `status`, `needs_you`, `latest_run_outcome`, `latest_answer_excerpt`), `crates/goat2-host-core/src/core/host_bot.rs:107-109` (`Host::cards_tx`).
  - Memory layout: `crates/goat2-memory/src/paths.rs:14-258` (`projects/<slug>.md`, `bots/<botId>/MEMORY.md`), `crates/goat2-host-memory/src/memory/service.rs:234-299`.
  - Quiet hours & push: `crates/goat2-host-kit/src/push/quiet_hours.rs:49-110` (`jiff` full IANA+DST), `crates/goat2-host-ports/src/push/doorbell.rs:383-671` (`Doorbell`, `HostOutputGate`), `crates/goat2-host-core/src/scheduled_tasks/runner/quiet.rs:21-72` (silent scheduled bot answer suppression).
  - Forge/GitHub: `crates/goat2-host-forge/src/forge/native/providers/github/policy.rs:206-263` (`allow_reserve: false` enforces 10% interactive quota floor), `crates/goat2-host-forge/src/forge/native/http/conditional.rs:17` (ETag 304 `ConditionalCache`).
  - Channels: `crates/goat2-host-channels/src/slack_native/tools.rs:138-139,208-255` (`slack/channel_history` REST `conversations.history`), `crates/goat2-host-channels/src/slack_native/routing.rs:367` (ignores untracked passive channel messages), `crates/goat2-host-channels/src/slack/manager_outbox.rs:11` (`enqueue_reply` -> `SlackOutboxLedger`). Discord has no native host connector yet (`apps/web/src/settings/ChannelsSettingsPage.tsx:20-23`).
  - Contracts & ratchets: `packages/contracts/src/agentSurface/settingsAccess.ts:9-167`, `crates/goat2-host-ports/src/control/settings.rs:23-140` (`PERSON_ONLY_KEYS`: 29), `crates/goat2-host/tests/mcp_control_extended.rs:74-104`, `scripts/surface-parity.json`, `scripts/ratchets.json` (`host-core-inner-fields: 61`, `host-core-inner-locks: 29`, `host-core-src-lines: 119680`, `prompt-budget: 15206`, `react-compiler-bailouts: 0`).
  - Dual i18n: Web 9-locale domain JSONs (`pnpm check:i18n`), Mobile 9-locale `hashSource` flat JSONs (`apps/mobile/src/i18n/catalogs.test.ts`), plus `apps/mobile/src/reactCompilerCoverage.test.ts` and `apps/mobile/src/colorClassCoverage.test.ts`.

- **Ratchet headroom (observed now on `ed016bc5e47`):**
  - `python3 scripts/check-layers.py --manifests` -> `54 crates, 0 without a layer, 0 layer violations`.
  - `scripts/lib/ratchet-part-hot-w4.ts` -> `host-core-inner-fields: 61/61`, `host-core-inner-locks: 29/29`, `host-core-internal-deps: 35/35`, `host-core-src-lines: 119650/119680` (30 lines headroom).
- **A-Gate Round 1 (independent review, 2026-12-12):** FAIL with 5 P1 findings (server-side WS auth/origin/allowlist/payload binding; Slack async chunked outbox reconciliation; `MemoryService` CAS + untrusted passive isolation from `projects/*.md`; ascending pagination/reset/same-SHA GitHub fingerprints; Pool `output_still_valid` + replicated failover checkpoint) + 4 P2 observations.
- **A-Gate Round 2 (independent review, 2026-12-12):** FAIL with 4 sharper P1 refinements (pre-emit fence-bound durable claim with 30-day retention instead of post-emit 200-key checkpoint; Slack `conversations.history` newest-first pagination via `next_cursor` to avoid >30 backlog drops; structured-metadata-only writes to `projects/<slug>.md` with zero untrusted GitHub/agent/channel prose entering agent memory; server-minted single-use `approval_nonce` + live allowlist re-check on deferred Slack flush). All 4 Round-2 P1 refinements incorporated into the locked PRD (max 2 A-Gate rounds per review discipline; Cycle 1 complete, proceeding to Cycle 2).

## Decisions
1. **Place proactive engine in `crates/goat2-host-bot` (layer 6) via `BotService` (`Inner.bot`) with one unified `ClientFrame::ProactiveAction` / `BotRuntime::proactive_action` seam** — 0 new `Inner` fields/locks, 0 new `host-core` deps, ~12 lines in `goat2-host-core` (inside 30-line headroom).
2. **Add lightweight native `discord_passive` REST v10 adapter in `crates/goat2-host-channels`** — write-only `FileSecretStore` token, REST-only ascending `after=<snowflake>` reads, structurally incapable of auto-replying; confirmed replies only via owner-authenticated WS + live allowlist/payload-hash check + one-shot spent-send ledger.
3. **Strict trust boundary & `MemoryService` CAS for project memory** — passive Slack/Discord text NEVER enters `<dataDir>/memory/` (stays in `proactive-activity.sqlite`); owner-trusted Thread + GitHub digests update `projects/<slug>.md` strictly inside managed fences through `MemoryService`'s CAS write path under `send_fence_read`.
4. **Async outbox reconciliation & Pool failover checkpoint** — Slack draft sends transition `pending -> enqueued -> sent|ambiguous|failed` based on `SlackOutboxLedger` chunk receipts (never marked `sent` on enqueue, never auto-retried on `ambiguous`); Pool brain enforces `output_allowed` + immediate `output_still_valid` + replicated `proactive-checkpoint.json` for failover deduplication.
5. **Default quiet & person-only settings** — `proactiveBot` defaults to `enabled = false`, `slack_enabled = false`, `discord_enabled = false`, classified `person` in TS `SETTINGS_ACCESS` and Rust `PERSON_ONLY_KEYS`, and exhaustively gated in `phone_policy.rs`.
6. **Strict release freeze (`DO NOT MERGE`)** — open Ready PR targeting `goat2`, link via `pull_request.link`, do not merge.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/proactive-bot-activity-memory` | Main lane | Cycle 1 Docs-First PRD (`a13707d6088`) + Cycles 2..6 full implementation | `a13707d6088` + working tree (2026-12-12) |

## Verification Proofs
- 2026-12-12 (Cycle 1, `ed016bc5e47`): `./scripts/disk-preflight.sh` -> exit 0 (`515 GB free`, `kache 2.4.0 ok`).
- 2026-12-12 (Cycle 2):
  - `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated --lib` -> exit 0 (`126` unit + `6` generated tests passed).
  - `pnpm --filter @goat2/contracts exec vp test run src/agentSurface/settingsAccess.test.ts` -> exit 0 (`8/8` passed; `proactiveBot` classified `person`).
  - `pnpm --filter @goat2/client exec vitest run src/proactive.test.ts src/settings.test.ts` -> exit 0 (`12/12` passed, pure-TS FIPS 180-4 SHA-256).
- 2026-12-12 (Cycle 3):
  - `cargo fmt -p goat2-host-channels -- --check && cargo clippy -p goat2-host-channels --all-targets --no-deps -- -D warnings && cargo test -p goat2-host-channels` -> exit 0 (`161` unit + `1` integration passed; Discord REST v10 passive adapter + Slack `nextCursor` pagination).
  - `cargo fmt -p goat2-host-forge -- --check && cargo clippy -p goat2-host-forge --no-deps --all-targets -- -D warnings && cargo test -p goat2-host-forge` -> exit 0 (`877` passed, `1` pre-existing ignored; `repo.activity_feed` conditional ETag + `allow_reserve: false` + watch fingerprints).
- 2026-12-12 (Cycles 4 & 5):
  - `cargo test -p goat2-host-bot proactive` -> exit 0 (`17/17` passed, covering RunNow/NothingToDo, Snooze, Mute, write-only Discord token, Draft Send negative invariants, adversarial prompt-injection memory/FTS5 isolation, pre-emit Pool claim).
  - `pnpm -r typecheck` -> exit 0 across all packages & apps.
  - `pnpm check:i18n` -> exit 0 (`9 languages, 9559 keys, 0 missing keys, 0 problems, 0 new hard-coded UI text`).
  - `pnpm check:parity` -> exit 0 (`374 operations x 4 surfaces, 0 finding(s)`).
  - `pnpm check:ratchets` -> exit 0 (`38/38` ratchets passed: `host-core-src-lines: 119677/119680`, `react-compiler-bailouts: 0/0`, `goat2-client-impure-imports: 0/0`, `file-lines-over-1000: 0/0`, `unwired-seams: 0 new`).
  - `python3 scripts/check-layers.py --manifests` -> exit 0 (`54 crates, 0 without a layer, 0 layer violations`).
  - `pnpm --filter @goat2/web exec vitest run src/bot-home/ProactiveBriefingCard.test.tsx src/bot-home/BotChatUxChips.test.tsx src/settings/bot/ProactiveBotCard.test.tsx` -> exit 0.
  - `UX_SHOT_DIR=~/.cache/goat2/scratch/proactive-bot-evidence pnpm --filter @goat2/web exec playwright test e2e/proactive-bot.spec.ts` -> exit 0 (`2/2` Light & Dark captures verified visually).
  - `pnpm --filter @goat/mobile exec vp test run --project unit --project react` targeted suite (`reactCompilerCoverage`, `colorClassCoverage`, `catalogs`, `localeCatalogs`, proactive client/UI/settings) -> exit 0 (`1,920/1,920` + `4/4` post-scope-fix).
- 2026-12-12 (Cycle 6):
  - `cargo test -p goat2-host-mcp-dispatch settings_schema` -> exit 0 (`1/1` passed).
  - `cargo test -p goat2-host --test mcp_control_extended` -> exit 0 (`10/10` passed).
  - `cargo clippy -p goat2-contracts -p goat2-host-channels -p goat2-host-forge -p goat2-host-ports -p goat2-host-bot -p goat2-host-ws -p goat2-host-core -p goat2-host-mcp-dispatch -p goat2-host-cli -p goat2-host-api --all-targets -- -D warnings` -> exit 0 (`0` warnings).
  - `cargo build -p goat2-host --bin goat2-host --bin goat2 -p goat2-acp-mcp-bridge --bin goat2-acp-mcp-bridge` -> exit 0.
  - Paired Mobile iOS Simulator E2E (`GOAT Dev iPhone`, Hermes Release build of PR HEAD via `scripts/mobile-paired-e2e.ts --platform ios --open-bot`): verified clean boot with 0 JS errors, real Pen pairing, live `MobileProactiveBriefingCard` populated with 5 seeded items, and live enabled `MobileProactiveBotSection` in Settings -> GOAT Bot.
  - Clean merge with `origin/goat2` (`37074c0ae77`, 0 conflicts), `node scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`, `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:parity`, `pnpm check:ratchets` (`38/38`), `python3 scripts/check-layers.py --manifests` (`56 crates, 0 violations`), `cargo fmt --check` -> all exit 0.
  - C-Gate Round 1 (independent review on `37074c0ae77`) caught 6 P1s + 1 P2: (1) empty scheduled `NothingToDo` firing persisted in `proactive_completed_firings` so scheduler advances to next day instead of spinning; (2) fail-closed `read_claim_log` + fence-bound `PoolReplica.proactive_claims` quorum replication across Pool failover; (3) atomic SQLite transaction committing candidates, drafts, and watermarks together; (4) thread per-project cap stops at first unprocessed card without skipping behind global `card_seq`; (5) bounded Slack `latest` window drain across >150-message backlogs; (6) pre-persisted drafts for quiet-hours-deferred/capped items attached on briefing surface; (P2) clean-room doc scrub. All resolved in `d15e60a3a82`.
  - C-Gate Round 2 (independent review on `d15e60a3a82`) caught 3 sharper P1s + 1 P2: (1) `replicate_proactive_claims_quorum` now pushes directly and counts ONLY explicit `Ok(PoolReplicaAck)` confirmations (refusals and `TooOld` never count toward quorum); (2) claim serialization errors (>128 KiB or corrupt) fail closed BEFORE replica publication instead of silently publishing `None`; (3) scheduled due slots apply bounded exponential retry backoff (`30s -> 60s -> 120s -> 240s`) on `PoolNotPrimary` / storage errors instead of spinning; (P2) versioned `unclaimed_causes` snooze tombstones prevent stale replica merges from re-suppressing snoozed items. Verified with `cargo test -p goat2-host-bot proactive` (`24/24`), `cargo test -p goat2-host-bot pool_sync` (`12/12`, including real two-host `Wire` quorum test), `cargo clippy -p goat2-host-bot --all-targets -- -D warnings`, and `cargo fmt --check`.

## Open Gaps
1. **Release Freeze (`DO NOT MERGE`):** Ready PR targeting `goat2` stays unmerged until `20261211.4` publishes.
