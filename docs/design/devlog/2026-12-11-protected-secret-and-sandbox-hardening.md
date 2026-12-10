# Protected Secret / Handoff UI & Zero-Exfil Artifact Sandbox Hardening

## Goal

Harden two high-risk user-facing security surfaces across Web and Mobile without breaking existing GOAT 2 contracts or overlapping active PRs:

1. **4-Layer Protected Secret & Handoff UI**:
   - Enforce a 500ms clickjacking-defense arming delay after mount, blur, or backgrounding before reveal, copy, or sensitive handoff confirmation controls become actionable.
   - Auto-hide any revealed secret or handoff token after 60 seconds (with a neutral `tabular-nums` countdown) and re-mask immediately (re-arming 500ms) on window blur or app backgrounding.
   - Prevent passive credential exfiltration through clipboard and assistive trees (`onCopy`/`onCut` guards, safe static `aria-label`, zero secret interpolation into DOM attributes or `title` on Web; `accessibilityElementsHidden`, `importantForAccessibility="no-hide-descendants"`, and masked `accessibilityValue` on Mobile).
   - Maintain GOAT 2 Recessed Precision visual restraint across Light and Dark themes (monochrome neutral controls, zero one-sided accent bars, 9-locale Web i18n coverage).

2. **Zero-Exfil Artifact & `live-html` Sandbox Hardening + Double-`rAF` Reveal**:
   - Tighten iframe Permissions-Policy (`allow`) and in-sandbox runtime egress lockdown across Web and Mobile artifact / `live-html` containers (blocking `http(s):`, `ws(s):`, WebRTC, `Worker`/`SharedWorker`, `EventSource`, `navigator.sendBeacon`, `serviceWorker`, `mediaDevices`, `window.open`, and `fetch`/`XMLHttpRequest` external egress while preserving `data:`/`blob:` inline data URIs and `postMessage` bridge channels).
   - Enforce ephemeral, non-persistent Mobile WebView configuration (`incognito`, `cacheEnabled={false}`, `domStorageEnabled={false}`, cookies/geolocation/media capture denied, navigation egress allowlist).
   - Gate iframe and WebView reveal opacity behind a clean double-`requestAnimationFrame` (`scheduleDoubleRafReveal`) to eliminate untrusted render flash on load.

## Baseline & Audit Evidence

- **Baseline commit**: `97315b2ae3d286de8cadc3ef3a11aaf04a3eaf69` (`origin/goat2`, 2026-12-11).
- **Pre-change audit findings (inferred from code + observed via tests)**:
  - `apps/web/src/v1/seam/components/chat/SecretRequestCard.tsx` toggled `type="password"` / `type="text"` immediately on mount with no clickjacking settle delay, no 60s auto-hide timer, no blur/backgrounding re-mask, and no `onCopy`/`onCut` blocking on sensitive inputs.
  - `apps/web/src/v1/seam/components/chat/HandoffCard.tsx` allowed immediate confirmation of sensitive handoff kinds (`secret`, `device_code`, `mfa`, `oauth`) with no arming settle and lacked a reusable masked secret/token display control.
  - `apps/web/src/settings/secrets/SecretCreatePanel.tsx` and `SecretRowCard.tsx` lacked guarded reveal controls on write-only create/rotate inputs.
  - `apps/mobile/src/components/ui/useSecretReveal.ts` re-masked on AppState/blur but lacked the 500ms arming delay and 60s auto-hide timer; `HumanHandoffCard.tsx` rendered `userCode` in plaintext without masked reveal or assistive-tree concealment.
  - `apps/web/src/artifacts/ArtifactFrame.tsx`, `LiveVisualFrame.tsx`, `LiveVisualFullscreenDialog.tsx`, and `HtmlRenderDialog.tsx` omitted explicit zero-capability `allow` Permissions-Policy attributes and double-`rAF` reveal gating; `apps/web/src/v1/seam/components/chat/liveVisualShell.ts` and `apps/mobile/src/features/threads/LiveVisualWebView.tsx` relied solely on CSP/navigation checks without a runtime egress lockdown bootstrap; Mobile `LiveVisualWebView.tsx` and `HtmlRenderWebView.tsx` did not explicitly disable persistence/cookies/storage/media capture on the WebView container.

