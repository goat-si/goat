# PRD: Proactive Bot Activity Memory & Morning/Contextual Briefings

- **Current state (2027-01-02):** shipped in #5428 (2026-12-12) and amended in §3.8. The main bot's briefings are on by default since #7053 (2026-12-23), and the React Native app (`apps/mobile`) was removed.
- **Status:** Locked (Cycle 1 Complete — Incorporates Independent A-Gate Round 1 & Round 2 P1 Resolutions)
- **Baseline:** `origin/goat2` @ `ed016bc5e47`
- **Work Class:** **C4** (crosses host/contracts/WS/Web/Mobile boundaries, adds persisted SQLite state, secret-backed passive Discord REST credentials, `SETTINGS_ACCESS` person-only settings, Pool failover checkpointing, and external channel draft-reply send path)
- **Devlog:** [`docs/design/devlog/2026-12-12-proactive-bot-activity-memory.md`](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-12-proactive-bot-activity-memory.md)
- **Clean-Room Scope:** External competitor/reference product names and local corpus paths are strictly excluded from all GOAT 2 code, docs, devlogs, and PRs. First-party connector targets (`GitHub`, `Slack`, `Discord`) are named solely as GOAT 2's supported external integrations.

---

## 1. Problem & User Value

Today, GOAT 2's personal Bot has durable Markdown memory (`MEMORY.md`, `bots/<botId>/MEMORY.md`, `projects/<slug>.md`), scheduled routines (`ScheduledTaskService`), GitHub integration (`goat2-host-forge`), and Slack Socket Mode (`goat2-host-channels`). However, these systems operate independently:

1. **No unified incremental work memory**: Recent thread completions/blockers and GitHub PR/CI/issue momentum do not incrementally enrich project memory without manual user prompting or expensive transcript rescans.
2. **No structured Morning Briefing or anti-spam Contextual Nudges**: Users cannot opt into a quiet-hours-aware morning digest or high-signal event nudges with deterministic deduplication, zero-token silent runs, and 1-click actions (`Open thread`, `Open PR`, `Draft reply`, `Snooze`, `Mute source`).
3. **No safe passive channel sweep**: Slack drops all non-`@mention` messages (`RoutingDecision::Ignore("untracked_channel_message")`), and Discord has no host passive reader. Users need a strictly read-only passive sweep for explicitly opted-in channels that **never auto-replies in public channels** and surfaces findings privately with human-confirmed 1-click draft replies.

---

## 2. Four-Layer Vertical Wiring Table (No Unwired Stubs)

