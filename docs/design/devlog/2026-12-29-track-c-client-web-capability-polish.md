# Track C-4: Pure TS/Web Capability-Driven Projection & Auto-Compact Parity

## Goal
Eliminate remaining hardcoded single-driver checks (`driver === "claudeAgent"`, stale 2-driver folder checks, incomplete driver prefix tables, missing `aside` / `acpRegistry` / `claudeCloud` / `devinCloud` / `fx` usage ledger and icon projections) across `@goat2/client`, `@goat2/usage-model`, and disjoint `apps/web` surfaces, replacing them with capability-manifest and descriptor-driven helpers backed by red-first Vitest tests.

## Baseline & Audit Evidence
- **Base commit**: `5fdcd83582` (`origin/goat2`, 2026-12-29).
- **Audit findings (observed from code and Rust host sources at `5fdcd83582`)**:
  1. `apps/web/src/threads/ContextUsageRing.tsx:179` and `apps/web/src/providers/ProviderDetailsSection.tsx:113` duplicated inline `driver === "claudeAgent"` checks for auto-compact window configuration instead of reading a shared helper that also unlocks any entry advertising `autoCompactWindow` or its config key.
  2. `apps/web/src/threads/thread-mode/ThreadColumn.tsx:676` restricted additional workspace folders to `codex` and `claudeAgent`, diverging from Rust `crates/goat2-host-core/src/core/commands/thread_change.rs:15-20` (`takes_additional_workspace_roots`, which supports 7 drivers: `codex`, `claudeAgent`, `antigravity`, `acpRegistry`, `muse`, `opencode`, `aside`).
  3. `apps/web/src/threads/thread-mode/ThreadColumn.tsx:665,852` did not consult live provider fork capabilities (native `canForkThread`/`supportsFork` or portable full-thread handoff matching `crates/goat2-host-ports/src/core/fork/source.rs:40-44`).
  4. `packages/goat2-client/src/providerManifest.ts:26-55` diverged from Rust `crates/goat2-host-engines/src/providers/capability_manifest.rs:16-141` on legacy `resolveProviderLoginState` fallbacks (Cloud IAM classification, `planRequired`, ready-with-unknown-auth, `derive_auth_source` precedence) and `resolveCatalogFreshness` (empty non-ready models).
  5. `packages/goat2-client/src/providerSanitize.ts:235-377` silently discarded `ServerProviderAuth.usesGeminiApi` / `usesStoredGeminiKey`, dropped the entire `capabilityManifest` when `supportedRuntimeModes` was omitted (despite Rust `#[serde(default)]`), stripped unknown open-union `RuntimeMode` strings, and warned on `null` optional `authSource`/`planTier`.
  6. `packages/goat2-client/src/subagents.ts:113-141` (`driverNamedByInstance`) omitted `aside`, `acpRegistry`, `claudeCloud`, and `devinCloud`/`devin` (and misclassified `claude-cloud` as `claudeAgent`). `apps/web/src/state/v2ItemSupport.ts:148-184` duplicated an even smaller driver prefix list and ignored `card.engineRef.driver`.
  7. `packages/goat2-client/src/fleetUpdateRpc.ts:39-45,235-243` omitted newer CLI drivers from `FleetRuntimeKind` and mislabeled `agy`, `omo`, `mhc`, `fx`, `muse`, `claudeAgent`, `acpRegistry`, and `devinCloud`.
  8. `packages/usage-model/src/drivers.ts:78-115` and `packages/usage-model/src/ledger.ts:95-115` omitted `aside`, `fx`, `acpRegistry`/`acp`, `claudeCloud`, and `devinCloud`/`devin` from driver inference, ledger driver mapping, and display labels; `apps/web/src/components/settings/providerDriverMeta.ts` omitted `aside`, causing `asV1DriverKind("aside")` in `apps/web/src/usage/usageData.ts` to fall back to `"acpRegistry"`.
  9. `apps/web/src/providers/view.ts:208,273,278` checked only hardcoded `CLOUD[e.driver]` instead of `capabilities.sessions.executionLocation === "cloud"`; `apps/web/src/providers/ModelChip.tsx:303` split fallback `instanceId` only on `"-"`, missing underscored `acpRegistry_<slug>` IDs; `apps/web/src/threads/thread-mode/useThreadSelectionModes.ts:132` checked only `planMode.supported` without falling back to `capabilityManifest.supportsPlanMode`.

