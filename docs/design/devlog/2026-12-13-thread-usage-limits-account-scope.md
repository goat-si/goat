# 2026-12-13 Thread Usage Limits Account Scope

## Problem

Owner bug report (with screenshot of the thread right-panel Usage limits pill & popover, e.g. `76% 7d` -> `"Usage limits: Gemini Models / Claude and GPT models"`):
> Even when a thread belongs to a different/secondary account (`providerInstanceId` / account profile), the thread's Usage limits badge & popover still shows the primary/main account's usage limits instead of that thread's own account/provider instance.

## Base Commit & Work Class

- Base SHA: `6deac2c68d` (`origin/goat2`)
- Work class: **C3** (shared Web/Desktop thread telemetry & composer usage selectors + ACP engine usage isolation guards)
- Merge Freeze posture: Ready PR against `goat2`, 0 `ci:*` labels, `merge=false`.

## Root-Cause Audit (Separated by Local vs Remote Paths)

### A. Remote Pen 2 Peer Threads & Bots (`card.machine != null`)
1. **`apps/web/src/details/V1ThreadDetailsPopover.tsx` (`StartedThreadTelemetryActive`)**:
   - Always reads local `useProviderEntries()` and `useProviderFeed()`, completely ignoring `card.machine`.
   - For any remote thread (`card.machine != null`) whose `providerInstanceId` matches a local instance (e.g. `"antigravity"`, `"codex"`), it displays the **local host's primary account** quota (`76% 7d`) instead of the remote machine's account quota from `subscribe_fleet_usage`.
   - Also passes no account/machine context label to `QuotaTelemetryCapsule` (`apps/web/src/components/chat/ThreadDetailsTelemetry.tsx`).
2. **`apps/web/src/agents/useProviderUsage.ts`, `apps/web/src/app/BotChat.tsx:426`, `apps/web/src/threads/thread-mode/ThreadColumn.tsx:259, 813`**:
   - `useProviderUsage(selection)` always reads local `useProviderEntries()` and local `useProviderFeed()`.
   - `BotChat.tsx:426` calls `useProviderUsage(modelSelection)` even when `bot.card?.machine` is remote, leaking local primary quota banners onto remote bots.
   - `ThreadColumn.tsx:813` passed `providerUsage={card?.machine ? null : undefined}` (bypassing `usage` for local drafts/switches and passing `undefined` on remote new-thread drafts).
3. **`apps/web/src/composer/V1ThreadComposer.tsx:91, 208-237`**:
   - `useActiveThreadEngineMeta` looked up `cards[rawThreadId]` while remote cards are keyed by `threadKey(card.id, card.machine)`, so remote cards missed or collided with a local twin.
   - `activeProviderEntry` fell back from exact `entry.instanceId === activeInstanceId` to bare `entry.driver === props.providerDriver` (primary account), and `liveUsageSource` read `activeProviderEntry.usage` from that fallback.

### B. Local Secondary Account Paths
1. **`crates/goat2-engine-acp/src/agents/antigravity.rs:574` + `crates/goat2-engine-acp/src/usage_antigravity.rs:414`**:
   - When `Antigravity` has `launch: None`, `with_target` constructs an extra instance (`extra_instance = true`, `storage = IsolatedProfile`) with `launch: None`, whose `profile_key()` is empty (`""`).
   - `usage_antigravity.rs:414-420` converts empty `profile` to `profile_opt = None` and runs **unscoped** `agy usage --json` (and without `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`), reading the **primary/system account's** quota and recording it under the secondary `instance_id` (unlike `probe_antigravity_login_status`, which already refuses an empty profile).
   - Also if custom `config.launch.env` overrides env keys, `usage_antigravity.rs` and `probe_antigravity.rs` should explicitly enforce `AGY_CLI_FORCE_FILE_TOKEN_STORAGE="1"`, `AGY_ACP_FORCE_FILE_STORAGE="1"`, and `GEMINI_HOME=<profile>` for `IsolatedProfile`.