| Layer | Exact Files / Crates | Concrete Responsibility | Proof / Gate |
|---|---|---|---|
| **1. Core Logic & Persistence** | `crates/goat2-host-bot/src/bot/proactive/` (`store.rs`, `harvester.rs`, `memory_sync.rs`, `engine.rs`, `scheduler.rs`, `drafts.rs`, `checkpoint.rs`), `crates/goat2-host-channels/src/discord_passive/` (`mod.rs`, `client.rs`), `crates/goat2-host-forge/src/forge/native/providers/github/activity_feed.rs` | SQLite watermarks (epoch/reset + ascending paginated tie-breaking), `cause_key` dedup ledger with explicit snooze state machine, briefings, audit log, one-shot spent-send drafts with async Slack outbox reconciliation; 3-source incremental harvesters (Threads via `Store::cards_after` + reset recovery, GitHub via conditional REST ETag + `allow_reserve: false` + independent same-SHA CI/review watch fingerprints, Slack via `conversations.history` + Discord via REST v10 `after=<snowflake>`); `MemoryService` CAS-protected fenced `projects/<slug>.md` writes (owner-trusted Thread/GitHub ONLY); 0-Hz idle / sleep-guarded armed scheduler (`jiff` IANA+DST quiet hours & half-period catch-up); Pool brain fence (`output_allowed` + immediate `output_still_valid` + replicated failover checkpoint). | `cargo test -p goat2-host-bot`, `cargo test -p goat2-host-channels`, `cargo test -p goat2-host-forge`, `cargo clippy --all-targets -- -D warnings` |
| **2. Contracts, Settings Access, Phone Policy & Wire Frames** | `crates/goat2-contracts/src/proactive.rs`, `crates/goat2-contracts/src/settings.rs`, `crates/goat2-contracts/src/subscribe/`, `packages/contracts-rs/src/generated/`, `packages/contracts/src/settings.ts`, `packages/contracts/src/agentSurface/settingsAccess.ts`, `crates/goat2-host-ports/src/control/settings.rs`, `crates/goat2-host-core/src/bot/runtime.rs`, `crates/goat2-host-ws/src/ws/phone_policy.rs`, `crates/goat2-host-ws/src/ws/`, `scripts/surface-parity.json` | `ProactiveBotSettings`, `ProactiveAction` (single unified `ClientFrame::ProactiveAction` variant + `HostFrame::ProactiveChanged`), `ProactiveBriefing`, `ProactiveDraft`, `ProactiveAuditEntry`, `ProactiveStatusSnapshot`; `proactiveBot` classified **`person`** in both TS `SETTINGS_ACCESS` and Rust `PERSON_ONLY_KEYS` (+ `mcp_control_extended.rs`); exhaustive `phone_policy.rs` classification (human-only WS origin + `settings:write`/`orchestration:write` scopes, rejected from MCP & peer RPC); pure-TS `@goat2/client` helpers. | `cargo test -p goat2-contracts`, `cargo test -p goat2-host --test mcp_control_extended`, `cargo test -p goat2-host-ws`, `pnpm -r typecheck`, `pnpm check:parity`, `pnpm check:ratchets` |
| **3. Web / Desktop & Mobile UI + 9-Locale i18n** | `packages/goat2-client/src/proactive/`, `apps/web/src/bot-home/ProactiveBriefingCard.tsx`, `apps/web/src/bot-home/ProactiveDraftModal.tsx`, `apps/web/src/bot-home/BotInspector.tsx`, `apps/web/src/app/BotChat.tsx`, `apps/web/src/settings/bot/ProactiveBotCard.tsx`, `apps/web/src/settings/BotsChannelsSettingsPage.tsx`, `apps/web/src/host/fake-host/`, `apps/web/src/i18n/translations/{9 locales}/`, `apps/mobile/src/features/goat-bot/MobileProactiveBriefingCard.tsx`, `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx`, `apps/mobile/src/features/settings/MobileProactiveBotSection.tsx`, `apps/mobile/src/features/settings/SettingsGoatBotRouteScreen.tsx`, `apps/mobile/src/i18n/translations/{9 locales}.json` | Quiet monochrome Proactive Briefing & Contextual Nudge cards in Bot Chat & Bot Inspector `Activity` tab (`Open thread`, `Open PR`, `Draft reply` with editable human-confirmed Send/Discard, `Snooze`, `Mute source`, expandable Provenance Drawer); full Proactive Bot settings section in Web (`720px` stack) & Mobile (opt-in toggles, morning briefing time/days/timezone, pause/snooze, muted repos/channels, Discord passive token write-only save/clear, `Run briefing now`, Audit log viewer); all 9 locales synced. | `pnpm --filter @goat2/web test`, `pnpm --filter @goat2/mobile test` (incl. `reactCompilerCoverage`, `colorClassCoverage`, `catalogs`), `pnpm check:i18n`, Playwright Light/Dark screenshots + `GOAT Dev iPhone` Hermes simulator screenshot |
| **4. Defaults, Safety & Dogfooding** | Default `proactive_bot.enabled = false`, `slack_enabled = false`, `discord_enabled = false`; `botChatRows.ts` allowlist; `Doorbell` + `ChannelAttentionEvent` push integration; `scripts/check-discipline.ts` | Default quiet (zero noise until opted in); zero auto-reply in public Slack/Discord channels; strict prompt-injection neutralization (`neutralize_channel_text`) on passive channel text; untrusted channel text strictly isolated from `<dataDir>/memory/`; one-shot spent-send ledger with async outbox reconciliation; `node scripts/check-discipline.ts origin/goat2 HEAD`. | Live scratch-host E2E (`mobile-paired-e2e.ts` + web Playwright), independent C-Gate review |

---

## 3. Architectural Design

### 3.1 Placement & Measured Ratchet Compliance
Measured on `origin/goat2` @ `ed016bc5e47` (`python3 scripts/check-layers.py --manifests` + `scripts/lib/ratchet-part-hot-w4.ts`):
- `check-layers`: 54 crates, 0 without a layer, 0 violations.
- `host-core-inner-fields`: `61 / 61` (0 headroom)
- `host-core-inner-locks`: `29 / 29` (0 headroom)
- `host-core-internal-deps`: `35 / 35` (0 headroom)
- `host-core-src-lines`: `119,650 / 119,680` (**30 lines headroom**)

Therefore:
- All proactive harvesting, SQLite persistence, briefing synthesis, scheduling, failover checkpointing, and draft dispatch live inside **`crates/goat2-host-bot`** (`layer = 6`, above `goat2-host-core`, `goat2-host-forge`, `goat2-host-channels`, `goat2-host-memory`, `goat2-host-ports`, and `goat2-host-kit`).
- `BotService` (already held inside `Inner.bot`) owns `proactive: Arc<ProactiveService>` and initializes/shuts it down in `BotService::start` / `BotService::shutdown` — **0 new `Inner` fields, 0 new `Inner` locks, 0 new `host-core` crate dependencies**.
- `ClientFrame` adds **one** unified command frame (`ClientFrame::ProactiveAction { req_id, client_request_id, action: ProactiveAction }`) and `HostFrame` adds **one** notification frame (`HostFrame::ProactiveChanged { status: ProactiveStatusSnapshot }`).
- `crates/goat2-host-core::bot::runtime::BotRuntime` adds **one** single method (`proactive_action(&self, host: &Host, action: ProactiveAction) -> CommandReply`) plus one thin match arm in `execute_6_7.rs` (~12 production lines total, staying comfortably within the 30-line `host-core-src-lines` budget).
- The Discord read-only passive REST + confirmed-reply adapter lives in **`crates/goat2-host-channels/src/discord_passive/`**.
- GitHub incremental REST activity queries live in **`crates/goat2-host-forge/src/forge/native/providers/github/`**.

