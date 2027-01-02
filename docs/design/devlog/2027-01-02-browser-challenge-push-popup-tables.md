# Browser challenge probes, push-based extension popup, and table/OOPIF scripts

Base: `926123a41db` (`origin/goat2`).

## Scope

1. **Detect-only bot-challenge signatures** (`packages/browser-core/src/page-scripts/challenge_probe.js`):
   - Added strictly detect-only signatures (zero clicking, solving, or token value reads) for AWS WAF CAPTCHA (`awswaf`), GeeTest v3/v4 (`geetest`), FriendlyCaptcha v1/v2 (`friendlycaptcha`), and Akamai Bot Manager interstitials/overlays (`akamai`).
   - Enforced hostname validation via `URL` parsing (`under()` / `urlUnder()`) to block spoofed domains (`*.evil.test`), DOM-marker completion checks for FriendlyCaptcha (`data-state="completed"` / `.frc-success`, zero reads of response input `.value` getters), nested GeeTest container deduplication in `answered()`, and passive SDK/sensor exclusion (`edge.sdk.awswaf.com/.../jsapi.js`, `/_bm/sensor.js`).
2. **Push-based extension popup** (`apps/chrome-extension/src/popup/popup.ts`, `apps/chrome-extension/src/popup/popupSubscription.ts`, `apps/chrome-extension/src/popupPortHub.ts`, `apps/chrome-extension/src/backgroundState.ts`, `apps/chrome-extension/src/backgroundRoutes.ts`, `apps/chrome-extension/src/protocol.ts`, `apps/chrome-extension/src/chrome-types.d.ts`):
   - Replaced the 1.5s `setInterval` poll in `popup.ts` with a push-based `chrome.runtime.connect({ name: "goat.ui.popup" })` subscription, bounded exponential reconnect on mid-session disconnect, safe one-shot `sendUiMessage` fallback when `runtime.connect` is unavailable or unsupported, and listener/port cleanup on `pagehide`/`unload`.
   - Wired `chrome.runtime.onConnect` synchronously via `rehydrateSessionStateHelper` (`backgroundState.ts` -> `popupPortHub.ts`) with strict `port.sender?.id === api.runtime.id` validation, `WeakMap`-scoped multi-controller isolation, coalesced snapshot delivery on badge/session/UI/lifecycle updates, and zero edits to `background.ts`.
3. **Semi-structured HTML table & bulletin extraction** (`crates/goat2-screen-cell/src/extract_page.js`):
   - Added cached HTML5 2D logical table grid resolution (`colspan`, `rowspan`, `rowspan="0"` within `thead`/`tbody`/`tfoot` row groups) for positional cell selectors (`td`, `th`, `td + td`, `nth-child`, `nth-of-type`, `first/last-child`) and whole-row reads.
   - Added label-value bulletin formatting for `<th>`/`<td>` bulletin tables (multi-pair, `colspan`, `rowspan`-carried headers) and `<dl>` `<dt>`/`<dd>` containers while preserving editor masking (`false`) and host secret-redaction witness text (`pieces`/`marks`) across carried-in `rowspan` cells.
   - Kept stripped `extract_page.js` at 13,615 chars (1,758 chars headroom on a worst-case 12-column `collect()` continuation under the 16,384-char evaluate cap) and verified `checkBlockedEvaluateExpression` returns `{ blocked: false }`.
4. **Admitted cross-origin OOPIFs in in-page waits** (`packages/browser-core/src/page-scripts/page_wait.js`, `packages/secret-redaction/src/pageWitness.ts`, `crates/goat2-host-screen/src/direct_cdp/{scripts.rs,oopif.rs,ops_wait.rs}`):
   - Extended selector waits (`matchesOf`), text waits (`textPlace`), and `MutationObserver` registration to enter accessible child frames when same-origin or explicitly admitted via `args.admittedOrigins` / `args.admittedFrames` while keeping unadmitted frames fenced, blocking sensitive `<input>`/`<textarea>` values and labels, applying scaled-frame viewport translation, and catching `SecurityError` on cross-process OOPIFs.
   - Wired production `ops_wait.rs` + `oopif.rs` (`admitted_wait_frames`, `probe_admitted_oopifs`) to supply policy-checked `admitted_origins` and probe admitted OOPIF isolated worlds with `DOM.getFrameOwner`/`DOM.getBoxModel` clip+scale geometry, `sweep_secrets`, `text_overlaps_secret`, and `sees_all_dots` guards.