2. **`apps/web/src/app/BotChat.tsx:287`**:
   - `const modelSelection = bot.card?.engine.modelSelection ?? DEFAULT_SELECTION;` ignores `s.state.bots[bot.botId]?.defaultModelSelection`, so an unstarted/loading bot configured on a secondary account queries `useProviderUsage({ instanceId: "codex", ... })` — the primary Codex account.
3. **`crates/goat2-engine-acp/src/usage_grok.rs:94, 415` & `probe_grok.rs:556`** (hardening):
   - Uses `instance_environment` (ignoring `command.env_remove`, leaving inherited `GROK_HOME`/`GROK_AUTH`/`OCX_*` unscrubbed) instead of `command_environments`, and `resolve_grok_home` falls back to `$HOME/.grok` even for secondary instances (`instance_id != "grok"`).

### C. Audited Clean / Out-of-Scope Notes
- **Host storage & wire (`crates/goat2-host-engines`, `crates/goat2-host-mesh`, `crates/goat2-host-ports`, `crates/goat2-thread-store`)**: Confirmed per-instance keying and isolation across `Providers`, `FleetProviderUsage`, and `ProviderSwitched`/`ThreadChanged` folds. Add host regression tests for multi-account isolation.
- **`crates/goat2-host-core/src/`**: Zero production edits (net lines `<= 0`).
- **Mobile (`apps/mobile/`)**: Mobile does **not** render the Web/Desktop right-panel `ThreadDetailsTelemetryStrip` usage pill/popover. Note from Dual A-Gate: Mobile's `/usage-limits` slash command (`ThreadComposer.tsx:254-273`, `ThreadDetailScreen.tsx:907-916`) still calls `collectProviderUsageLimits` against the paired host's `serverConfig.providers` when `isRemoteMachineThread(selectedThread)` is true; tracked as a separate Mobile follow-up (keeps this PR free of Mobile runtime changes).

## Dual A-Gate Audit Log

- **Reviewer 1 (`codex / anthropic/claude-opus-5-5`, `thr_7436fac668f924004f7bc3dcd2a27353`)**: `REQUEST_CHANGES` -> Addressed all P1/P2s:
  - Separated local vs remote root causes clearly; will drive Antigravity RED -> GREEN test through `Antigravity::with_target` with `launch: None`.
  - Local threads keep `providerUsageToV1Limits` + `resolveThreadDetailsLimits` passed only `[ownProvider]`; remote threads map `FleetProviderUsage.usage.windows` directly via `mapProviderUsageWindowToV1` without inventing synthetic `probe.checkedAt`.
  - Remote feed states handle `supported === false` / `refusal !== null` (fail closed), offline machines (do not present offline reading as live in popover; mark stale in `useProviderUsage`), and brief reconnects cleanly.
- **Reviewer 2 (`antigravity / gemini-4-neon`, `thr_ce175d03209a53bf2103e1e0b29c7724`)**: `REQUEST_CHANGES` -> Addressed all P1/P2s:
  - Pass `providerUsage={usage}` directly from `ThreadColumn.tsx:813` and `providerUsage={providerUsage}` from `BotChat.tsx:863`; guard `V1ThreadComposer` auto usage with `props.folderDropRemote === true || activeEngineMeta.isRemote` and exact instance match (never bare `driver`).
  - Use exact env var names `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` and `AGY_ACP_FORCE_FILE_STORAGE` with `env.insert(...)` (never `assert!`).
  - In `useProviderUsage(selection, machine)`: call `useFleetUsageFeed(machine != null)` unconditionally, isolate remote `unavailable`/`stale` strictly from `fleetUsage` (never local `useProviderFeed()`), keep sub-hook boundary for React Compiler 0 bailouts, and key `useFleetUsageFeed` state by `{ client, value }` so `enabled` toggles never flash stale `live: true` state.
  - Fix `BotChat.tsx:287` to fall back to `botProfile?.defaultModelSelection` before `DEFAULT_SELECTION`.
  - Use privacy-safe `accountLabel` (`displayName` -> host-masked `usage.accountLabel` -> `instanceId`, never raw `probe.auth.email`), reject any `usage.status !== undefined`, keep `ThreadDetailsSection` title `"Usage limits"`, and align `probe_grok.rs:556` with `command_environments(&command)`.