### 3.2 Server-Side Security & Authorization Boundaries (P1-1)
1. **Transport & Caller Origin Enforcement**:
   - `ClientFrame::ProactiveAction` is accepted **exclusively** on authenticated WebSocket sessions of the human owner:
     - Local Desktop/Web UI WS connection (authenticated with host bearer token; `phone.is_none()`), OR
     - Explicitly paired owner Mobile WS connection (`phone.is_some()`), gated exhaustively in `crates/goat2-host-ws/src/ws/phone_policy.rs`:
       - Read actions (`GetStatus`, `ListBriefings`, `ListAudit`) → `PhoneFramePolicy::Scope("orchestration:read")`.
       - Operational actions (`RunNow`, `DismissBriefing`, `MarkBriefingRead`, `SnoozeItem`, `MuteSource`, `DiscardDraft`) → `PhoneFramePolicy::Scope("orchestration:write")`.
       - Privileged person-only mutations (`SendDraft`, `UpdateDiscordToken`) → `PhoneFramePolicy::Scope("settings:write")` (owner-paired device with settings authority only).
       - `ClientFrame::UpdateSettings { proactive_bot: Some(_), .. }` → `PhoneFramePolicy::Scope("settings:write")` (exhaustively destructured in `phone_policy.rs`).
   - **Never reachable by agents or remote peers**:
     - (Amended in 3.8 for `proactiveBot` writes.) Zero MCP tools expose `proactive_send_draft`, `proactive_update_discord_token`, or `proactiveBot` writes (`proactiveBot` is classified **`person`** in both `SETTINGS_ACCESS` and Rust `PERSON_ONLY_KEYS`).
     - Peer RPC router (`goat2-host-peer`) never routes `ClientFrame::ProactiveAction`.
2. **Pre-Send Server Re-Verification, Approval Nonce & Payload Binding (`ProactiveAction::SendDraft`)**:
   - The host WS auth token is scrubbed from every agent/engine child environment (`scrub_host_runtime_env`), peer RPC (`goat2-host-peer`) and MCP (`goat2-host-mcp`) never route `ProactiveAction`, and paired-phone connections require `PhoneFramePolicy::Scope("settings:write")`.
   - When the human opens a draft confirmation modal/sheet, the UI requests `ProactiveAction::PrepareDraftSend { draft_id }`, which mints a server-random single-use `approval_nonce` (32-byte hex, 15-minute TTL) stored in `proactive_drafts` and returned exclusively over that authenticated owner WS session.
   - Before any state transition or external send, `ProactiveAction::SendDraft { draft_id, approval_nonce, expected_channel_id, expected_thread_ts, text, approved_text_sha256 }` atomically verifies ALL of the following:
     1. Pool write fence: `pool_brain::output_allowed(host, &main_bot_thread).await` succeeds AND `pool_brain::output_still_valid(host, &main_bot_thread)` holds immediately before state transition and before dispatch.
     2. Draft exists in `proactive_drafts` with `status == 'pending'`, matching non-empty `approval_nonce`, and `now_ms <= approval_nonce_expires_at_ms`.
     3. Target binding: `expected_channel_id == draft.channel_id` AND `expected_thread_ts == draft.thread_ts`.
     4. Payload consistency binding: `sha256(submitted_text.as_bytes()) == approved_text_sha256` (non-empty trimmed text; mismatch fails closed with `draft_payload_mismatch`).
     5. Live policy & allowlist re-check (prevents send after revocation): `settings.proactive_bot.enabled == true`, the platform source (`slack_enabled` or `discord_enabled`) is currently `true`, `draft.channel_id` is currently in `slack_channel_ids` / `discord_channel_ids`, and `"{platform}:{channel_id}"` is NOT in `muted_channels`.
   - The `approval_nonce` is cleared atomically upon consumption so replays are impossible.
   - **Slack cross-DB crash-safe ordering**: Before enqueuing, `proactive_drafts` transitions `pending -> sending` with `outbox_batch_key = "proactive-draft:<draft_id>"` and clears `approval_nonce`. Then `SlackChannelManager::enqueue_reply` inserts idempotently into `SlackOutboxLedger` using `outbox_batch_key`, after which `proactive_drafts` updates `sending -> enqueued`. On startup crash recovery, any Slack draft stuck in `sending` or `enqueued` checks `SlackOutboxLedger` for `outbox_batch_key`: if absent (crashed before enqueue), marks `failed` (safe for explicit new approval); if present, reconciles chunk statuses (`Sent`/`Ambiguous`/`Failed`) and re-checks the live channel allowlist before any deferred flush.
3. **Discord Token Write-Only Security (`ProactiveAction::UpdateDiscordToken`)**:
   - Writes/clears `discord-passive-bot-token` in `FileSecretStore` (`crates/goat2-host-secrets`).
   - Never returned in `ProactiveStatusSnapshot`, `HostSettings`, or audit logs; masked in `Debug` impls. Status exposes only `discord_token_configured: bool`.
4. **Required Negative Tests**:
   - MCP `environment.settings_read`/`settings_update` refuses `proactiveBot` as person-only.
   - Phone WS without `settings:write` scope is refused for `SendDraft` and `UpdateDiscordToken`.
   - `SendDraft` fails closed on: channel removed from allowlist after draft creation, channel muted after draft creation, source toggled off, `expected_channel_id` mismatch, `approved_text_sha256` mismatch, duplicate/already-spent draft, and expired Pool brain permit.

