# Read-Aloud TTS & First-Run 3-Provider CLI 1-Click Setup Card

## Goal

Deliver two user-facing UX features in `apps/web` with Recessed Precision / Layered Neutral polish (`DESIGN.md`, `$dev-design`, `UX-STATE-01`) across all 9 web locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`):

1. **Answer Read-Aloud TTS (`apps/web/src/speech/**` + minimal footer hook in `apps/web/src/components/chat/TimelineAssistantRows.tsx`):**
   - Clean, neutral monochrome **Read aloud / Stop** control on finalized assistant replies (`FE-COLOR-RESTRAINT-01`, `ICON-SYSTEM-01`).
   - Subtle active 3-bar monochrome audio-wave indicator that honors `prefers-reduced-motion: reduce` (static bars when reduced motion is preferred) and keeps the assistant meta row visible while speaking so Stop is always reachable without hovering.
   - Pure Markdown-to-spoken-text sanitizer stripping Markdown syntax, HTML tags, URLs, tables, and fenced code blocks (emitting a concise localized code-block summary instead of reading raw punctuation aloud).
   - Automatic voice selection matching the text script (Hangul/Japanese/Chinese/Cyrillic) or active UI locale via Web Speech `window.speechSynthesis`, preferring `localService` voices, with zero external API egress and graceful unavailable fallback.
   - Single active utterance manager with sentence-aware chunking (preventing Chromium's ~15 s utterance cutoff), monotonic session tokens (ignoring stale `onend`/`onerror`), clean replacement when starting another reply, Escape key stop (IME-safe), and clean unmount stop via `useSyncExternalStore` subscriber refcounting (zero `useEffect` additions).
2. **First-Run 3-Provider CLI 1-Click Setup Card (`apps/web/src/onboarding/WelcomeProviders.tsx`, `welcomeProviders.logic.ts`, `welcomeProviders.css`):**
   - Clear real detection status for **Claude Code / Codex / Antigravity** (`Installed` with optional version vs `Not installed`, plus live summary bar `N of 3 detected` and checking skeleton under `UX-STATE-01`).
   - Real 1-click **Install** / **Connect** wired directly to host RPCs (`providerInstall.start`, `providerInstall.cancel`, `providerAuth.start`, `server.refreshProviders`) with zero fake stubs.
   - Inline install progress bar (`role="progressbar"`, phase + `tabular-nums` percentage + **Cancel**), inline failure recovery strip (`role="alert"` + **Retry** + **Copy command** fallback using exact host recipes from `crates/goat2-host-engines/src/providers/install_recipes.rs`), manual CLI copy-command fallback when `canInstall` is false, and clean **Skip for now** path.

## Baseline & Audit Evidence

- **Baseline commit:** `2a3a8a6916` (`origin/goat2`, 2026-12-14)
- **Work Class:** **C3** (crosses `speech/`, `onboarding/`, assistant message timeline footer, and 9 i18n locale catalogs; no wire/Rust/schema changes).
- **Observed now (code inspection on `2a3a8a6916`):**
  - `apps/web/src/speech/` currently holds `VoiceModelDialog.tsx` and `useCommentSpeech.tsx` (no TTS module yet).
  - `apps/web/src/components/chat/TimelineAssistantRows.tsx:320-379` renders `AssistantMessageMeta` with `AssistantCopyButton`, `AssistantForkButton`, `AssistantReplyButton`, and timestamp.
  - `apps/web/src/components/solar/index.tsx:323,376-377` already exports `SquareIcon`, `VolumeIcon`, `VolumeOffIcon`.
  - `apps/web/src/onboarding/WelcomeProviders.tsx:1-121` already wires `providerInstall.start`, `providerAuth.start`, and `server.refreshProviders`, but:
    - Immediately replaces the 3-provider list with full `<ProviderDetail />` on Install instead of showing inline progress/cancel/retry in the wizard card.
    - Does not show inline `entry.install` progress (`downloading`/`extracting`/`verifying`) or `failed` recovery + retry.
    - Does not offer copyable official CLI install commands when managed install is unavailable or fails.
    - Has no checking skeleton state or explicit `Installed` / `Not installed` detection badge & summary.
  - `crates/goat2-host-engines/src/providers/install_recipes.rs:86-143` (read-only audit) defines the canonical install methods for `codex`, `claudeAgent`, and `antigravity`.
  - `scripts/ratchets.json` enforces: `react-effect-hooks-justified` frozen at 395, `web-components-dir-files` frozen at 711, `loop-string-concat` = 0, `react-compiler-bailouts` = 0, `non-null-assertions` = 0, `casts-to-any` = 0, `native-title-tooltips` = 0.
  - `apps/web/src/i18n/coreCatalog.ts` eagerly bundles `chat.json` and `welcome.json` (neither is in a lazy group); `apps/web/scripts/check-entry-bundle.mjs` enforces `ENTRY_BUDGET` (`1,428,000 B` gzip / `4,877,000 B` raw) and `FIRST_FRAME_BUDGETS["threads with a terminal drawer"]` (`2,960,000 B` gzip).
  - `scripts/disk-preflight.sh` passed (`316 GB free`, `kache 2.4.0` ok).

## Plan

### Slice 1 — Answer Read-Aloud TTS
1. `apps/web/src/speech/markdownToSpeech.ts` — pure sanitizer (`markdownToSpokenText`), sentence chunker (`splitSpeechChunks`), script/locale detector (`detectSpeechLocale`), and deterministic local-first voice ranker (`selectSpeechVoice`). No loop string concatenation.
2. `apps/web/src/speech/readAloudManager.ts` — single active utterance controller over `window.speechSynthesis`, monotonic session tokens, Escape key handler (IME-safe, attached only while speaking), subscriber refcount per `messageId` for unmount cleanup (zero `useEffect`), graceful unsupported/error fallback, and deterministic test seam.
3. `apps/web/src/speech/ReadAloudButton.tsx` + `apps/web/src/speech/readAloud.css` — monochrome neutral action button with active 3-bar wave indicator (`prefers-reduced-motion: reduce` safe), accessible tooltip (`Tooltip`), `aria-pressed`, `aria-label`, and `useIsReadAloudActive(messageId)` selector hook.
4. `apps/web/src/components/chat/TimelineAssistantRows.tsx` — minimal hook in `AssistantMessageMeta` rendering `<ReadAloudButton />` beside `<AssistantCopyButton />` and keeping meta visible while that message is speaking.
5. Tests: `apps/web/src/speech/markdownToSpeech.test.ts`, `apps/web/src/speech/readAloudManager.test.ts`, `apps/web/src/speech/ReadAloudButton.test.tsx`, `apps/web/src/speech/ReadAloudButton.browser.test.tsx`.

### Slice 2 — First-Run 3-Provider CLI 1-Click Setup Card
1. `apps/web/src/onboarding/welcomeProviders.logic.ts` — add pure helpers `welcomeInstallState`, `welcomeDetectionBadge`, `welcomeCliInstallCommand`, `welcomeCliSignInCommand`, and `welcomeProgressSummary` while preserving `welcomeRows` and `welcomeStatus`.
2. `apps/web/src/onboarding/WelcomeProviders.tsx` + `apps/web/src/onboarding/welcomeProviders.css` — upgrade the 3-provider setup card with:
   - Detection summary header (`N of 3 detected`) + inline `Check again` button with monochrome SVG icon.
   - Checking skeleton state when feed is loading (`UX-STATE-01`).
   - Explicit neutral `Installed` (+ version) / `Not installed` detection badges on each primary CLI row (`Claude`, `Codex`, `Antigravity`).
   - Inline 1-click Install (calls `providerInstall.start` and stays on the wizard card to display live progress), live progress bar + percentage + `Cancel` (`providerInstall.cancel`), and inline failure recovery (`role="alert"` + `Retry` + `Copy command` fallback).
   - Manual CLI install command copy fallback when `canInstall` is false (preserving `Install` / `Install guide` links and all 23 existing tests in `WelcomeProviders.test.tsx`).
   - Token-only Recessed Precision styling (`--goat2-*`, zero hardcoded hex/rgb literals, `>= 12px` floor, `tabular-nums`, `0ms`/`90ms` hover, `prefers-reduced-motion: reduce`).
3. Tests: expand `apps/web/src/onboarding/welcomeProviders.logic.test.ts` and `apps/web/src/onboarding/WelcomeProviders.test.tsx`, plus new `apps/web/src/onboarding/WelcomeProviders.browser.test.tsx` capturing Light & Dark screenshots.

### Slice 3 — 9-Locale Translations (`apps/web/src/i18n/translations/*`)
- Add all new `chat.readAloud*` and `welcome.providers.*` keys across all 9 locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`) in `chat.json` and `welcome.json`, verified with `pnpm check:i18n`.

## Decisions

- **Zero `useEffect` in new code:** `scripts/ratchets.json` freezes `react-effect-hooks-justified` at 395. Read-Aloud uses `useSyncExternalStore` with per-`messageId` refcounted subscription cleanup on unmount and manager-owned Escape listener registration only during active playback.
- **Keep all new Read-Aloud files under `apps/web/src/speech/`:** Respects strict owned scope and the frozen `web-components-dir-files` ratchet (711).
- **Stay inline on 1-click Install, open detail on Connect or busy row click:** Keeps the 3-provider wizard linear (`UX-IA-01`) while installing, displays live progress/cancel/retry right on the card, and preserves existing `WelcomeProviders.test.tsx` contracts (busy row's first button opens `ProviderDetail`; `Connect` opens interactive OAuth/terminal detail).

## Dual A-Gate Reviews

Both independent reviewers ran on **Antigravity Gemini 4 Neon (`antigravity / gemini-4-neon`)**:

- **A-Gate Reviewer 1 (Architecture, State, Ratchets & Edge Cases):** Flagged 3 P0s and 12 P1s, all folded into Phase B before writing code:
  - **P0-1 (DOM-order & exact-label contracts):** Keep `Set up` as the first `<button>` in busy installing `<li>` (inline `Cancel` placed in the progress strip after it), keep zero `<button>` elements on connected primary rows, label CLI install copy buttons distinctly (`welcome.providers.copyCommand` = `"Copy command"`, never `"Copy"`), keep `<a>` text strictly `"Install"` / `"Install guide"`, and render `Check again` icon with zero literal JSX whitespace or SVG `<title>`.
  - **P0-2 (Action concurrency):** Add synchronous `useRef` in-flight guard + per-row `rowErrors` map in `WelcomeProviders.tsx`.
  - **P0-3 (Disabled placeholder false positive):** Mirror `view.ts:188,288-289` (`isInstallKnown`) so user-disabled placeholder rows (`probe.status === "disabled", cli == null`) never falsely badge `"Installed"` or inflate `N of 3 detected`.
  - **P1-1..P1-12:** Thread-scoped (`scopeKey = ctx.routeThreadKey`) refcounting + `queueMicrotask` deferred stop on `0` (survives React 19 StrictMode, `AssistantMessageTimelineRow` <-> `AssistantMetaTimelineRow` swaps, and virtualizer scroll-off, while stopping cleanly on thread switch or standalone unmount); monotonic `sessionToken` + `activeUtterance` retention + silent `"canceled"`/`"interrupted"` `onerror`; CJK-aware chunking (~100 CJK / ~200 Latin chars, code-point safe) fed from `resolveAssistantMessageCopyState` text; fresh `getVoices()` per speak with `utterance.lang` fallback; bubble-phase `Escape` guarded by `isImeComposingEvent`, `defaultPrevented`, modifiers, and open `[role="dialog"], [role="alertdialog"], [data-popup-open]`; bare `<Button>` direct child in `AssistantMessageMeta` with zero `span.font-mono` (preserving `BotTimelineOverlay` invariants; Bot Chat overlay actions remain out of scope for this slice); indeterminate `totalBytes: null` progress handling + captured `operationId` fallback + stale `failed` / post-`succeeded` flash guards; checking skeleton gated strictly to `null | idle | connecting`; zero test-only exports (`createReadAloudManager` shared by singleton & tests, `welcomeCliSignInCommand` used by `WelcomeProviders.tsx`); no `use*Store` hook names; zero `setTimeout(` in tests.
- **A-Gate Reviewer 2 (`$dev-design`, Accessibility, `UX-STATE-01` & Regression Compatibility):** Independently confirmed the same DOM traps (P0-1..4) and added 7 P1 design/WCAG/i18n requirements, all folded in:
  - **WCAG 2.2 AA:** Use `var(--goat2-danger-text)` for all error text (Light `#b42318` >= 6.1:1; Dark `#F87171` >= 5.2:1); reserve `var(--goat2-danger)` for the 7px sign-in dot; never use `--goat2-faint` inside inset badges.
  - **Monochrome & typography:** `var(--goat2-primary-ink)` on primary CTA, `font-weight: 600` on `.welcome-provider-name strong`, zero raw `#hex`/`rgb` literals, zero side-accent bars, monochrome progress bar (`var(--goat2-ink)` on `var(--goat2-track)`), monochrome active Read-Aloud control.
  - **Focus & motion:** Add `:focus-visible` for `a` alongside `button`/`select` in `.welcome-providers`; asymmetric `0ms` enter / `90ms ease-out` leave hover; target BOTH `@media (prefers-reduced-motion: reduce)` and `html[data-reduced-motion="true"]`.
  - **WAI-ARIA & `UX-STATE-01`:** Use constant `aria-label` + `aria-pressed={isSpeaking}` (with tooltip flipping `"Read aloud"` / `"Stop reading"`); use `aria-disabled="true"` when TTS is unavailable so keyboard users still read the tooltip; import `useWebT` via relative `../i18n/index.ts` path so `scripts/lib/web-i18n.ts` detects keys; reuse existing `providers.json` keys to preserve `ENTRY_BUDGET`.

## Dual C-Gate Reviews

Both independent reviewers ran on **Antigravity Gemini 4 Neon (`antigravity / gemini-4-neon`)**:

- **C-Gate Reviewer 1 (Code, Concurrency, State, Edge Cases & Ratchets):**
  - Round 1 raised 1 P0 (`splitSpeechChunks` regex dropping text before mid-sentence dots + O(n^2) backtracking) and 4 P1s (Escape self-blocked by Base UI `[data-popup-open]` tooltip + Tier 4 Escape stack integration; CommonMark §4.5 backtick info-string fence guard; inline code generics/JSX preservation & `$10 to $20` currency guard; `cancelInstall` failure visibility & Retry RPC error precedence over stale host failures), plus P2 hardening notes.
  - Round 2 (**Verdict: `PASS`**, 0 P0 / 0 P1): verified all P0/P1/P2 fixes and new regression tests directly (50,000-char dot string chunked in 4.51 ms with exact round-trip; Tier 4 `escapeOwnedAbove` + `consumeEscape` verified; React Compiler 0 bailouts; `check-discipline` 0 findings).
- **C-Gate Reviewer 2 (`$dev-design`, Visual Screenshots, Accessibility, `UX-STATE-01` & 9-Locale i18n):**
  - Round 1 passed all 4 Light & Dark Chromium screenshots, token contrast (WCAG 2.2 AA+), reduced-motion coverage, 9-locale translations, and owned-scope hygiene; raised 1 P1 (`ReadAloudButton` error state relied on color alone without distinct icon or live status alert).
  - Round 2 (**Verdict: `PASS WITH P2 NOTES`**, 0 P0 / 0 P1): verified `CircleAlertIcon` + `<span className="sr-only" role="alert">` on `state === "error"`, `role="alert"` on copy-failed inside error box, and `welcome-provider-inline-link` on inline guide/sign-in links.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/dfd30b0f` | Feature-UX Neon lane | `speech/**`, `onboarding/WelcomeProviders*`, `TimelineAssistantRows.tsx`, 9-locale `chat.json`/`welcome.json`, devlog | Baseline `2a3a8a6916` (2026-12-14) |

## Verification Proofs

Observed now on the final working tree before commit (all commands exited 0):
- `pnpm --filter @goat2/web exec vitest run --project unit src/speech/ src/onboarding/welcomeProviders.logic.test.ts src/onboarding/WelcomeProviders.test.tsx src/i18n/catalogGroups.test.ts src/i18nCatalogs.test.ts` -> **7 passed (7), 69 passed (69)** (RED->GREEN verified on both slices + C-Gate regressions).
- `pnpm --filter @goat2/web exec vitest run --project browser src/speech/ReadAloudButton.browser.test.tsx src/onboarding/WelcomeProviders.browser.test.tsx` -> **2 passed (2), 4 passed (4)** in Chromium (Light & Dark captures inspected directly).
- `pnpm typecheck` -> **exit 0** (full workspace: all packages, `apps/web`, `apps/desktop`, `apps/mobile`, `apps/chrome-extension`).
- `pnpm lint:oxlint apps/web/src/speech apps/web/src/onboarding/WelcomeProviders.tsx apps/web/src/onboarding/welcomeProviders.logic.ts apps/web/src/onboarding/WelcomeProviders.test.tsx apps/web/src/onboarding/welcomeProviders.logic.test.ts apps/web/src/onboarding/WelcomeProviders.browser.test.tsx apps/web/src/components/chat/TimelineAssistantRows.tsx` -> **0 warnings, 0 errors**.
- `node scripts/react-compiler-bailouts.ts apps/web/src/onboarding/WelcomeProviders.tsx apps/web/src/speech/ReadAloudButton.tsx apps/web/src/components/chat/TimelineAssistantRows.tsx` -> **CLEAN (0 bailouts)**.
- `pnpm check:i18n` -> **9 languages (en, de, es, fr, ja, ko, pt-BR, ru, zh), 10,953 keys, 0 missing keys, 0 problems, 0 hard-coded UI text**.
- `pnpm check:ratchets` -> **exit 0** (11,602 source files scanned, 0 ratchet regressions, 0 unwired seams).
- `pnpm --filter @goat2/web build && node apps/web/scripts/check-entry-bundle.mjs` -> **passed** (`entry JS: 4,836,719 B raw / 1,422,912 B gzip <= 1,428,000 B`; `first-frame JS, threads with a terminal drawer: 9,468,106 B raw / 2,942,646 B gzip <= 2,960,000 B`; `0` lazy English keys in entry).
- `NOT RUN:` Rust `cargo test` (`crates/**` untouched), `apps/mobile` simulator/tests (`apps/mobile/**` untouched), full `ci.yml lane=full` (owner/release-cut gate), live OS audio output playback (Chromium tests use deterministic `window.speechSynthesis` harness), automated `axe-core` audit.

## Open Gaps

- Bot Chat overlay (`apps/web/src/bot-home/BotTimelineOverlay.tsx`) remains intentionally out of scope (Read-Aloud ships on Thread Mode `AssistantMessageMeta` first without altering Bot Chat's hidden-meta invariants).
- Optional P2 follow-up: hide duplicate `Installing · N%` subtitle when the inline progress subpanel is visible.