## Decisions
- **Pure TS/Web scope & strict sibling disjointness**: Kept 100% disjoint from `AsideDetailsFields.tsx`, `AgentApprovalsSection.tsx`, `settingsAccess.ts`, `providerExecutionModes.ts`, and `contextWindowCatalog.ts`. Zero Rust or generated contract edits.
- **Portable + native fork predicate**: `supportsProviderFork` mirrors Rust `fork/source.rs` (`capabilityManifest.supportsFork` or `capabilities.threads.canForkThread` or portable full-thread handoff), avoiding false negatives for ACP/Aside/Grok drivers whose native `supportsFork` is `false`.
- **Single source of truth for usage driver labels & inference**: Fixed `packages/usage-model/src/drivers.ts` and `ledger.ts` directly via `@goat2/client`'s `knownProviderDisplayLabel` (backed by a `Map` for prototype-key safety) and `driverNamedByInstance` instead of adding shadow wrappers in `apps/web/src/usage/usageData.ts`. Removed the dead `PROVIDER_DISPLAY_NAMES` fallback in `drivers.ts` and avoided test-only exports.
- **Pre-PR independent cross-model review**: Ran two rounds with `anthropic/claude-opus-5-6` (`high`). Round 1 flagged 1 P1 (test-only `providerDisplayLabel` export + dead `PROVIDER_DISPLAY_NAMES` fallback), 1 P2 (incomplete `derive_auth_source` parity), and 3 P3s (stale `makeProviderSession` cache key + object ACP `engineRef.driver`, import placement in `fleetUpdateRpc.ts`, and non-Claude auto-compact host note). Fixed P1, P2, and P3 #1/#3; Round 2 returned `APPROVE` (0 P0, 0 P1, 0 P2).

## Active Branches/SHAs
| Branch | Scope | Tip SHA (date) |
|---|---|---|
| `feat/track-c-client-web-capability-polish` | Pure TS/Web capability-driven projections & auto-compact parity (`@goat2/client`, `@goat2/usage-model`, disjoint `apps/web`) | `1e3b700568` (code) + devlog commit (2026-12-29) |

## Verification Proofs
All checks executed on exact code commit `1e3b700568` (and re-checked for discipline on final HEAD):
- **Red-first Vitest baseline (observed failing before fixes)**:
  - `packages/goat2-client` (`providerManifest.test.ts`, `subagents.test.ts`, `fleetUpdateRpc.test.ts`): 5 new tests failed red, including prototype-key `"constructor"` check.
  - `packages/usage-model` (`drivers.test.ts`, `ledger.test.ts`): 3 new tests failed red (`aside-2`, `claudeCloud`, `acp`).
  - `apps/web` (`ContextAutoCompact.test.tsx`, `ProviderDetail.autoCompact.test.tsx`, `view.test.ts`, `v2ItemSupport.test.tsx`, `usage.test.tsx`): 6 new tests failed red.
- **Green verification (observed passing after Round 1 review fixes)**:
  - `pnpm --filter @goat2/client typecheck` -> exit 0
  - `pnpm --filter @goat2/usage-model typecheck` -> exit 0
  - `pnpm --filter @goat2/web typecheck` (verified on high-RAM build peer at exact SHA `1e3b70056881d67802079fdf47938db53663cca7`) -> exit 0, 0 errors
  - `pnpm --filter @goat2/client test` (full suite before Round 1 P1 cleanup: 370/370 files, 5,042/5,042 tests) and targeted post-fix run (`providerManifest.test.ts`, `providerSanitize.test.ts`, `subagents.test.ts`, `fleetUpdateRpc.test.ts`: 4/4 files, 31/31 tests) -> exit 0
  - `pnpm --filter @goat2/usage-model test` -> exit 0 (8/8 files, 60/60 tests)
  - `pnpm --filter @goat2/web exec vitest run src/providers/ModelChip.composerLogo.test.tsx src/providers/ModelChip.test.tsx src/threads/ContextAutoCompact.test.tsx src/threads/ContextUsageRing.test.tsx src/providers/ProviderDetail.autoCompact.test.tsx src/providers/view.test.ts src/state/v2ItemSupport.test.tsx src/usage/usageData.test.ts src/usage/usage.test.tsx` -> exit 0 (10/10 projects/files, 115/115 tests)
  - `pnpm check:i18n` -> exit 0 (9 languages, 16,974 keys, 0 missing, 0 problems, 0 new hardcoded UI text)
  - `pnpm check:ratchets` -> exit 0 (0 regressions; 0 unwired seams; all file-size and Recessed Precision invariants green)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`discipline: 0 finding(s)`)
  - Independent Opus 5.6 pre-PR review Round 2 (`anthropic/claude-opus-5-6`, `high`) -> `APPROVE` (0 P0, 0 P1, 0 P2; also verified 375 tests across 32 files, `check-frontend`, `git diff --check`).

- `NOT RUN:` `cargo build`, `cargo test` (pure TS/Web lane — no Rust files touched), full `apps/web` Vitest suite, browser/Playwright e2e suites, `pnpm check:parity`.

## Open Gaps
1. **Host `autoCompactWindow` capability flag (P3 / future host work)**: Rust `crates/goat2-host-engines/src/providers/settings.rs` still accepts `autoCompactWindow` only for `claudeAgent`. Once the host exposes a capability flag or allows other drivers, `supportsAutoCompactWindow` in `packages/goat2-client/src/providerManifest.ts` will surface them automatically with no UI edits required.
2. **Host auto-update runtime label casing (P3 / future host work)**: `crates/goat2-host-service/src/service/auto_update.rs:254-268` still prints `"Fx"`, `"Mhc"`, and `"Muse"` whereas web/client canonical labels are `"fx"`, `"mhc"`, and `"Muse Code"`.
