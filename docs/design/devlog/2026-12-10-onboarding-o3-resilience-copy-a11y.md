# Onboarding Resilience, Humanized Diagnostics & Re-Entrant Setup Checklist (Lane O3)

## Goal

Ensure the complete onboarding-through-connection journey (`install -> sign-in -> identity -> provider setup -> Pen/Mesh/Hub connection -> mobile & peer pairing -> verified live connected state`) across Web/Desktop (`apps/web`) and Mobile (`apps/mobile`) has:

1. **Crash / reload / backgrounding resilience with anti-trap reconciliation**: Mid-flow checkpoints persist only non-secret draft state and automatically advance or clear when live underlying state has already progressed (e.g., already signed in, already paired, already live-connected, or onboarding completed), with TTL/clock-skew/corrupt-data guards and a repeated-crash escape hatch.
2. **Zero one-way doors (Re-entrant Setup Checklist)**: Every skippable setup step (GOAT Account sign-in, AI provider login/setup, mobile/peer pairing & live connection verification, notifications, Computer Use) remains discoverable, live-status-aware, dismissible, and re-openable from Settings on both Web (`Settings -> General`) and Mobile (`Settings` + `Settings -> Machines`).
3. **Humanized cross-surface onboarding & connection error mapper + secret-redacting diagnostics**: Shared pure logic in `@goat2/client` maps 20 real-world onboarding/connection failure classes (offline, captive portal, TLS/proxy, clock skew, firewall/AP isolation, host unreachable/asleep, DNS/MagicDNS, timeout, port busy, non-solo mesh conflict, stale/expired pairing link or invite, wrong app channel / version mismatch, auth 401/OAuth, forbidden/waitlist 403, rate limit 429, disk full, camera denied, local network denied, OS/keychain/file permission denied, interrupted stream / missing CLI) into plain-language guidance + collapsible redacted technical details + 1-tap `Copy diagnostics` across all 9 shipped locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`).
4. **A11y, Keyboard, VoiceOver & Light/Dark Contrast Hygiene**: Semantic ARIA alerts/live regions, collapsible disclosure accessibility (`aria-expanded` / `aria-controls` / `accessibilityState`), focus retention & `Esc` behavior, `>= 44pt` mobile touch targets, `>= 12px` typography floor, zero raw color literals, and monochrome ink primaries per `DESIGN.md`.

### Zero-Overlap Boundary

- **Owned by Lane O3**:
  - Shared pure onboarding modules: `packages/goat2-client/src/onboarding/*` (exported from `packages/goat2-client/src/index.ts`).
  - Web Settings / Diagnostics / Checklist wiring: `apps/web/src/settings/onboarding/*`, targeted slots in `apps/web/src/settings/GeneralSettingsPage.tsx`, `apps/web/src/settings/DevicesSection.tsx`, `apps/web/src/settings/AccountSettingsPage.tsx`, `apps/web/src/auth/CloudAuthGate.tsx`, `apps/web/src/settings/settingsSearch.ts`, and all 9 Web i18n catalogs under `apps/web/src/i18n/translations/`.
  - Mobile Settings / Diagnostics / Checklist wiring: `apps/mobile/src/components/ui/{onboardingErrorCopy,OnboardingDiagnosticsBanner,ErrorBanner}.ts(x)`, `apps/mobile/src/features/settings/onboarding/{MobileSetupChecklistSection,MobileOnboarding.test}.tsx`, `apps/mobile/src/persistence/mobile-preferences.ts` (optional schema fields only), `apps/mobile/src/features/settings/SettingsRouteScreen.tsx`, `apps/mobile/src/features/settings/SettingsEnvironmentsRouteScreen.tsx`, and all 9 Mobile i18n catalogs under `apps/mobile/src/i18n/translations/`.
- **Untouched (disjoint lanes)**:
  - Lane O1 (`apps/web/src/onboarding/*` wizard step components).
  - Lane O2 (`apps/mobile/src/features/connection/*` QR/camera pairing flows).

## Baseline & Audit Evidence

- **Baseline commit**: `e02c13d8e75` (`origin/goat2`, audited 2026-12-10)
- **Work class**: C3 (shared pure module across Web + Mobile, persistence/state recovery, secret-redacting diagnostics, 9-locale i18n, Web & Mobile Settings/Error UI).

### 1. Mid-Onboarding Crash / Reload / Backgrounding & Stuck-Loop Audit (observed in code)

| Surface | Finding (`path:line` @ `e02c13d8e75`) | Failure Mode / Pitfall |
|---|---|---|
| Web Welcome | `apps/web/src/onboarding/WelcomePopup.tsx:14-31`, `FirstRunIdentityGate.tsx:27-29` | Only stores a boolean `goat2.welcome.inProgress = "1"` in `localStorage`. On reload after confirming identity, `WelcomePopup.tsx:67-73` always jumps back to `"machines"`, losing provider/preferences step progress; if `onboardingCompletedAt` wasn't saved due to transient error, stale `inProgress` has no TTL, no draft preservation, and no repeated-crash escape hatch. |
| Web Auth Gate | `apps/web/src/auth/cloudAccountClient.ts:45-70` | `goat2.authGate.skippedLocal` is a bare `"1"` flag; if user later signs in or completes setup on another tab, there is no unified onboarding checkpoint reconciliation across stages (`auth -> identity -> providers -> connection -> pairing`). |
| Web Code Join | `apps/web/src/onboarding/CodeJoinGate.tsx:19-34,120-127` | `goat2.codeJoin.dismissed = "1"` permanently hides peer-join offer with no Settings re-entry or live checklist status showing whether a phone or second computer was paired. |
| Mobile Onboarding | `apps/mobile/src/features/cloud/connectOnboarding.ts:6-17` | `connectOnboardingRequestAtom` is memory-only (`Atom.make<string | null>(null)`), wiped completely on OS background kill / crash. No persistent non-secret checkpoint exists across app restarts or backgrounding during pairing/connection. |
| Mobile Connection | `apps/mobile/src/features/settings/SettingsEnvironmentsRouteScreen.tsx:136-150` | Pairing a machine and achieving a live connected state are separate states; if pairing succeeds while the host is asleep or on a restricted network, there is no persistent checklist reminding the user that onboarding is incomplete until a live connection is verified. |

### 2. One-Way Doors & Re-Entrant Setup Checklist Audit (observed in code)

| Skippable Onboarding Step | Web Current State (`path:line`) | Mobile Current State (`path:line`) | Gap |
|---|---|---|---|
| GOAT Account sign-in | `CloudAuthGate.tsx:947-955` allows `"Continue without signing in"`; only discoverable if user manually opens `Settings -> Account`. | Hidden in Pen-only mode (`SettingsRouteScreen.logic.ts:81`); shown when cloud enabled. | No unified checklist showing skipped status or 1-click re-entry from `Settings -> General` (Web) / `Settings` (Mobile). |
| Provider CLI login / default | `WelcomeProviders.tsx:93` allows Skip; `GeneralSettingsPage.tsx:200-211` only has a generic "Replay welcome" button. | `SettingsProviderAccounts` shown only when `showServerSettingsSection === true` (`SettingsRouteScreen.tsx:345-351`). | Users who skipped providers cannot see at a glance in General Settings that 0 providers are connected. |
| Pair phone / another machine & live connection | `CodeJoinGate.tsx:212-215` dismisses permanently; Devices pairing lives deep in `Settings -> Devices` (`DevicesSettingsPage.tsx:77-93`). | `SettingsRouteScreen.tsx:187-196` only shows `"Machines: None"` or a count, without distinguishing "paired but offline/errored" from "live connected". | One-way dismissal on Web; Mobile does not track "paired -> live connected" completion end-to-end. |
| Notifications | `NotificationsPage.tsx:10-40` lives under `General -> Notifications` tab; never surfaced in post-skip onboarding summary. | `SettingsNotificationsRouteScreen.tsx:6-18` requires navigating into Notifications; denied OS permission isn't surfaced at top-level Settings. | Skipped/denied notifications are silent with no setup reminder. |
| Computer Use | `ComputerUseSettingsPage.tsx:73-100` lives in `System -> Computer Use`; OS permissions often skipped on first run. | Desktop-host capability only (not applicable on Mobile). | Skipped macOS permissions/toggle lack checklist discoverability on Web. |

### 3. Humanized Onboarding Error Mapper & Secret-Redacting Diagnostics Audit (observed in code)

| Surface | Existing Code (`path:line`) | Gaps Observed |
|---|---|---|
| Web Host Errors | `apps/web/src/i18n/hostErrors.ts:4-49` | Only localizes ~20 exact client-generated strings; raw host/network/TLS/auth/pairing/OS error strings pass through verbatim with zero recovery steps and zero redacted Copy Diagnostics. |
| Web Auth & Devices Errors | `apps/web/src/auth/CloudAuthGate.tsx:756-760,859-863,924-928`, `apps/web/src/settings/DevicesSection.tsx:1-80` | Displays raw `err.message` / host message directly inside plain alert boxes with no humanized mapping, no collapsible technical detail, and no Copy Diagnostics button. |
| Mobile Pairing / Error Banner | `apps/mobile/src/features/connection/pairingDiagnosticsCopy.ts:14-30`, `apps/mobile/src/components/ui/ErrorBanner.tsx:1-5`, `apps/mobile/src/features/connection/ConnectionDiagnosisDetails.tsx:51-102` | `pairingDiagnosticsCopy` only distinguishes 3 coarse hops (`network`, `hub`, `token`) in hardcoded English (not localized across 9 locales!). `ConnectionDiagnosisDetails.tsx:25,73,84` has hardcoded English strings and does not redact credentials/tokens/pairing URLs before copying! `ErrorBanner.tsx` renders raw text with no humanized guidance or diagnostics disclosure. |
| Secret Redaction Constraint | `packages/secret-redaction/src/index.ts:313-324`, `scripts/ratchets.json:152-155` | `goat2-client-impure-imports` forbids `@goat2/client` from importing any package other than `@goat2/contracts-rs`. Therefore `@goat2/client/src/onboarding/redact.ts` must implement pure, zero-dependency, Hermes-safe secret redaction (tokens, JWTs, auth headers, pairing query params, PEM keys, API keys, local usernames in paths, 32+ hex secrets). |

### 4. A11y, Keyboard, VoiceOver & Light/Dark Contrast Audit (observed in code)

| Area | Finding (`path:line`) | Remediation in Lane O3 |
|---|---|---|
| Error alerts & live regions | `CloudAuthGate.tsx:757,860,925` uses `role="alert"` but lacks collapsible disclosure semantics (`aria-expanded`, `aria-controls`) and live copy feedback (`role="status"`). `Notice.tsx:19-22` announces on iOS VoiceOver, but `ConnectionDiagnosisDetails.tsx` lacks VoiceOver copy confirmation and disclosure semantics. | `OnboardingDiagnosticsBanner` (Web) and `MobileOnboardingDiagnosticsBanner` (Mobile) enforce `role="alert"` + `aria-expanded` / `aria-controls` / `role="status"` copy feedback on Web, and `accessibilityRole`, `accessibilityState={{ expanded }}`, `accessibilityLiveRegion="polite"`, and `AccessibilityInfo.announceForAccessibility` on Mobile. |
| Keyboard & Focus Management | `SettingsRouteContent` / `GeneralSettingsPage` checklist hide/show toggles could drop focus if unmounting the active button. | Preserve and restore focus explicitly on hide/show toggle (`ref.current?.focus()`), support `Esc` to collapse open technical details in Web banners, and ensure every control is keyboard-reachable with visible `--signal-needs` focus rings. |
| Mobile Touch Targets & Contrast | `Notice.tsx:57` dismiss icon is `min-h-6 min-w-6` (`hitSlop={10}`); `DESIGN.md` §10.2 requires `44×44pt` touch targets, `>= 12px` text floor, monochrome ink primaries, and zero raw hex literals (`colorClassCoverage.test.ts`). | All new Mobile buttons/rows use `min-h-[44px]`, Uniwind semantic tokens (`bg-card`, `border-border`, `text-foreground`, `text-foreground-muted`, `border-danger-border`, `text-danger-foreground`), zero raw hex, zero `border-l-*`/`border-r-*` side stripes. |
| Web Contrast & Design Tokens | `CloudAuthGate.tsx:62` uses `--goat2-danger` (`#D83A3A`, 4.58:1 on white well, 4.20:1 on shell); `DESIGN.md` §2.2 mandates `--signal-danger-text` (`#B42318` Light 6.57:1 / `#F87171` Dark 7.50:1) for readable error text. | New Web onboarding banners use `var(--signal-danger-text, var(--goat2-danger, #B42318))` for error text, `--surface-code-well` for technical detail well, monochrome ink buttons, `>= 12px` font size, weights `400/500/600` only. |

## 4-Layer Vertical Wiring Table

| Layer | Files | Responsibility | Verification |
|---|---|---|---|
| **1. Core Logic (Pure, Hermes-safe)** | `packages/goat2-client/src/onboarding/{redact,errors,recovery,checklist,index}.ts`, `packages/goat2-client/src/index.ts` | 21-category (20 specific + `unknown`) error classifier, secret-redacting diagnostics formatter, crash/reload checkpoint serializer + tri-state anti-trap live-truth reconciler, re-entrant setup checklist model. Zero DOM/Node/React/RN deps. | Red-first unit tests in `packages/goat2-client/src/onboarding/onboarding.test.ts` (45 tests); `pnpm --filter @goat2/client test`; `pnpm check:ratchets` (`goat2-client-impure-imports: 0`, `audit-unwired-seams: 0`). |
| **2. Persistence & Contracts** | `apps/web/src/settings/onboarding/onboardingPersistence.ts`, `apps/mobile/src/persistence/mobile-preferences.ts` | Cross-tab `useSyncExternalStore` + safe `localStorage` persistence on Web (private-mode / corrupt-JSON / quota tolerant); optional schema fields `onboardingChecklistDismissed` & `onboardingCheckpointJson?: string \| null` in `mobile-preferences.ts` (zero SQLite migration, Effect Schema + `sanitizePreferences()` validated). | Unit tests covering reload/corrupt/quota/stale-TTL/clock-skew/already-paired recovery on Web & Mobile (`onboardingUi.test.tsx`, `MobileOnboarding.test.tsx`, `mobile-preferences.test.ts`). |
| **3. UI & Settings Wiring** | Web: `apps/web/src/settings/onboarding/{OnboardingDiagnosticsBanner,SetupChecklistSection}.tsx`, `GeneralSettingsPage.tsx`, `DevicesSection.tsx`, `AccountSettingsPage.tsx`, `CloudAuthGate.tsx`, `settingsSearch.ts`. Mobile: `apps/mobile/src/components/ui/{onboardingErrorCopy.ts,OnboardingDiagnosticsBanner.tsx,ErrorBanner.tsx}`, `apps/mobile/src/features/settings/onboarding/MobileSetupChecklistSection.tsx`, `SettingsRouteScreen.tsx`, `SettingsEnvironmentsRouteScreen.tsx`. | Compact dismissible/re-openable Setup Checklist in Settings (Web + Mobile) tracking all skippable steps through live connection; humanized error banner with collapsible redacted detail + 1-tap `Copy diagnostics` wired into real Web & Mobile error paths. | Web unit tests (`pnpm --filter @goat2/web test`), Mobile unit+react tests (`pnpm --filter @goat/mobile test`, `hermesRuntimeSafety.test.ts`, `colorClassCoverage.test.ts`, `dependency-graph.test.ts`, `catalogs.test.ts`). |
| **4. i18n, A11y & Live Proof** | All 9 locales in `apps/web/src/i18n/translations/` (`onboardingDiag.json`, `setupChecklist.json`) + `apps/mobile/src/i18n/translations/*.json`; Playwright Light/Dark screenshots; paired Release Hermes iOS Simulator screenshot. | Zero missing keys across 9 locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`), Korean terminology rule (`프로바이더`), full keyboard/VoiceOver a11y, live visual verification in Light & Dark. | `pnpm check:i18n`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`, Playwright Light/Dark screenshots, paired Release Hermes iOS Simulator screenshots uploaded via `scripts/pr-evidence-upload.sh`. |

## Decisions

1. **Module placement (`packages/goat2-client/src/onboarding/`)**: Both `apps/web` and `apps/mobile` already depend on `@goat2/client`. Placing all pure logic in `packages/goat2-client/src/onboarding/` guarantees 100% Web+Mobile parity, zero duplicate classifiers, and strict purity enforced by `goat2-client-impure-imports` and `hermesRuntimeSafety.test.ts`.
2. **Self-contained pure redaction in `@goat2/client`**: Because `goat2-client-impure-imports` forbids `@goat2/client` from adding external package dependencies (including `@goat2/secret-redaction`), `redact.ts` implements pure, zero-dependency, Hermes-safe secret redaction with dedicated regression tests covering Bearer/Basic/DPoP headers, JWTs, API keys, pairing URLs, query params, JSON fields, PEM blocks, 32+ hex tokens, and local OS usernames in file paths.
3. **Zero overlap with Lanes O1 & O2**: No edits under `apps/web/src/onboarding/*` or `apps/mobile/src/features/connection/*`. All Web wiring enters through `apps/web/src/settings/*` and `apps/web/src/auth/CloudAuthGate.tsx` (keeping `CloudAuthGate.tsx` <= 1000 lines); all Mobile wiring enters through `apps/mobile/src/features/settings/*`, `apps/mobile/src/persistence/mobile-preferences.ts`, and `apps/mobile/src/components/ui/ErrorBanner.tsx`.
4. **Re-entrant Checklist over One-Way Dismissal**: Dismissing the checklist collapses it to a single compact bar (`Setup checklist · X/Y complete · Show`) rather than erasing it forever, and live state updates automatically mark steps complete whenever the user finishes them anywhere in Settings.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/126cccb7` | Lane O3 | Cross-surface onboarding resilience, humanized diagnostics & re-entrant setup checklist | Baseline `e02c13d8e75` (2026-12-10, in progress) |

## Phase A Pre-Build Audit Resolution

- **Audit source**: Independent read-only Pre-Build A-Gate subagent review (`NOT RUN:` GOAT MCP `task.create` `codex / xai/grok-4.7 xhigh` — `mcp(goat/goat_call)` permission denied in this session).
- **Verdict**: Initial `FAIL` with 5 P0 + 5 P1 findings, all resolved before Phase B implementation:
  1. **P0-1 (`file-lines-over-1000`)**: Single-line `export * from "./onboarding/index.ts"` in `packages/goat2-client/src/index.ts`; compact `<OnboardingDiagnosticsBanner>` calls in `CloudAuthGate.tsx` (<= 992 lines).
  2. **P0-2 (Classifier Precedence & Classify-Before-Redact)**: Locked 21-tier precedence order (`camera_denied` -> `disk_full` -> `port_busy` -> `non_solo_mesh_conflict` -> `wrong_channel_or_version` -> `stale_or_expired_link` -> `clock_skew` -> `captive_portal` -> `tls_proxy` -> `offline` -> `local_network_denied` -> `firewall_blocked` -> `dns_or_magicdns` -> `rate_limited` -> `forbidden_or_waitlist` -> `auth_unauthorized` -> `host_unreachable_or_asleep` -> `timeout` -> `os_permission_denied` -> `interrupted_or_missing_cli` -> `unknown`) and classify strictly before redacting technical details.
  3. **P0-3 (Onboarding Secret Redaction)**: Added pairing URIs (`goat2://pair?...`), URL `#fragment` secrets, `DPoP` / `X-API-Key` / `X-Auth-Token` / `X-GOAT-Token`, `tskey-*`, `*.tail*.ts.net`, proxy creds, labeled SAS/handoff/invite codes, `/Users/<name>/` and Windows `\\Users\\<name>\\` paths, and 8 KB input cap.
  4. **P0-4 (Tri-State Anti-Trap Recovery)**: `OnboardingLiveTruth` uses `boolean | null` (holds checkpoint while loading), tolerates `0..5 min` NTP jitter while discarding `>5 min` future skew, uses `sessionId`-idempotent `restoreAttempts` (escape hatch at `>= 3`), and advances paired-but-offline to `verify_connection` without regressing to `pair`.
  5. **P0-5 & P1 (Test/Ratchet/Layer Contracts)**: Preserve `CloudAuthGate.test.tsx`, `AccountSettingsPage.test.tsx`, `settingsSearch.test.ts` (no `"diagnostics"` keyword on General search entry), `pairPhoneLanOff.test.tsx`, zero orphan exports, zero em-dashes (`—`) in Mobile UI, Mobile shared diagnostics placed in `apps/mobile/src/components/ui/` (respects `dependency-graph.test.ts`), fresh Web i18n domains (`setupChecklist.*`, `onboardingDiag.*`), zero `useMemo`/`useCallback`/`as any`/`!`, and `sanitizePreferences()` support in `mobile-preferences.ts`.

## Phase C Independent Audit Resolution

- **Audit source**: Independent read-only C-Gate subagent review (`NOT RUN:` GOAT MCP `task.create` `codex / xai/grok-4.7 xhigh` — `mcp(goat/goat_call)` permission denied in this session).
- **Round 1 Verdict**: `FAIL` (0 P0, 4 P1):
  1. **P1-1 (Classifier false positives)**: Removed overly broad bare `\.ts\.net\b` from `dns_or_magicdns` and qualified bare `pairing`/`handoff` tokens in `stale_or_expired_link` (`packages/goat2-client/src/onboarding/errors.ts`).
  2. **P1-2 (Redaction gaps)**: Added camelCase secret key patterns, broadened `Authorization` / `Proxy-Authorization` header redaction to cover non-standard schemes/raw values, and fixed multiline draft URL stripping (`/[?#][\s\S]*$/`) (`packages/goat2-client/src/onboarding/redact.ts`).
  3. **P1-3 (Tri-state auth advancement)**: Fixed `nextSatisfiedStage("auth")` in `packages/goat2-client/src/onboarding/recovery.ts` so `auth` advances only when `signedIn === true` (holding while `signedIn === null`).
  4. **P1-4 (Mobile checkpoint reset & cold-boot hydration)**: Changed `onboardingCheckpointJson` to `string | null` with `sanitizePreferences()` support in `apps/mobile/src/persistence/mobile-preferences.ts`, wired `Reset progress` to persist `{ onboardingCheckpointJson: null }`, and gated `MobileSetupChecklistSection` on `useConnectionsReady()` to prevent cold-boot flicker.
- **Round 2 Verdict**: `PASS` (0 P0, 0 P1) after fixing all 4 P1 findings and adding targeted regression tests.

## Verification Proofs

All commands below were executed fresh after the final C-Gate Round 2 fixes (exit code `0`):

- **Shared pure package**:
  - `pnpm --filter @goat2/client test src/onboarding/onboarding.test.ts` — 1 file, 45/45 tests passed.
  - `pnpm --filter @goat2/client typecheck` — passed.
- **Web (`apps/web`)**:
  - `pnpm --filter @goat2/web test src/settings/onboarding/onboardingUi.test.tsx src/auth/CloudAuthGate.test.tsx src/settings/AccountSettingsPage.test.tsx src/settings/pairPhoneLanOff.test.tsx src/settings/settingsSearch.test.ts` — 5 files, 58/58 tests passed.
  - `pnpm --filter @goat2/web typecheck` — passed.
  - Playwright Light & Dark visual verification of `SetupChecklistSection` and `OnboardingDiagnosticsBanner` (with expanded redacted technical details + `Copy diagnostics`), screenshots uploaded to PR.
- **Mobile (`apps/mobile`)**:
  - `pnpm --filter @goat/mobile test src/features/settings/onboarding/MobileOnboarding.test.tsx src/i18n/catalogs.test.ts src/colorClassCoverage.test.ts src/hermesRuntimeSafety.test.ts src/dependency-graph.test.ts src/features/settings/SettingsRouteScreen.test.tsx src/features/settings/SettingsEnvironmentsRouteScreen.test.tsx src/persistence/mobile-preferences.test.ts` — 8 files, 46/46 tests passed.
  - `pnpm --filter @goat/mobile typecheck` — passed.
  - Release Hermes iOS Simulator build (`pnpm --filter @goat/mobile ios:simulator-release`) booted cleanly with zero JS errors, paired live to an isolated scratch `goat2-host`, verified `Setup checklist · 2 of 3 complete` (`Pair a computer: Done`, `Verify live connection: Done`, `Enable notifications: Skipped`), interactive `Hide checklist` / `Show checklist` toggle, and live offline non-regression (`1 of 3 complete`: `Pair a computer: Done`, `Verify live connection: Not set up`) when the scratch host stopped.
- **Repo-wide Hygiene & Ratchets**:
  - `pnpm check:i18n` — 9 languages, 8163 keys, 0 missing, 0 new hardcoded UI text.
  - `python3 scripts/v1-lift.py --check` — 0 problems.
  - `pnpm check:ratchets` — all 38 ratchets passed (`file-lines-over-1000: 0/0`, `casts-to-any: 0/0`, `react-compiler-bailouts: 0/0`, `goat2-client-impure-imports: 0/0`, `ts-orphan-exports-and-stubs: 301/303`).
- **`NOT RUN:`**:
  - `NOT RUN:` GOAT MCP `task.create` (`codex / xai/grok-4.7 xhigh`), `pull_request.link`, and `origin.report` — `mcp(goat/goat_call)` was denied by harness permissions; independent read-only A-Gate and C-Gate subagent reviews were run locally instead.
  - `NOT RUN:` Rust workspace checks (`cargo check` / `cargo test`) — zero Rust files were modified in this PR.
  - `NOT RUN:` Full cross-platform CI (`scripts/ci-full.sh`) — reserved for coordinator merge wave per `AGENTS.md`.

## Open Gaps

- None for Lane O3 scope. PR opened against `goat2` (not merged) with Web Light/Dark and paired Release Hermes iOS Simulator evidence attached.