### 3.3 Durable State (`<dataDir>/proactive-activity.sqlite`) & One-Shot Async Delivery (P1-2)
WAL mode, `synchronous = FULL`, `auto_vacuum = INCREMENTAL`, `foreign_keys = ON`, `PRAGMA user_version = 1`:

1. **`proactive_watermarks`**:
   - Primary key `(source_kind, source_id)` where `source_kind ∈ {'threads', 'github_repo', 'slack_channel', 'discord_channel'}`.
   - Columns: `epoch TEXT`, `cursor TEXT`, `cursor_tie_ids_json TEXT`, `etag TEXT`, `state_fingerprint TEXT`, `open_pr_fps_json TEXT`, `consecutive_failures INTEGER`, `backoff_until_ms INTEGER`, `updated_at_ms INTEGER`.
   - **Advance invariant**: watermarks advance strictly to the **last actually-processed item's cursor** (never `now()` and never past capped/unprocessed items), atomically in the same transaction that commits harvested ledger updates or `nothing_to_do` audit rows.
2. **`proactive_dedup_ledger`** (Explicit State Machine):
   - Primary key `cause_key TEXT` (`<kind>:<entity_id>:<state_hash>`).
   - Columns: `source_kind`, `entity_id`, `state_hash`, `urgency_tier`, `first_seen_at_ms`, `last_surfaced_at_ms`, `status`, `snoozed_until_ms`, `payload_json`.
   - **Explicit State Transitions (zero contradiction between dedup and snooze)**:
     - `active`: newly discovered, unsurfaced; eligible for immediate nudge (Tier 2 in active hours) or next Morning Briefing (Tier 1).
     - `deferred`: arrived during `quiet_hours`; automatically promoted into the next Morning Briefing and then transitioned to `surfaced`.
     - `surfaced`: already delivered to the owner for this `(entity_id, state_hash)`; **never resurfaced** while `state_hash` is unchanged. If the underlying entity state changes (e.g., new CI failure SHA, new review, new message), a **new** `cause_key` is created.
     - `snoozed`: owner explicitly snoozed this item until `snoozed_until_ms`. Suppressed while `now_ms < snoozed_until_ms`. Once `now_ms >= snoozed_until_ms`, transitions **once** back to `active` with `snoozed_until_ms = NULL` so it resurfaces exactly once in the next eligible briefing/nudge, then becomes `surfaced`.
     - `dismissed`: owner explicitly dismissed this `cause_key`; never resurfaced while `state_hash` is unchanged.
3. **`proactive_briefings`**:
   - Primary key `id TEXT` (`brf_<uuid>`).
   - Columns: `bot_id`, `kind` (`morning_briefing | contextual_nudge`), `trigger_kind` (`schedule | event | manual`), `firing_id TEXT UNIQUE`, `created_at_ms`, `title`, `summary`, `items_json`, `provenance_json`, `status` (`unread | read | dismissed`), `token_cost_est`.
4. **`proactive_drafts`** (One-Shot Spent-Send Ledger with Async Outbox Reconciliation — P1-2):
   - Primary key `id TEXT` (`drf_<uuid>`).
   - Columns: `briefing_id`, `platform` (`slack | discord`), `connection_id`, `channel_id`, `channel_name`, `thread_ts`, `reply_to_message_id`, `author_label`, `source_excerpt`, `draft_text`, `approved_text`, `approved_text_sha256`, `outbox_batch_key`, `chunk_count`, `chunks_sent`, `status`, `spent_at_ms`, `external_message_id`, `error_message`, `created_at_ms`.
   - **Exact State Machine**:
     - `pending` → (atomic SQLite `UPDATE ... WHERE id=? AND status='pending'` after §3.2 checks) → `enqueued` (Slack) or `sending` (Discord). Any concurrent second call sees `rows_affected == 0` and fails with `draft_already_spent`.
     - **Slack async chunked delivery**:
       - Uses deterministic `outbox_batch_key = "proactive-draft:<draft_id>"` passed into `SlackChannelManager::enqueue_reply` (whose `SlackOutboxLedger` persists per-chunk rows keyed by deterministic `(batch_key, chunk_index)` so enqueue is crash-idempotent across both SQLite DBs).
       - `proactive_drafts` records `status = 'enqueued'` and `chunk_count = N` — **it does NOT mark `sent` on enqueue**.
       - A reconciliation helper polls/observes `SlackOutboxLedger` status for `outbox_batch_key` (on flush completion and on host startup crash recovery):
         - All `N` chunks `Sent` → transition `enqueued → sent` (recording final `external_message_id`).
         - Any chunk `Ambiguous` → transition `enqueued → ambiguous` (**never auto-retried**; UI shows "Delivery uncertain — check Slack before resending").
         - Any chunk permanently `Failed` before leaving (and `chunks_sent == 0`) → transition `enqueued → failed` (with error message; if `chunks_sent > 0`, transition to `ambiguous` because partial chunks already landed!).
     - **Discord synchronous REST delivery**:
       - Transitions `pending → sending` durably before HTTP `POST /api/v10/channels/{id}/messages`.
       - HTTP 2xx with `id` → `sending → sent` (`external_message_id = msg.id`).
       - Definite pre-send / 4xx rejection (`400`/`401`/`403`/`404`) → `sending → failed`.
       - Transport timeout / connection reset / 5xx / crash while in `sending` (reconciled on startup!) → `sending → ambiguous` (**never auto-retried**).