## Round 1 independent review fixes (`c9dae97a17` -> HEAD)

Addressed all 6 P1 and 5 P2 findings from independent review:
- **Redaction context in `extract_page.js`**: switched data-row join to `\t` (preserving whitespace-based Bearer/Basic/CLI rules), bulletin join to `\n` (preserving line-start header rules), skipped `:` after auth/flag/`=` keys (`noCol`), added carried-in `rowspan` origin `<tr>` text to witness `forms`, withheld whole-row reads carrying cells from secret-cued origin rows, tightened CSS `cellIn` (`:is(td|th)` only; bare `td <tail>` scans cells in order), and reduced stripped script size to 13,615 chars.
- **Sensitive inputs & scaled frames in `page_wait.js`**: excluded `<input>`/`<textarea>` text/labels from frame `textPlace` scans (reading `.value` only on `submit|button|reset`) and applied frame scale + border/padding + content-box clipping in `boxInView`.
- **Production OOPIF wait admission**: added `admitted_origins`/`offset_x`/`offset_y`/`scale`/`clip` to `PageWaitArgs` (`pageWitness.ts`, `scripts.rs`), `admitted_wait_frames` in `oopif.rs`, and `probe_admitted_oopifs` in `ops_wait.rs`, verified in real Chromium (`oopif_tests.rs`).
- **Pause persistence retry & monotonic snapshots**: added targeted `syncPauseRetry` (1,500ms retry only while `agentPaused && !agentPauseSaved`), broadcast snapshot when `isAgentPauseSaved` flips in `backgroundRoutes.ts`, and monotonic `generation` guarding in `popupPortHub.ts`.
- **Challenge probe isolation & zero token reads**: checked `frcSolved` via `charCodeAt(0) !== 46` without copying/trimming token text, isolated per-widget `answeredByName` across peer widgets and separate token names, restricted Akamai `/_sec/` detection to `url.pathname`, and gated `#sec-if-cpt-container` / `iframe#sec-cpt-if` through visible `ofElement`.

## Round 2 independent review fixes (`e9649b1fa7` -> HEAD)

Addressed all 4 P1 and 3 P2 findings from Round 2 review:
- **Split card witness preservation in `extract_page.js`**: added linear `cardRe` check on combined cell text and carried origin rows so split 13–19 digit card numbers fall back to raw `row.innerText` (preserving original witnesses) or withhold carried rows, and guarded leading `=` / trailing `-` keys in `noCol`; stripped size 13,852 chars (1,685 chars headroom on 12-col `collect()`).
- **Fenced same-origin descendants in OOPIFs**: added `allowSameOriginFrames` (`page_wait.js`, `pageWitness.ts`, `scripts.rs`), exact live `doc.URL` matching on `admittedFrames` rules, and host-enumerated non-fenced `admitted_subframes` in `oopif.rs`; `ops_wait.rs` passes `allow_same_origin_frames: Some(false)` to child OOPIFs and exact `admitted_frames` to the main frame, verified in real Chromium (`"Pay now"` inside widget `/checkout` returns `met: false`).
- **Child secret fencing in `ops_wait.rs`**: swept child secrets once per iteration via `oopif::sweep_secrets` and checked `known_and_seen_secrets` (including child secrets stored in `seen_secrets`).
- **Single value-getter read in `challenge_probe.js`**: `frcSolved` reads `field.value` once into a local binding before checking type, non-emptiness, and `charCodeAt(0) !== 46`.
- **Offscreen OOPIF clip & same-process/late frames**: intersected OOPIF `DOM.getBoxModel` clip with `Page.getLayoutMetrics` layout viewport `(vw, vh)`, removed the `frame_sessions.is_empty()` early return in `admitted_wait_frames`, and sliced `wait_for` at 200ms so late-attaching frames are discovered during the wait.
- **Pause retry starvation in `popupSubscription.ts`**: preserved an already-armed `pauseRetryTimer` when repeated unsaved snapshots arrive instead of cancelling and resetting it.

