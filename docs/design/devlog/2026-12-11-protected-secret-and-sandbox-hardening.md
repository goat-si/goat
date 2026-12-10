# Protected Secret / Handoff UI & Zero-Exfil Artifact Sandbox Hardening

## Goal

Harden two high-risk user-facing security surfaces across Web, Mobile, and Host rendering without breaking existing GOAT 2 contracts or overlapping active PRs:

1. **4-Layer Protected Secret & Handoff UI**:
   - Enforce a 500ms clickjacking-defense arming delay after mount and after returning to active visible window focus before reveal, copy, or sensitive handoff confirmation controls become actionable.
   - Track document visibility / `AppState` active state and actual window focus independently (including Android cold-boot native `GoatSecretInput.hasWindowFocus()` snapshot + app-startup listener registration) so blurred/hidden periods stay unarmed and require a fresh 500ms settle once both become active.
   - Auto-hide any revealed secret or device code after 60 seconds (with a neutral `tabular-nums` countdown) and re-mask immediately on blur, backgrounding, or card/field focus loss.
   - Prevent passive credential exfiltration through clipboard and assistive trees (`onCopy`/`onCut` guards, safe static `aria-label`, zero secret interpolation into DOM attributes or `title` on Web; `accessibilityElementsHidden`, `importantForAccessibility="no-hide-descendants"`, masked `accessibilityValue`, and live-state revalidation before clipboard write on Mobile).
   - Maintain GOAT 2 Recessed Precision visual restraint across Light and Dark themes (monochrome neutral controls, zero one-sided accent bars, 9-locale Web and Mobile i18n coverage).

2. **Zero-Exfil Artifact & `live-html` Sandbox Hardening + Double-`rAF` Reveal**:
   - Enforce tamper-proof runtime egress lockdown (`__goatSandboxEgressLocked` checked via non-configurable/non-writable own property descriptor) unconditionally ahead of author scripts across:
     - Host-served artifact renders (`crates/goat2-host-assets/src/artifact_render/mod.rs::egress_lockdown_bootstrap` + `serve()`),
     - Host `html.render` documents (`crates/goat2-host-assets/src/html_render/scan.rs::inject_bootstrap` + `crates/goat2-host-assets/src/assets/html_bootstrap.html`),
     - Hosted web artifact delivery (`apps/web/src/artifacts/ArtifactFrame.tsx::attachHostedDocument` via unconditional `injectSandboxEgressLockdown`),
     - Web `live-html` shell (`apps/web/src/v1/seam/components/chat/liveVisualShell.ts` + regenerated `apps/web/public/live-visual-shell.html`),
     - Mobile artifact / `live-html` WebViews (`apps/mobile/src/features/threads/LiveVisualWebView.tsx`, `HtmlRenderWebView.tsx`).
   - Neutralize WebRTC (`RTCPeerConnection`, `webkitRTCPeerConnection`, `mozRTCPeerConnection`, `RTCDataChannel`), Workers (`Worker`, `SharedWorker`), `WebSocket`, `EventSource`, `navigator.serviceWorker`, `navigator.mediaDevices`, `navigator.sendBeacon`, `window.open`, and external `fetch`/`XMLHttpRequest` (`http(s):`, `ws(s):`, `//`) while keeping inline `data:`/`blob:` URIs and `MessageChannel`/`postMessage` bridges intact.
   - Tighten iframe `allow` Permissions-Policy (`ARTIFACT_IFRAME_PERMISSIONS_POLICY`), Mobile WebView ephemeral props (`incognito`, `cacheEnabled={false}`, `domStorageEnabled={false}`, cookies/geolocation/media capture denied), and double-`requestAnimationFrame` (`scheduleDoubleRafReveal`) opacity reveal to eliminate untrusted render flash.

## Baseline & Audit Evidence

- **Baseline commit**: `97315b2ae3d286de8cadc3ef3a11aaf04a3eaf69` (`origin/goat2`, 2026-12-11).
- **Pre-change findings (inferred from code + observed via tests)**:
  - `apps/web/src/v1/seam/components/chat/SecretRequestCard.tsx` toggled reveal immediately on mount with no arming delay, no 60s auto-hide timer, no blur/backgrounding re-mask, and no `onCopy`/`onCut` guards.
  - `apps/web/src/v1/seam/components/chat/HandoffCard.tsx` allowed immediate confirmation of sensitive handoff kinds (`secret`, `device_code`, `mfa`, `oauth`) with no arming settle.
  - `apps/web/src/providers/ProviderDetail.tsx` rendered `deviceCode` (`step.userCode`) in plaintext with an unguarded clipboard button; `apps/web/src/settings/secrets/SecretCreatePanel.tsx` and `SecretRowCard.tsx` lacked guarded reveal toggles.
  - `apps/mobile/src/components/ui/useSecretReveal.ts` lacked the 500ms clickjacking settle, 60s auto-hide timer, independent AppState + Android window-focus tracking, and cold-boot native focus query; `HumanHandoffCard.tsx` displayed `userCode` in plaintext without assistive-tree concealment.
  - `crates/goat2-host-assets/src/artifact_render/mod.rs`, `html_render/scan.rs`, `apps/web/src/artifacts/ArtifactFrame.tsx`, `LiveVisualFrame.tsx`, `LiveVisualFullscreenDialog.tsx`, `HtmlRenderDialog.tsx`, and Mobile `LiveVisualWebView.tsx` / `HtmlRenderWebView.tsx` lacked runtime egress lockdown ahead of author script, explicit zero-capability iframe `allow` policies, ephemeral Mobile WebView props, and double-`rAF` reveal gating.

## Decisions

