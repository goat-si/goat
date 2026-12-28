# Track C-1: Web cross-provider UX parity (capability-driven controls)

## Goal
Remove five hardcoded driver-specific branches and capability bugs in `@goat2/client` and `@goat2/web` so runtime mode selection, steering/force-stop controls, unfinished `todo_list` banners, `autoReview` badges, and context window fallbacks are driven neutrally by host/provider capabilities across Codex, Claude, Antigravity, Aside, OpenCode, and ACP registry drivers.

## Baseline & Audit Evidence
- Base commit: `8d6554eaa59b62c1da1026d3e63ea880f4d02933` (`goat2`, 2026-12-29)
- Audited findings on baseline (inferred from reading code, confirmed red-first with Vitest):
  1. `apps/web/src/composer/providerExecutionModes.ts:81-94`: `resolveProviderSupportedRuntimeModes` looked for `providerEntry.supportedRuntimeModes` and `providerEntry.probe.supportedRuntimeModes`, missing the canonical contract field `providerEntry.capabilityManifest?.supportedRuntimeModes` (`packages/contracts-rs/src/generated/ProviderCapabilityManifest.ts:9`). Aside and ACP registry drivers fell through to the static map.
  2. `packages/goat2-client/src/followUpMode.ts:21-40` & `apps/web/src/host/followUpMode.ts:9-27`: `followUpModeOf` and `followUpSendButtonLabels` ignored `card.canPromoteToSteer` and provider steering capabilities. Meanwhile `apps/web/src/threads/thread-mode/useThreadRunControls.ts:101`, `apps/web/src/threads/usePersistentComposerStop.ts:109`, `apps/web/src/app/BotChat.tsx:805`, and `apps/web/src/agents/AgentDetail.tsx:221` all hardcoded `cloud: false, forceStopSupported: false`, diverging from Mobile's `crates/goat2-client-core/src/thread_control/turn_state.rs:101-107`.
  3. `apps/web/src/composer/threadComposerBanners.ts:210-224`: `deriveComposerTasksPresentation` hardcoded three `!== "claudeAgent"` checks when persisting settled unfinished `todo_list` banners across turns.
  4. `apps/web/src/timeline/toolRowDecorations.ts:181`: `extractToolRowDecoration` gated `autoReview` extraction on `ref?.driver === "antigravity"`.
  5. `apps/web/src/threads/contextWindowCatalog.ts:29-30`: `resolveContextWindowFallbackMaxTokens` hardcoded `provider?.driver !== "antigravity"` and `model?.slug === "gemini-4-neon" ? 950_000 : null` instead of reading `model.capabilities.contextWindowTokens` / `provider.capabilityManifest.maxContextWindowTokens`.