## Round 3 independent review fixes (`c79cfc3426` -> HEAD)

Addressed all 3 P1 findings from Round 3 review:
- **Multi-`<dd>` Bearer and preformatted split-card witnesses (`extract_page.js`)**: joined adjacent `<dd>` values with `' '` when the preceding value ends with a `noCol` cue (e.g., `Bearer`) or the next starts with `'='`, ran `cardRe` against whitespace-collapsed `flat(joined)` / `flat(it(o))`, and fell back to raw `row.innerText` when header lines appear at start-of-line in non-carried rows; stripped size 14,052 chars (1,497 chars headroom on 12-col `collect()`).
- **Post-probe secret fencing (`ops_wait.rs`)**: re-swept child frame secrets via `oopif::sweep_secrets` and re-evaluated `known_and_seen_secrets` AFTER `probe_admitted_oopifs` returns so secrets appearing during a child probe cannot bypass fencing.
- **Zero token-value reads on FriendlyCaptcha (`challenge_probe.js`)**: replaced `frcSolved` `.value` inspection with non-token DOM completion markers (`data-state="completed"`, `.frc-success`); regression test asserts `0` reads of the response input's `.value` getter.

## Round 4 independent review fixes (`d4198af25b` -> HEAD)

Addressed all 3 P1 findings from Round 4 review:
- **Carried-row header lines (`extract_page.js`)**: applied `hdrLine` unconditionally to both carried and non-carried rows (withholding carried rows with `Cookie:`/`Authorization:` headers via `false` and preserving original witnesses on non-carried rows via `null`).
- **Post-sweep coverage enforcement (`ops_wait.rs`)**: tracked `matched_child` from `probe_admitted_oopifs` and checked post-probe `sweep_secrets` coverage for the matched child (or all admitted children on negative waits), failing closed if any required post-sweep is missing/incomplete.
- **Zero token-value reads & visible completion markers (`challenge_probe.js`)**: switched GeeTest v3/v4 and FriendlyCaptcha completion detection to visible, non-zero-size, widget-local DOM markers (`hasVisibleMarker` / `visibleMark`), rejecting hidden or zero-size pre-rendered success elements while performing strictly zero reads of response token `.value` getters (`gtReads === 0`, `frcReads === 0`).

## Verification

- `pnpm --filter @goat2/browser-core test` (151 passed) and `pnpm --filter @goat2/browser-core typecheck`.
- `pnpm --filter @goat2/secret-redaction test` (661 passed) and `pnpm --filter @goat2/secret-redaction typecheck`.
- `pnpm --filter @goat2/chrome-extension test` (195 passed), `typecheck`, `build`, and `node apps/chrome-extension/scripts/lint-bundle.mjs`.
- `cargo test --locked -p goat2-screen-cell --test evaluation --test review_regressions` (11 + 62 passed).
- `cargo test --locked --lib -p goat2-host-screen direct_cdp::scripts::tests` (7 passed), `direct_cdp::oopif` (8 passed, including real-Chromium OOPIF `wait_for` with fenced `/checkout`), `direct_cdp::ops_wait` (13 passed), and `capabilities_ax_download` (4 passed); `0` `.dSYM` bundles.
- `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2`.
- NOT RUN: full workspace Rust test suite, live Chromium E2E against external vendor CAPTCHA endpoints, and packaged Desktop app build.