## Implementation Plan (Post A-Gate)

1. **`apps/web/src/usage/useFleetUsageFeed.ts`**: Add `enabled = true` parameter, use `useOptionalHostClient()`, guard `typeof client?.watchFleetUsage === "function"`, and key state by `{ client, value }` (cleared on unsubscribe).
2. **`apps/web/src/details/threadDetailsQuota.ts` + `V1ThreadDetailsPopover.tsx` + `ThreadDetailsTelemetry.tsx`**:
   - Pure `resolveThreadDetailsQuota` handling local (`!card.machine`, exact instance via `[own]` -> `resolveThreadDetailsLimits`) and remote (`card.machine != null`, exact `(machine.nodeId, instanceId)` from `fleetUsage` via `mapProviderUsageWindowToV1`, never reading local entries).
   - Privacy-safe `accountLabel` rendered in `QuotaTelemetryCapsule` popover header & `aria-label` when multi-account / non-default instance / remote machine.
3. **`apps/web/src/agents/useProviderUsage.ts` + `BotChat.tsx` + `ThreadColumn.tsx` + `V1ThreadComposer.tsx`**:
   - `useProviderUsage(selection, machine?: MachineRef | null)` with React Compiler-safe sub-hook `useUsageSource` and strict remote vs local feed isolation.
   - `BotChat.tsx`: use `bot.card?.engine.modelSelection ?? profileSelection ?? DEFAULT_SELECTION`, pass `bot.card?.machine ?? null` to `useProviderUsage`, and pass `providerUsage={providerUsage}` to `V1ThreadComposer`.
   - `ThreadColumn.tsx`: pass `(card ? card.machine : newTarget.machine) ?? null` to `useProviderUsage`, pass `usage` to `StatusBanners` and `providerUsage={usage}` to `V1ThreadComposer`.
   - `V1ThreadComposer.tsx`: decouple `liveUsageSource` from driver fallback, guard with `props.folderDropRemote === true || activeEngineMeta.isRemote`.
4. **`crates/goat2-engine-acp/src/usage_antigravity.rs`, `probe_antigravity.rs`, `usage_grok.rs`, `probe_grok.rs`**:
   - Fail closed in `probe_antigravity_usage` when `storage == IsolatedProfile && profile.as_os_str().is_empty()`, and explicitly insert `AGY_CLI_FORCE_FILE_TOKEN_STORAGE="1"`, `AGY_ACP_FORCE_FILE_STORAGE="1"`, and `GEMINI_HOME=<profile>` for `IsolatedProfile` in both `usage_antigravity.rs` and `probe_antigravity.rs`.
   - Use `command_environments(&command)` in `probe_grok_usage` and `check_grok_provider_status`, and disallow `$HOME/.grok` fallback for non-default `instance_id != "grok"`.
5. **RED -> GREEN Regression Tests + Full Gates + Dual C-Gate + Light/Dark Screenshots**.

## Verification Log

- **Rust (`crates/goat2-engine-acp`, `crates/goat2-host-engines`):**
  - `cargo fmt --check` — PASS
  - `cargo clippy -p goat2-engine-acp -p goat2-host-engines --all-targets -- -D warnings` — PASS (0 warnings)
  - `cargo test -p goat2-engine-acp --lib -- usage_antigravity usage_grok probe::antigravity probe_grok` — PASS (27/27 passed; includes RED -> GREEN `probe_antigravity_usage_fails_closed_for_launchless_extra_instance_via_with_target`, `probe_antigravity_usage_enforces_isolated_storage_env_over_launch_overrides`, `secondary_grok_instance_never_falls_back_to_default_home`)
  - `cargo test -p goat2-host-engines --lib` — PASS (204/204 passed; includes `wire_usage_and_forget_usage_stay_isolated_per_provider_instance`)
  - `crates/goat2-host-core/src/` net production lines vs `origin/goat2`: `0` (`<= 0`)
  - `target/debug/deps/*.dSYM` count: `0`
  - `NOT RUN:` full `cargo test --workspace` (scoped to touched crates `goat2-engine-acp` and `goat2-host-engines`). Note: untouched `agents::antigravity_sign_in::tests::code_login_rejects_huge_no_newline_stdout_boundedly` timed out on this host during an exploratory run; unrelated to usage isolation edits.