## Decisions
- **Runtime mode priority** (this lane, 2026-12-29): `explicit prop` > `providerEntry.capabilityManifest.supportedRuntimeModes` > legacy `providerEntry.supportedRuntimeModes` / `providerEntry.probe.supportedRuntimeModes` > static driver matrix > `undefined`.
- **Live steering precedence** (Opus 5.6 Round 1 P1-2, 2026-12-29): Use `(card?.canPromoteToSteer ?? options.canPromoteToSteer) === false` in both `@goat2/client` and `@goat2/web` so the host's live session answer (`card.canPromoteToSteer: true`, e.g. Antigravity 1.5+) overrides static factory capabilities (`supportsActiveSteering: false`), while still falling back to static capabilities when the host omits the field.
- **ACP registry driver normalization** (Opus 5.6 Round 1 P1-1, 2026-12-29): Normalize `{ acpRegistry: { agentId } }` to `"acpRegistry"` in `threadComposerBanners.ts` so `run.started.engineRef.driver` matches `ServerProviderEntry.driver`; distinct ACP agents remain isolated by `providerInstanceId`, `lastSwitchIndex`, and `providerThreadId`.
- **Capability-driven Force stop** (this lane, 2026-12-29): Centralize `resolveRunStopCapabilities` and `deriveHostRunStop` in `apps/web/src/threads/usePersistentComposerStop.ts` matching Mobile's `turn_state.rs::force_stop_supported` (`!cloud && (!isOpenCode || ownsProcess === true)`), and wire local-only `orchestration_change` `force_stop` in `useThreadRunControls.ts` and `BotChat.tsx` (using remote-aware `contextProvider` in `BotChat.tsx`). Guard unresponsive OpenCode/non-actionable banner copy in `apps/web/src/composer/runStopBannerItem.ts` whenever `!canForceStop`.
- **Context window manifest fallback scoping** (Opus 5.6 Round 1 P2-2, 2026-12-29): Return `model.capabilities.contextWindowTokens` when present; fall back to `provider.capabilityManifest.maxContextWindowTokens` only when the model descriptor is absent (unlisted/custom or single-model catalog) so a listed model omitting its own window in a multi-model catalog never borrows another model's larger limit.
- **Scope boundary**: TS-only (`apps/web/src` and `packages/goat2-client/src`); no Rust crates and no sibling-lane files (`AsideDetailsFields.tsx`, `AgentApprovalsSection.tsx`, `settingsAccess.ts`) were modified.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/track-c-web-cross-provider-ux-parity` | Track C-1 implementation lane | TS-only Web + `@goat2/client` cross-provider capability parity | `fc048c89b179947ef490f2a909a796212f172b22` (pre-devlog code tip, 2026-12-29) |

## Verification Proofs
All checks below were observed directly on the current implementation (`fc048c89b179947ef490f2a909a796212f172b22`):

- **Red-first Vitest (before fixes on base `8d6554eaa5`)**:
  - `pnpm --filter @goat2/client test -- src/followUpMode.test.ts` -> failed (`1 failed | 4 passed`) on `canPromoteToSteer: false` returning `"steer"`.
  - `pnpm --filter @goat2/web test -- src/composer/providerExecutionModes.test.ts src/host/followUpMode.test.ts src/composer/threadComposerBanners.test.ts src/timeline/toolRowDecorations.test.ts src/threads/contextWindowCatalog.test.ts` -> failed (`5 failed`, `6 failed | 24 passed`) across all five capability assertions.
  - `pnpm --filter @goat2/web test -- src/threads/thread-mode/useThreadRunControls.test.ts` -> failed (`1 failed`) on hardcoded `forceStopSupported: false`.
- **Green Vitest (on `fc048c89b1`)**:
  - `pnpm --filter @goat2/client test -- src/followUpMode.test.ts src/clientRulesGolden.test.ts` -> exit 0 (`2 passed`, `325 passed`, including all 320 shared golden vectors).
  - `pnpm --filter @goat2/web test -- src/composer/providerExecutionModes.test.ts src/host/followUpMode.test.ts src/threads/thread-mode/useThreadRunControls.test.ts src/composer/threadComposerBanners.test.ts src/timeline/toolRowDecorations.test.ts src/threads/contextWindowCatalog.test.ts src/threadStateSeamParity.test.ts src/composer/ThreadComposerBannerStack.test.tsx src/composer/V1ThreadComposer.test.tsx src/threads/threadStateParity.test.tsx src/agents/AgentDetail.composer.test.tsx src/bot-home/koreanShell.test.tsx` -> exit 0 (`13 passed`, `84 passed`, including `unit-compiled` for `V1ThreadComposer.test.tsx`).
- **Typecheck (on `fc048c89b1`)**:
  - `pnpm --filter @goat2/client typecheck` -> exit 0.
  - `pnpm --filter @goat2/web typecheck` -> exit 0.
- **Static & parity gates (on `fc048c89b1`)**:
  - `pnpm check:i18n` -> exit 0 (`9 languages, 16974 keys, 0 missing keys, 0 problems, 0 new hard-coded UI text`).
  - `pnpm check:parity` -> exit 0 (`surface parity: 0 finding(s); client parity pairs: 80 pairs, 65 with shared golden vectors; 0 finding(s)`).
  - `pnpm check:ratchets` -> exit 0 (0 regressions; `BotChat.tsx` at 994 lines <= 1000; `ThreadColumn.tsx` 0 React Compiler bailouts).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`).
- **Pre-PR Independent Cross-Model Review (`codex`, `anthropic/claude-opus-5-6`, `reasoningEffort: "high"`)**:
  - Round 1 on `6f6bdd2281`: `CHANGES_REQUESTED` (2 P1s: ACP registry driver normalization in `threadComposerBanners.ts` and live `card.canPromoteToSteer` precedence in `followUpMode.ts`; plus P2/P3 recommendations).
  - Round 2 on `fc048c89b1`: `APPROVED` (0 P0/P1 blockers; P1-1, P1-2, P2-1, P3-1 confirmed resolved; scope confirmed TS-only).

`NOT RUN:` Full Playwright browser E2E matrix (`apps/web/**/*.browser.test.tsx`), full monorepo `pnpm -r test`, and Rust `cargo test` (no Rust crates modified; PR fast CI covers workspace checks).

## Open Gaps (Fix-Forward P2/P3 from Opus 5.6 Round 2)
1. **P2 — `ContextUsageRing.tsx:108` auto-compaction inference**: Treating any positive `fallbackMaxTokens` as `compactsAutomatically: true` was previously scoped to one Antigravity model and now applies to any model with a catalog context window; decouple in a follow-up so `compactsAutomatically` relies on explicit usage/capability signals.
2. **P2 — `BotChat.tsx:311-312` & `:905-907` remote bot catalog lookup**: Pass `bot.card?.machine ? machineProviders.entries : providerEntries` to `resolveContextWindowFallbackMaxTokens`, `resolveContextWindowModelDisplayName`, and `V1ThreadComposerBannerStack` for remote bots.
3. **P2 — `contextWindowCatalog.ts:44` unlisted model manifest fallback**: Re-evaluate whether unlisted models should return `null` rather than `provider.capabilityManifest.maxContextWindowTokens` once all providers advertise per-model windows.
4. **P3 — Parity docs & shared golden vectors**: Update `scripts/client-parity-pairs.json:349` note and add blocked-steer vectors to `crates/goat2-client-core/tests/fixtures/client-rules.json` (and align Rust `turn_state.rs:207-210` live-host precedence) in a cross-language follow-up.
5. **P3 — Pending force-stop feedback & local-only comment nuance**: Surface a subtle notice when `orchestration_change` `force_stop` returns `status: "pending"`, and refine the local-only comment to note `orchestration_change` currently dispatches `force_stop_local`.
