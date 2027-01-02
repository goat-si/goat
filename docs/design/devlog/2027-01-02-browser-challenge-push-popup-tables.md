# Browser challenge probes, push-based extension popup, and table/OOPIF scripts

Base: `926123a41db` (`origin/goat2`).

## Scope

1. **Detect-only bot-challenge signatures** (`packages/browser-core/src/page-scripts/challenge_probe.js`):
   - Added strictly detect-only signatures (zero clicking, solving, or token value reads) for AWS WAF CAPTCHA (`awswaf`), GeeTest v3/v4 (`geetest`), FriendlyCaptcha v1/v2 (`friendlycaptcha`), and Akamai Bot Manager interstitials/overlays (`akamai`).
   - Enforced hostname validation via `URL` parsing (`under()` / `urlUnder()`) to block spoofed domains (`*.evil.test`), dot-prefixed FriendlyCaptcha status sentinel checks (`.UNSTARTED`, `.SOLVING`, `.EXPIRED`, ...), nested GeeTest container deduplication in `answered()`, and passive SDK/sensor exclusion (`edge.sdk.awswaf.com/.../jsapi.js`, `/_bm/sensor.js`).
2. **Push-based extension popup** (`apps/chrome-extension/src/popup/popup.ts`, `apps/chrome-extension/src/popup/popupSubscription.ts`, `apps/chrome-extension/src/popupPortHub.ts`, `apps/chrome-extension/src/backgroundState.ts`, `apps/chrome-extension/src/backgroundRoutes.ts`, `apps/chrome-extension/src/protocol.ts`, `apps/chrome-extension/src/chrome-types.d.ts`):
   - Replaced the 1.5s `setInterval` poll in `popup.ts` with a push-based `chrome.runtime.connect({ name: "goat.ui.popup" })` subscription, bounded exponential reconnect on mid-session disconnect, safe one-shot `sendUiMessage` fallback when `runtime.connect` is unavailable or unsupported, and listener/port cleanup on `pagehide`/`unload`.
   - Wired `chrome.runtime.onConnect` synchronously via `rehydrateSessionStateHelper` (`backgroundState.ts` -> `popupPortHub.ts`) with strict `port.sender?.id === api.runtime.id` validation, `WeakMap`-scoped multi-controller isolation, coalesced snapshot delivery on badge/session/UI/lifecycle updates, and zero edits to `background.ts`.
3. **Semi-structured HTML table & bulletin extraction** (`crates/goat2-screen-cell/src/extract_page.js`):
   - Added cached HTML5 2D logical table grid resolution (`colspan`, `rowspan`, `rowspan="0"` within `thead`/`tbody`/`tfoot` row groups) for positional cell selectors (`td`, `th`, `td + td`, `nth-child`, `nth-of-type`, `first/last-child`) and whole-row reads.
   - Added label-value bulletin formatting for `<th>`/`<td>` bulletin tables (multi-pair, `colspan`, `rowspan`-carried headers) and `<dl>` `<dt>`/`<dd>` containers while preserving editor masking (`false`) and host secret-redaction witness text (`pieces`/`marks`) across carried-in `rowspan` cells.
   - Kept stripped `extract_page.js` at 15,655 chars (729 chars headroom under the 16,384-char evaluate cap) and verified `checkBlockedEvaluateExpression` returns `{ blocked: false }`.
4. **Admitted cross-origin OOPIFs in in-page waits** (`packages/browser-core/src/page-scripts/page_wait.js`):
   - Extended selector waits (`matchesOf`), text waits (`textPlace`), and `MutationObserver` registration to enter accessible child frames when same-origin or explicitly admitted via `args.admittedOrigins` / `args.admittedFrames` while keeping unadmitted frames fenced and catching `SecurityError` on cross-process OOPIFs.
   - Added cross-frame `hostFrame` rect translation for viewport checks and optional `args.clip`/`offsetX`/`offsetY`/`scale` geometry for direct execution inside an admitted OOPIF isolated world.

## Verification

- `pnpm --filter @goat2/browser-core test` (151 passed) and `pnpm --filter @goat2/browser-core typecheck`.
- `pnpm --filter @goat2/secret-redaction test` (661 passed).
- `pnpm --filter @goat2/chrome-extension test` (195 passed), `typecheck`, `build`, and `node apps/chrome-extension/scripts/lint-bundle.mjs`.
- `cargo test --locked -p goat2-screen-cell --test evaluation --test review_regressions` (11 + 62 passed).
- `cargo test --locked --lib -p goat2-host-screen scripts::tests` (7 passed) and `capabilities_ax_download` (4 passed).
- `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2`.
- NOT RUN: full workspace Rust test suite, live Chromium E2E against external vendor CAPTCHA endpoints, and packaged Desktop app build.