## Decisions

1. **Shared platform-neutral state machine & sandbox helpers in `@goat2/client`** (`packages/goat2-client/src/protectedSecret.ts`, `packages/goat2-client/src/sandboxHardening.ts`):
   - Keeps pure TypeScript (zero DOM/Node/React/RN imports, enforced by `goat2-client-impure-imports` ratchet) so Web and Mobile share identical timing constants (`500ms` arming, `60_000ms` auto-hide), label sanitization, egress URL checks, runtime lockdown snippet, Permissions-Policy string, and double-`rAF` reveal helper.
2. **Zero overlap with `#5114` (`apps/web/public/_headers` & `apps/web/src/artifacts/artifactShell.test.ts`)**:
   - Did not modify `apps/web/public/_headers`, `apps/web/public/artifact-shell.html`, or `apps/web/src/artifacts/artifactShell.test.ts`. Web `live-html` egress lockdown lives in `liveVisualShell.ts` (and regenerated `apps/web/public/live-visual-shell.html`) plus iframe `allow` policies and double-`rAF` frame reveal.
3. **Preserve phone Face ID wait responsiveness**:
   - `HandoffCard.tsx` excludes `PHONE_HANDOFF_PATH` (`handoff.phone`) from the 500ms clickjacking delay because phone authentication waits require immediate resume/stop control from the dock.
4. **React Compiler compatibility**:
   - `apps/web/src/lib/useProtectedSecret.ts` reads React state directly instead of mutating a ref during render, keeping `react-compiler-bailouts` at `0 / 0`.

## Active Branches/SHAs

| Branch | Scope | Baseline SHA | Status |
|---|---|---|---|
| `goat/57424e5d` | 4-Layer Protected Secret/Handoff UI + Zero-Exfil Sandbox & Double-`rAF` Reveal (Web + Mobile + `@goat2/client`) | `97315b2ae3d286de8cadc3ef3a11aaf04a3eaf69` | In verification & review |

## Verification Proofs

Observed on working tree (to be re-verified on exact final HEAD commit before PR ready):

- `pnpm --filter @goat2/client exec vitest run src/protectedSecret.test.ts src/sandboxHardening.test.ts` -> PASS (2 files, 7/7 tests)
- `pnpm check:ratchets` -> PASS (0 regressions; `ts-orphan-exports-and-stubs` 298/300, `react-compiler-bailouts` 0/0, `goat2-client-impure-imports` 0/0)
- `pnpm check:i18n` -> PASS (9 languages, 9034 keys, 0 missing, 0 problems, 0 new hard-coded UI text)
- `pnpm check:parity` -> PASS (0 findings)
- `python3 scripts/v1-lift.py --check` -> PASS (1569 lifted, 231 bridges, 69 externals, 0 problems)
- `pnpm -r typecheck` -> RUNNING / pending final HEAD re-run
- Web & Mobile targeted tests + Chromium browser artifact tests -> pending final HEAD re-run
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> NOT RUN yet (runs after commit)
- Web Light/Dark screenshots & iOS Simulator Hermes paired E2E screenshot -> NOT RUN yet

## Open Gaps

1. Complete fresh `pnpm -r typecheck` and targeted Web/Mobile/Chromium test suites.
2. Capture Light & Dark Web screenshots (GOAT Browser) and paired iOS Simulator Hermes screenshot (`GOAT Dev iPhone` + `scripts/mobile-paired-e2e.ts` + GOAT Phone Use).
3. Commit locally, pass `node scripts/check-discipline.ts origin/goat2 HEAD`, run 2 focused local review rounds to 0 P0/P1, push branch, open PR against `goat2` (do not merge), and upload exact-HEAD screenshot evidence via `scripts/pr-evidence-upload.sh`.