5. **`proactive_audit_log`**:
   - Stores quiet health receipts (`surfaced | nothing_to_do | deferred_quiet_hours | paused | budget_paused | missed_beyond_grace | pool_not_primary | conflict_skipped | error`), pruned to last 200 rows.

### 3.4 Three-Source Incremental Activity Harvesters (Pagination, Reset & Same-SHA Fixes — P1-4)

#### Source A: Recent Threads (`threads`)
- Persists `(epoch, cursor = last_card_seq, cursor_tie_ids_json)` in `proactive_watermarks`.
- Calls `Store::cards_after(Some(&CardCursor { epoch, card_seq }))`:
  - **Normal incremental (`CardsRead::After`)**: iterates changed cards in **ascending `card_seq` order**.
  - **Epoch change / deletion (`CardsRead::Reset`)**: falls back to `Store::find` over active non-muted projects sorted in **ascending `(updated_at_ms, id)` order**, filtering out bot root threads (`ThreadKind::Bot`) and relying on `proactive_dedup_ledger` (`cause_key`) to suppress already-surfaced items without losing new ones.
- **No Silent Drops under Cap**: Cap `MAX_THREADS_PER_SWEEP = 40` (at most `20` per project, `16_384` bytes total). When the cap is reached mid-stream, advance the watermark **only to the last processed card's `(epoch, card_seq)`** (or `(updated_at_ms, tie_ids)` during reset catch-up) and mark `incomplete: true` in provenance so the next sweep resumes cleanly from the exact next item!