- **Web / TypeScript / Hygiene:**
  - `pnpm typecheck` (monorepo) — PASS
  - `pnpm lint:oxlint` — PASS (0 warnings, 0 errors across 12,139 files)
  - `pnpm check:i18n` — PASS (9 languages, 10,577 keys, 0 missing, 0 hard-coded UI text)
  - `python3 scripts/check-layers.py --manifests` — PASS (65 crates, 0 violations)
  - `pnpm check:ratchets` — PASS (0 regressions; React Compiler 0 bailouts, 0 non-null assertions, 0 native title tooltips, 0 files over 1000 lines, 0 frontend layer violations)
  - `pnpm --dir apps/web build && node apps/web/scripts/check-entry-bundle.mjs` — PASS (entry JS `1,417,035 B` gzip; max first-frame JS `2,912,686 B` gzip `< 2,960,000 B`)
  - Web unit + compiled unit tests (`threadDetailsQuota.test.ts`, `ThreadDetailsTelemetry.test.tsx`, `V1ThreadComposerUsage.test.tsx`, `V1ThreadComposer.test.tsx`, `useProviderUsage.test.tsx`, `BotChatUsageIsolation.test.tsx`, `remoteThreadComposer.component.test.tsx`) — PASS (all passing in `unit` and `unit-compiled`)
  - Web Chromium browser tests (`V1ThreadDetailsPopover.browser.test.tsx` 25/25, `ThreadDetailsTelemetry.browser.test.tsx` 2/2, `ThreadDetailsQuotaPopover.browser.test.tsx` 2/2 Light & Dark screenshots) — PASS (29/29)
- **Visual Proof:**
  - Captured and visually inspected real Chromium Light & Dark screenshots (`ThreadDetailsQuotaPopover.browser.test.tsx`) verifying secondary account `"Work Google"` renders `90% 7d` and its open Usage limits popover (`Gemini Models · Weekly 94% left`, `Claude and GPT models · Weekly 90% left`) with zero leakage from primary `"Primary Google"` (`76%`).
- **Dual C-Gate (commit `134f8dd338c2c001015a5ee458c0f25ce342ad9b`):**
  - **Reviewer C1 (`codex / anthropic/claude-opus-5-5`, `thr_65f7c733219348579a661f40f60489ea`)**: **APPROVE** (0 P0/P1; independently ran 190 test files / 1,308 web tests — all passing).
  - **Reviewer C2 (`antigravity / gemini-4-neon`, `thr_276cee6d8cf54ddfaea8a4130beb5fbf`)**: **APPROVE** (0 P0/P1).
  - **Fix-forward P2/P3 notes tracked for future slices:**
    - `resolveThreadDetailsQuota` keeps the last online remote `FleetMachineUsage` row across brief host WebSocket reconnects (`fleetUsage.live === false`) for zero-flicker streaming stability, while `useProviderUsage` marks it stale; consider adding an explicit stale cue in the popover when `!fleetUsage.live`.
    - `V1ThreadComposer`'s internal `useActiveThreadEngineMeta` still indexes `state.cards` by raw `threadId`; harmless for usage today because both live callers (`ThreadColumn`, `BotChat`) pass `providerUsage` and `folderDropRemote` explicitly, and worth keying by `threadKey` in a follow-up.
    - Mobile `/usage-limits` slash command when `isRemoteMachineThread(selectedThread)` is true remains tracked as a separate Mobile follow-up.