1. **Shared platform-neutral modules in `@goat2/client`** (`packages/goat2-client/src/protectedSecret.ts`, `packages/goat2-client/src/sandboxHardening.ts`):
   - Pure TypeScript with zero DOM/Node/React/RN imports (`goat2-client-impure-imports` stays `0 / 0`), sharing timing constants (`500ms` arming, `60_000ms` auto-hide), label sanitization, egress URL checks, tamper-proof lockdown snippet, unconditional HTML injector, Permissions-Policy, and `scheduleDoubleRafReveal`.
2. **Zero overlap with `#5114`**:
   - Left `apps/web/public/_headers`, `apps/web/public/artifact-shell.html`, and `apps/web/src/artifacts/artifactShell.test.ts` completely untouched.
3. **Preserve phone Face ID wait responsiveness**:
   - `HandoffCard.tsx` excludes `PHONE_HANDOFF_PATH` (`handoff.phone`) from the 500ms delay so phone authentication waits remain immediately controllable from the dock.
4. **Independent review convergence**:
   - Ran independent C4 security & UI reviews (`codex/gpt-6.1-terra`, `high`) across rounds covering host-served/hosted artifact lockdown, non-canonical `<script>`-before-`<head>` documents, spoofed lock markers, independent Web/Mobile visibility + window focus tracking, Android startup native `GoatSecretInput.hasWindowFocus()` + `onInputBlur`, real `ProviderDetail` device-code wiring, Mobile clipboard live-state revalidation, and 9-locale Web + Mobile i18n catalogs.
   - Note on legacy Android binaries lacking `GoatSecretInput.hasWindowFocus()`: falls back to `AppState.currentState` active status + 500ms arming settle + startup `blur`/`focus` listener registration because Android does not replay `onWindowFocusChanged(true)` after JS initialization and defaulting an absent native query to permanently unarmed would brick display-only secret cards on older binaries; throwing native queries fail closed (`false`).

## Active Branches/SHAs

| Branch | Scope | Baseline SHA | Tip SHA |
|---|---|---|---|
| `goat/57424e5d` | 4-Layer Protected Secret/Handoff UI + Zero-Exfil Sandbox & Double-`rAF` Reveal | `97315b2ae3d286de8cadc3ef3a11aaf04a3eaf69` | Updated on final HEAD commit |

## Verification Proofs

Observed fresh on current branch (`goat/57424e5d`):

- `cargo fmt -p goat2-host-assets -- --check` -> PASS
- `cargo test --locked -p goat2-host-assets` -> PASS (225 unit + 12 `html_csp_and_fragment` + 6 `write_gate` = 243 passed, 0 failed, 1 ignored)
- `pnpm --filter @goat2/client exec vitest run src/protectedSecret.test.ts src/sandboxHardening.test.ts` -> PASS (2 files, 8/8 tests)
- `pnpm --filter @goat2/web exec vitest run --project unit --project unit-compiled ...` (11 affected files including `SecretRequestCard.protected.test.tsx`, `ProvidersMode.remoteScope.test.tsx`, `SecretsSettingsPage.test.tsx`, `phoneWaitHandoff.test.tsx`, `mcpCards.test.tsx`, `ArtifactFrame.hardening.test.tsx`, `liveVisualShell.test.ts`, `LiveVisualFrame.p1.test.tsx`) -> PASS (11 files, 92/92 tests)
- `pnpm --filter @goat2/web exec vitest run --project browser src/artifacts/ArtifactFrame.browser.test.ts src/artifacts/artifactShell.browser.test.ts src/v1/seam/components/chat/compiledChatCards.browser.test.tsx` -> PASS in real Chromium (3 files, 16/16 tests, including live hosted egress lockdown + storage bridge round-trip and non-canonical preceding-script spoof resistance)
- `pnpm --filter @goat/mobile exec vp test run --project unit --project react ...` (9 files including `catalogs.test.ts`, `useSecretReveal.test.tsx`, `LiveVisualWebView.hardening.test.tsx`, `HumanHandoffCard.test.tsx`, `SecretRequestCard*.test.tsx`, `SecretTextInput.android.test.tsx`, `HtmlRenderWebView.test.tsx`) -> PASS (9 files, 65/65 tests)
- `pnpm -r typecheck` -> re-verified on exact final HEAD before PR open
- `pnpm check:ratchets` -> re-verified on exact final HEAD before PR open
- `pnpm check:i18n` -> PASS (9 languages, 9034 keys, 0 missing, 0 problems, 0 new hard-coded UI text)
- `pnpm check:parity` -> PASS (0 findings)
- `python3 scripts/v1-lift.py --check` -> PASS (1569 lifted, 231 bridges, 69 externals, 0 problems)
- `node scripts/check-discipline.ts 97315b2ae3d286de8cadc3ef3a11aaf04a3eaf69 HEAD` -> PASS (0 findings)
- Web Light & Dark screenshots captured via GOAT Browser (`v1-html-render` hardened frame) and uploaded via `scripts/pr-evidence-upload.sh` from exact HEAD.
- Mobile iOS Simulator Hermes Dev build (`APP_VARIANT=development`, `PEN_CHANNEL=dev`) built from PR head, installed on shared simulator, paired to isolated scratch GOAT Dev host via `scripts/mobile-paired-e2e.ts`, verified past splash into populated `Pairing report visual` thread with 0 React Native JS errors, captured via GOAT Phone Use, and uploaded via `scripts/pr-evidence-upload.sh` from exact HEAD.
- `NOT RUN:` Android Gradle/emulator runtime build of `GoatSecretInputModule.kt` (verified statically and via Mobile JS/React tests; Android binary compilation runs in cross-platform CI).

## Open Gaps

- None blocking PR review/merge. Cross-platform CI validates Android Kotlin build alongside full Rust/TS suites on merge.