#### Source B: GitHub Connector (`github`)
- Resolves unique `(host, owner/repo)` across active non-muted projects via `project.repository_identity` (deduplicating multiple worktrees), capped at `MAX_REPOS_PER_SWEEP = 15`.
- Runs strictly with **`allow_reserve: false`** (halts cleanly at GitHub's 10% interactive quota floor) and REST `.conditional()` ETag caching (`304 Not Modified` = 0 quota cost).
- **Ascending Paginated Watermark (No Drops on Cap or Ties)**:
  - Fetches updated PRs (`GET /repos/{owner}/{repo}/pulls?state=all&sort=updated&direction=asc|desc` paginated until passing `watermark_ts`, then reversed into **ascending `(updated_at, number)` order**) and updated issues (`GET /repos/{owner}/{repo}/issues?state=all&sort=updated&direction=asc&since={watermark}&per_page=30`).
  - Processes at most `MAX_PRS_PER_REPO = 20` and `MAX_ISSUES_PER_REPO = 20` per sweep in **ascending** order. Advances `watermark` strictly to the **last processed `(updated_at, tie_ids)`** — never past dropped items!
- **Independent Same-SHA CI Checks & Review Detection (P1-4)**:
  - Never gates CI check / review updates on `head_sha` changing!
  - Tracks active open PRs (authored by or review-requested for the signed-in login, capped at `MAX_OPEN_PRS_TO_WATCH = 15` per sweep) and queries **`ForgeHost::pull_request_watch_fingerprints`** (batched 10 PRs per GraphQL call, returning SHA-256 `status` + `remarks` + `updated` fingerprints) and compares against `open_pr_fps_json` in `proactive_watermarks`.
  - Whenever `status_fp` OR `remarks_fp` changes — **even on the exact same `head_sha`** — fetches conditional `pr.activity` to surface late CI failures, re-run recoveries, or new `changes_requested` / `approved` reviews under a fresh `cause_key = "pr_status:<repo>#<num>:<status_fp>"` or `"pr_review:<repo>#<num>:<remarks_fp>"`!

#### Source C: Slack & Discord Passive Context Sweep (`slack`, `discord`)
- **Strict Opt-In & Zero Auto-Reply Guarantee**:
  - Defaults to `slack_enabled = false`, `discord_enabled = false`, empty channel ID lists.
  - **Slack (Safe Oldest-First Backlog Pagination)**: Slack's `conversations.history` returns the **newest** messages first (`has_more: true`, `response_metadata.next_cursor`). To guarantee zero skipped messages when backlog > 30:
    1. Extend `slack/channel_history` to surface `next_cursor` alongside `has_more`.
    2. Walk backward via `cursor` (starting from `oldest = watermark_ts`, bounded to `MAX_PAGES = 5` / `150` messages, tracking `pending_upper_ts` if `has_more` still remains) to collect the oldest unprocessed window immediately above `watermark_ts`.
    3. Sort the collected slice in **ascending `ts` order** (filtering `ts` already in `cursor_tie_ids_json` and bot/app messages `bot_id`/`app_id`/own bot user ID).
    4. Process at most `MAX_MESSAGES_PER_CHANNEL = 30` oldest items per sweep. Advance `watermark_ts` **strictly to the last processed item's `ts`** (preserving tie IDs) ONLY when the collected window reached `watermark_ts` continuously (never skipping an unvisited older gap!). If backlog exceeded `MAX_PAGES`, set `latest = earliest_seen_ts` on the next catch-up pass or process from the oldest reached page without advancing `watermark_ts` over an unvisited older range, setting `incomplete: true` in provenance.
    5. Never touches `SlackConversationStore` or `slack/track`. Required tests: 31+ message backlog across multiple pages and concurrent arrivals during pagination.
  - **Discord**: Calls `discord_passive` REST v10 `GET /api/v10/channels/{id}/messages?after={watermark_snowflake}&limit=30` using write-only `FileSecretStore` token `discord-passive-bot-token`. Discord's `after=<snowflake>` returns messages in ascending chronological order (sorted by snowflake ID, which is globally unique — zero timestamp-tie ambiguity!). Filters `author.bot == true`. Advances watermark strictly to the **last processed snowflake ID**!
- **Untrusted Input Isolation & Neutralization**:
  - Every harvested Slack/Discord message passes through `goat2_host_ports::untrusted::neutralize_channel_text` and is tagged `provenance = "passive_channel"`, `trust = "untrusted_external"`.
  - **Hard Trust Boundary**: Passive Slack/Discord content is **NEVER written to `<dataDir>/memory/`** (`projects/*.md`, `MEMORY.md`, `USER.md`, or `bots/*/MEMORY.md`) and therefore can **never** pollute FTS5 memory recall or agent system prompts! It lives exclusively in `proactive-activity.sqlite` (`proactive_briefings` / `proactive_drafts`) and surfaces ONLY in the owner's private UI with 1-click human-confirmed `Draft reply`.

### 3.5 Durable Project Memory Integration via `MemoryService` CAS (Strict Structured-Metadata Trust Boundary)
- **Zero Untrusted Free-Text in Agent Memory**: Because `goat2-memory/src/search.rs:422` indexes `projects/*.md` into agent recall, **NO untrusted external prose** (not passive Slack/Discord messages, not third-party GitHub PR titles/review comments/issue bodies, and not raw agent answer excerpts) is EVER written into `<dataDir>/memory/projects/<slug>.md`!
- **Strictly Structured Metadata Inside Managed Fence**:
  - `projects/<slug>.md` receives ONLY deterministic, host-verified structured metadata inside `<!-- goat:proactive-activity:start -->` .. `<!-- goat:proactive-activity:end -->`:
    - Thread status records: `- [Thread <short_id>] status=<needs_you|completed|failed> updated=<YYYY-MM-DD>` (no raw agent/external text).
    - GitHub structured state records: `- [PR #<num>] repo=<owner/repo> state=<open|merged|closed> ci=<pass|fail|pending> review=<approved|changes_requested|pending> updated=<YYYY-MM-DD>` and `- [Issue #<num>] repo=<owner/repo> state=<open|closed> assigned=owner updated=<YYYY-MM-DD>` (strictly validated identifiers & fixed enum tokens — zero free-text titles/bodies!).
  - Rich human-readable titles, sanitized excerpts, and neutralized passive channel snippets stay **exclusively** in `proactive-activity.sqlite` for the owner's private Briefing / Nudge UI cards and are never indexed by `goat2-memory`.
- **No Raw File Writes / No Bypass of `MemoryService`**:
  - Checks `memory_service.is_enabled()` AND `!main_bot.exclude_shared_memory` under `memory_service.send_fence_read()` (respecting `policy_generation` so a concurrent memory-off immediately aborts the write!).
  - Reads `<dataDir>/memory/projects/<slug>.md` through `MemoryService` to obtain its current contents and SHA-256 `base_sha256` revision (or `None` if absent).
  - Splices the bounded structured block strictly inside `<!-- goat:proactive-activity:start -->` .. `<!-- goat:proactive-activity:end -->` (max `12` active rows in `## Current Activity`, max `20` dated rows in `## Recent Activity History`, max `3,000` chars total), asserting byte-for-byte preservation of all user-authored text outside the fence.
  - Commits through **`MemoryService`'s CAS write path** (`expected_sha256` / `write_file_v2` conflict check in `crates/goat2-host-memory/src/memory/service.rs:200-220`), retrying read-modify-CAS up to 3 times on concurrent user/sync edits and logging `conflict_skipped` rather than clobbering user edits.
- **Required Concurrency & Adversarial Tests**: concurrent user edit during harvest triggers CAS retry without clobbering user text; `memoryEnabled = false` and `exclude_shared_memory = true` suppress all memory writes; adversarial prompt-injection payloads inside GitHub PR titles, review comments, agent answers, and Slack/Discord messages NEVER appear in `projects/<slug>.md` or FTS5 search results.

### 3.6 Pool Brain Fence, Failover Deduplication, Scheduling & Quiet Hours (P1-5)
- **Immediate Write-Fence Verification (`pool_brain`)**:
  - Before starting a harvest/emit: calls `pool_brain::output_allowed(host, &main_bot_thread).await`. If refused (`pool_not_primary`), skips silently and logs `pool_not_primary`.
  - Immediately before **every** side effect (inserting a briefing, calling `MemoryService` CAS write, emitting `ChannelAttentionEvent` / `Doorbell`, or dispatching a confirmed draft): re-checks **`pool_brain::output_still_valid(host, &main_bot_thread)`** so a permit that expired mid-harvest or during a failover cannot land duplicate side effects!
- **Pre-Emit Fence-Bound Claim & Fail-Closed Pool Takeover (Zero Duplicate Briefings Across Failover)**:
  - Before emitting ANY briefing/nudge (never *after* emit!), the engine acquires a **durable pre-emit claim**:
    1. In single-machine mode: inserts `(firing_id, status='claimed', claimed_at_ms)` into local `proactive_briefings` / `proactive_dedup_ledger` inside an atomic SQLite transaction under `output_still_valid`.
    2. In Pool mode (`pool_on == true`): commits a fence-bound claim record (`firing_id`, `cause_keys`, `fence_epoch`, `machine_id`, `state='claimed'`, retained for a **30-day horizon** — not a tiny 200-item ring!) into the shared replicated Pool claim log (`<dataDir>/memory/bots/<main_bot_id>/proactive-claims.json` via `MemoryService` CAS + `pool_sync` replication) **BEFORE** delivering any notification/briefing, and re-verifies `pool_brain::output_still_valid` immediately after the claim lands!
    3. **Fail-closed takeover**: If a primary crashes or partitions after claiming `firing_id` (or if a stand-in sees `failback_pending` / unconfirmed brain fence / already-claimed `firing_id` or `cause_key` within the 30-day retention horizon), the new brain treats that firing/cause as **already claimed** (strict at-most-once — zero duplicate spam on failover!).
  - Required tests: primary crash after claim before emit does not duplicate on takeover; expired `output_still_valid` aborts side effects cleanly; 30-day retention keeps prior `cause_key`s deduplicated beyond 200 items; concurrent manual `RunNow` clicks serialize via `firing_id` + single-flight `tokio::sync::Mutex<()>`.
- **Scheduler, Quiet Hours & Idle Behavior**:
  - **0 Hz when disabled or paused indefinitely**: parks purely on `wake.notified().await` (zero wakeups, zero timers).
  - **Sleep-guarded arming when enabled**: computes exact `next_morning_briefing_ms` using **`jiff::tz::TimeZone`** (full IANA+DST) + deterministic `0..120s` stagger on `:00` slots; sleeps `min(delta, 30s)` solely to survive macOS `CLOCK_UPTIME_RAW` sleep drift (matching `thread_actions/timers.rs:562`) with **0 DB queries, 0 network calls, and 0 tokens** on intermediate wakeups until `now >= next_due`.
  - **Half-period catch-up grace**: on wake/start, `lateness <= clamp(period / 2, 2m, 2h)` fires once; `lateness > grace` skips without burst and logs `missed_beyond_grace`.
  - **Event-driven Contextual Nudge coalescer**: subscribes asynchronously to `Host::cards_tx()` (never touching `publish_order` locks), coalesces over a `15s` batch window, enforces `nudge_cooldown_minutes` (default `30m`), folds quiet-hour events (`is_muted_by_quiet_hours`) into `status = 'deferred'` for the next Morning Briefing, and enforces **Silent-When-Unchanged (0 tokens, 0 bubbles, 0 pushes, 0 badges)**.

### 3.7 Settings, `SETTINGS_ACCESS`, Parity & Dual UI (Web/Desktop + Mobile)
- `ProactiveBotSettings` (`proactiveBot`) added to both `crates/goat2-contracts/src/settings.rs` (`HostSettings`) and `packages/contracts/src/settings.ts` (`ServerSettings` / `ServerSettingsPatch`), classified **`person`** in:
  1. `packages/contracts/src/agentSurface/settingsAccess.ts` (+ `settingsAccess.test.ts`)
  2. `crates/goat2-host-ports/src/control/settings.rs` (`PERSON_ONLY_KEYS`: 29 → 30, `ALL_KNOWN_KEYS`: 49 → 50, `ALL_SETTING_DESCRIPTORS`: 49 → 50)
  3. `crates/goat2-host/tests/mcp_control_extended.rs` (`PERSON_ONLY_SETTINGS`: 29 → 30)
- `scripts/surface-parity.json`: wire `client:proactive_action` and `host:proactive_changed` across `@goat2/client`, `web`, `desktop`, `hosted`, and `mobile` so `pnpm check:parity` passes with **zero** new `tracked` baseline exceptions!
- **UI Design System (`DESIGN.md` & `$dev-design`)**:
  - Pure monochrome ink primaries (`--fg-primary` / `--fg-on-primary`), `--signal-needs` ONLY for live unread dots and links, zero side-accent bars (`border-s-2` / `border-l-`), zero gradients, zero `sparkles` icon slop, zero em-dashes in mobile UI strings, `>= 12px` typography floor.
  - **Web/Desktop**: `ProactiveBriefingCard` (above composer in `BotChat.tsx`) + `ProactiveDraftModal` (editable human confirmation computing `approvedTextSha256`) + `BotInspector.tsx` `Activity` section + `ProactiveBotCard` in `BotsChannelsSettingsPage.tsx` (`720px` single-column stack) + fake-host scenes.
  - **Mobile**: `MobileProactiveBriefingCard` (top slot in `GoatBotScreen.tsx`, `min-h-[44px]` targets, editable draft sheet) + `MobileProactiveBotSection` in `SettingsGoatBotRouteScreen.tsx` + zero React Compiler bailouts (`reactCompilerCoverage.test.ts`) + zero `colorClassCoverage.test.ts` violations.
  - **9-Locale i18n**: Synced across `en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh` in both Web (`pnpm check:i18n`) and Mobile (`catalogs.test.ts` with Korean `프로바이더`/`분기` terminology and zero em-dashes).

### 3.8 Amendment 2026-12-23: the main bot manages its channels

This replaces what the sections above say about who can change the watched channels and which connections are read. Details,
threat model and proofs are in [the channel management devlog](https://github.com/goat-si/goat/blob/1ad71be510c6b7b8072777bd2a71d084daf40bd5/docs/design/devlog/2026-12-23-proactive-channel-management.md).

- **Who can change them (3.2).** `proactiveBot` stays person-only in `SETTINGS_ACCESS` and `environment.settings_update` still refuses it.
  One MCP tool, `bot.proactive_update`, writes to it for the person: only in the main bot's own chat, in a run made entirely of the
  person's own unedited messages, checked again right before saving. It adds, removes, mutes and unmutes Slack and Discord channels.
  Sending drafts and the Discord token stay out of reach of every tool.
- **First channels.** When Slack or Discord is connected and nobody has chosen channels, the host picks up to 5 public channels the bot
  can already read, without a model, and says so in one chat message.
- **Which connections are read (3.4, source C).** Each channel is read through the connected account it was added on. The Discord token
  of Settings is one connection among them.
- **Unchanged.** Watching never allows posting. A draft reply still needs a person's click, nonce and text hash.

---

## 4. Multi-Cycle PABCD Implementation Roadmap

| Cycle | Focus | Key Deliverables & Verification Gate |
|---|---|---|
| **Cycle 1 (Current)** | **Docs-First Research + PRD + A-Gate** | Clean-room research + codebase audit + measured ratchet headroom + this revised PRD + devlog + independent A-Gate review. |
| **Cycle 2** | **Contracts, Settings Access, Phone Policy, Parity & `@goat2/client`** | `crates/goat2-contracts/src/proactive.rs`, `HostSettings.proactive_bot`, `ClientFrame::ProactiveAction`, `HostFrame::ProactiveChanged`, `ts-rs` bless, TS `ServerSettings` + `SETTINGS_ACCESS` (`person`), Rust `PERSON_ONLY_KEYS` (+ `mcp_control_extended.rs`), `phone_policy.rs`, `packages/goat2-client/src/proactive/`, `scripts/surface-parity.json`. Gate: `cargo test -p goat2-contracts`, `cargo test -p goat2-host --test mcp_control_extended`, `pnpm -r typecheck`, `pnpm check:parity`. |
| **Cycle 3** | **3-Source Harvesters, Discord Passive Adapter & CAS Memory Sync** | `crates/goat2-host-channels/src/discord_passive/` (REST v10 watermark reader + confirmed reply + wiremock tests), `crates/goat2-host-forge` conditional REST incremental PR/issue feed + watch fingerprints, `crates/goat2-host-bot/src/bot/proactive/` (`store.rs`, `harvester.rs`, `memory_sync.rs` via `MemoryService` CAS, `drafts.rs` with async Slack outbox reconciliation). Gate: unit + integration tests covering pagination, tie-breakers, cursor reset, same-SHA checks/reviews, untrusted isolation, CAS retry, revocation, and one-shot spent-send recovery. |
| **Cycle 4** | **Proactive Engine, Scheduler, Pool Checkpoint & WS Wiring** | `engine.rs`, `scheduler.rs`, `checkpoint.rs` (0-Hz idle / sleep-guarded armed, `jiff` IANA+DST, half-period catch-up, 15s event coalescer, quiet-hour folding, snooze/dedup state machine, Pool `output_allowed` + `output_still_valid` + replicated checkpoint, Doorbell/Attention), thin `BotRuntime` + `goat2-host-ws` dispatch. Gate: `cargo test -p goat2-host-bot`, `cargo test -p goat2-host-ws`, `cargo test -p goat2-host`, `cargo check --workspace --all-targets --locked`, `pnpm check:ratchets` (`host-core-src-lines <= 119680`). |
| **Cycle 5** | **Web/Desktop & Mobile UI + 9-Locale i18n + Fake Host** | `ProactiveBriefingCard`, `ProactiveDraftModal`, `ProactiveBotCard`, `BotInspector` section, `MobileProactiveBriefingCard`, `MobileProactiveBotSection`, fake-host scenes, 9-locale Web & Mobile translations. Gate: `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm check:parity`, Web Vitest, Mobile Vitest (`reactCompilerCoverage`, `colorClassCoverage`, `catalogs`). |
| **Cycle 6** | **Signal/UX Hardening, Real Captures, C-Gate & Ready PR** | Signal/UX hardening pass, Light/Dark Playwright captures, `GOAT Dev iPhone` Hermes paired E2E capture (`mobile-paired-e2e.ts`), `node scripts/check-discipline.ts origin/goat2 HEAD`, independent C-Gate review (max 2 rounds, P0/P1 blocking), open Ready PR targeting `goat2`, upload screenshots, `pull_request.link`, **DO NOT MERGE**. |
