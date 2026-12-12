# macOS Desktop/Web bug bundle: #5665 thread links, #5671 fast-completion notification, #5664 no-provider picker, #5660 IME Enter in onboarding forms, #5659/#5670 login-service follow-up

## Goal

Devin E2E-macOS findings on `goat2`, fixed in one PR:

- #5665 (P1): a thread link lands on the thread whether the app is running, cold-started by the link or starting up, and
  no link blanks the main window. Desktop `Copy > Thread link` writes a link this build's own registered scheme opens
  (`goat2://`, `goat2-nightly://`, ...); in a browser it writes a same-origin URL. `goat-thread://v1/<id>` stays the
  in-app format agents write and GOAT renders (owner rule: GOAT 2 never claims `goat-thread` from GOAT 1). Every
  received deep link is logged, redacted, with its decision.
- #5671: a thread created while the app watches, whose first run finishes before any running card reaches the
  notification coordinator, still posts its one completion banner (and a first ask on such a thread its input banner).
- #5664: Send with no provider opens a picker that says a provider is needed and offers Add a provider (9 locales); the
  draft stays.
- #5660: the Enter that ends a Korean (any CJK) IME composition never submits the first-run identity form or the other
  onboarding/sign-in forms; a later plain Enter submits once with the full text.
- #5659, #5670: the checks belong to the private goat-cloud login service (`/device` page, `POST /v1/oauth/<provider>/start`).
  This repository records the service's obligations in the login-service contract and the follow-up here; the PR says
  `Refs`, not `Closes`.

Dropped by coordinator decision (origin thread, 2026-12-13): #5672, fixed by open PR #5685. This bundle does not touch
`apps/web/src/state/review.ts` or the diff read path.

## Baseline & Audit Evidence

Baseline `origin/goat2` `6561eb7f60af` (2026-12-13). Issues read in full with `gh issue view <n> -R goat-si/goat`.

- Observed (built now): `pnpm --filter @goat2/web build --base=./` (the packaged desktop build, `scripts/build-dev-app.sh:887`,
  `.github/workflows/goat2-release.yml:1093`) emits `<script type="module" src="./assets/index-*.js">` in `dist/index.html`.
  Loaded at `<scheme>://app/threads/<id>`, the page asks for `/threads/assets/index-*.js`;
  `apps/desktop/src/electron/ElectronProtocol.ts:126-162` (`serveDesktopAsset`) answers a missing file with an extension and no
  `text/html` accept with 404, so no script runs and the window stays white. One-segment paths (`/settings`, #5621) resolve
  `./assets` to `/assets` and render, which is why only the two-segment thread form blanked. Thread popouts load
  `/popout/thread/<id>` (`apps/desktop/src/window/threadPopoutWindow.ts:105-116`) and hit the same relative-asset rule.
- Observed (vite dev server, base `/`, headless Chromium): `/threads/thr_abc` renders the full app; the renderer ignores
  the path (`apps/web/src/main.tsx:41` checks only `/popout/thread/`), so the path opens nothing.
- Observed: `apps/desktop/src/app/deepLinks.ts:182-198` classifies only `goat-thread://v1/<id>`, OAuth callbacks and
  same-origin app URLs; `<scheme>://threads/...` returns null silently and `<scheme>://app/threads/<id>` becomes an `app`
  link that `mainIpcHandlers.ts:480-490` (`openAppLink`) loads with `win.loadURL`. `mainReady.ts:55-60` registers only the
  channel scheme (`allowThreadProtocol` only in Dev); `scripts/build-dev-app.sh:1016-1022` declares only `$APP_SCHEME` in
  `CFBundleURLTypes`. Nothing logs a received link (`openIncomingUrl`, `mainIpcHandlers.ts:492-505`).
- Observed: `apps/web/src/sidebar/threadLinkMarkdown.ts:19-24` writes `[title](goat-thread://v1/<id>)` (remote:
  `[Thread: title](thread:<node>:<id>)`), parsed back into chips by
  `packages/goat2-client/src/shared/threadLinkPaste.ts:24-35`.
- Observed: `apps/web/src/components/ThreadNotificationCoordinator.logic.ts:84-98` skips completion and input on a first
  sighting (`if (!prior || silenced) skip(...)`, `if (!prior || options.archived) return`);
  `apps/web/src/notifications/coordinator.ts:739-818` passes `prior` undefined for every card new to the coordinator.
  Card watcher wakes are coalesced (`packages/goat2-client/src/clientSharedTypes.ts:156-161`, 250 ms, hidden-window timers
  throttled further), so a ~1.2 s first run can be first seen already idle. Cards carry `createdAt`
  (`crates/goat2-contracts/src/card.rs:836`, from the `thread.created` line).
- Observed: `apps/web/src/providers/ModelChip.tsx:713-723` falls back to the Favorites tab when no provider is enabled;
  `:869-877` prints only `providers.modelChip.starHint`.
- Observed: `apps/web/src/onboarding/OnboardingIdentity.tsx:143` submits through the native form; no Enter handler, so the
  `ime-enter-guard-missing` ratchet (`scripts/lib/ratchet-perf-safety.ts:280-363`) cannot see it. Same shape:
  `OnboardingJoinPeer.tsx:444`, `apps/web/src/auth/CloudAuthGate.tsx:649,770`. Reported Chrome/macOS Korean order
  (Chainlit #2598, OpenSearch-Dashboards #12845): `keydown` (`isComposing` or 229), `compositionend`, then a second
  `keydown` Enter with `isComposing === false` in the same key press; a `keydown` guard alone does not stop that one.
- Observed: `pen/protocol/CONTRACT.md:660-672` ("Login service") lists the client calls only; the `/device` page and
  `/v1/oauth/<provider>/start` live in goat-cloud. Pen already sends the machine `name` with `/v1/device/start`
  (`pen/internal/login/client.go:305-319`; daemon `pen/internal/daemon/account.go:1739` passes the node name).

## Plan (P, 2026-12-13)

Class **C3** (desktop protocol + deep-link contract + web copy/paste + client package parser + notification policy).
#5659/#5670 in this repo are C0 (contract text). One work phase (WP1), one PR, merge left to the coordinator.

Loop-spec: archetype satisfy-spec. Trigger: coordinator dispatch of seven E2E-macOS issues, then the coordinator's
decisions (drop #5672; channel scheme for the desktop copy, same-origin URLs on the web). Goal: the user-visible fixes
above. Non-goals: goat-cloud code, `goat-thread` OS registration or Info.plist changes, #5621 settings links, the review
diff path (#5672), mobile, merging. Verifier: Verification below. Stop: Ready PR with Fast CI and PR Evidence green on the
exact head, then `origin.report` completed. Memory: this entry. Outcomes: DONE; BLOCKED (CI or infra red outside this
diff, reported with the run); NEEDS_HUMAN (a P0/P1 that needs an owner decision). Escalation: P0/P1 left after two review
rounds, disk preflight refusal.

### Decisions

- D1 thread link URL contract. Desktop: `<own-scheme>://threads/<encoded id>[?machine=<encoded node id>]`; also accepted
  from the OS: `<own-scheme>://threads/<env>/<id>` (the mobile shape, env ignored) and the app-route form
  `<own-scheme>://app/threads/<id>[?machine=]`. Web: `<origin>/threads/<encoded id>[?machine=]`. `goat-thread://v1/<id>`
  keeps working when it arrives (Dev opt-in) and stays what agents write. A machine query becomes the cards key
  (`threadOpenKey`, `apps/desktop/src/window/threadPopoutWindow.ts:100`), which the renderer already accepts from popout
  dock-back.
- D2 no blank windows: `serveDesktopAsset` serves a missing non-HTML file under a nested route from the shortest existing
  suffix of its path inside the web root (`/threads/assets/x.js` -> `/assets/x.js`); HTML is never resolved this way, so
  the sandboxed `/live-visual-shell.html` keeps its own CSP path rule. Thread-shaped app links go through
  `deliverThreadDeepLink` (no reload); other same-origin links still load, now with their assets.
- D3 logging: one line per URL-shaped value that reaches `open-url` or `openIncomingUrl`, `deep link <scheme>://<host>: <decision>` for this app's schemes and
  `deep link <scheme>: ignored` otherwise; never the path, query or fragment (OAuth `state`/`handoff` live there), never
  non-URL argv values.
- D4 renderer: the workspace reads a `/threads/<id>[?machine=]` start path once, replaces it with `/` (keeping other query
  and hash), and opens the thread through the deep-link queue that waits for the cards (`useDesktopBridges`), on the web
  and in the desktop.
- D5 copy/paste: `threadLinkMarkdown` writes `[title](<link>)` with D1's link for this page's scheme or origin, the old
  forms where neither applies (tests, file pages). The paste parser turns `goat2*://threads/...` links and, when the caller
  passes its origin, same-origin `/threads/...` links into the same chips; mobile callers are unchanged.
- D6 notifications: a card first seen in a live pass (not the first pass, not after an outage, not a recreated epoch)
  whose `createdAt` is at or after the coordinator's first live pass minus 5 s, and whose completion (if any) is not before
  its `createdAt`, is primed as seen running with nothing open before its real observation. The first completion or ask
  then alerts once under the existing rules; outage summaries, old threads and copied/forked completions stay quiet.
- D7 picker: with no enabled provider and no search, the list area shows a provider-required panel (title, body, Add a
  provider; remote pickers say to set one up on that machine) instead of the Favorites star hint. Lives in a new
  `ModelPickerNoProviders.tsx` (ModelChip.tsx is 985 lines).
- D8 IME forms: `useImeSafeFormProps()` (onKeyDown, onKeyUp, onCompositionEnd for a `<form>`) swallows an Enter keydown
  that is composing (`isImeComposingEvent`) and the one Enter keydown that follows a `compositionend` while the key that
  ended the composition is still down; the key's keyup clears it, so a later Enter submits. Applied to the identity,
  join-peer and sign-in forms. A new ratchet `form-ime-submit-guard-missing` counts `<form onSubmit>` elements without an
  IME guard, frozen at its new count. The chat composer keeps its own rule (one Enter sends; ComposerPromptEditor tests).
- D9 login service: a "Verification page" paragraph in the contract: show the requesting machine's `name` and the user code
  with an out-of-context warning and a one-click deny before any provider redirect (#5670, RFC 8628 3.3/5.4), and throttle
  wrong user codes per source with 429 and `Retry-After` after a small number while keeping the generic 404 before it
  (#5659, RFC 8628 5.1).
- Architect consultation: folded into the A-gate (the dispatch names one independent A-gate review before build).
- D1-D8 below are amended by the A-gate folds that follow.

### A-gate round 1 (Codex gpt-6.1-terra xhigh, 2026-12-13): FAIL, folded

- P1 remote keys through `onDeepLink`: folded. Links carry the machine as its own field: `DesktopThreadDeepLink` gains
  optional `machineId` (desktop `deepLinks.ts`, `preload.cts` passes it through after a string check, web `env.d.ts`).
  Main validates thread id and machine id separately (each <=256, no separators, whitespace or control characters) and
  never builds a cards key; the renderer validates both with `sanitizeDeepLinkThreadId` and builds the key itself with
  `threadKey(id, {nodeId})`. Popout dock-back keeps sending its cards key as before. Tests: classifier returns
  `{threadId, machineId}`; a renderer test delivers a remote link over the IPC listener with two 256-character ids.
- P1 born-live evidence: folded. D6 now requires all of: a card of this host (no `machine`), first seen in a live pass
  (not the first pass, not after an outage, not a recreated epoch), named by the card watcher as an incremental change
  (`changes` present, not `all`, its key in `changes.ids`; a snapshot, reset or machine replay wakes with `all`),
  `createdAt >= liveSince` with no slack (client and host clocks are one clock on the desktop; on a remote host a clock
  behind ours only keeps today's silence), and no completion before `createdAt`. Tests: remote card, snapshot-wide pass,
  created before the first live pass, forked completion and a reconnect all stay quiet.
- P1 IME latch: folded. D8 arms only when `compositionend` fires while a key is down (keydown seen, keyup not yet), and
  swallows only a non-composing Enter keydown whose `timeStamp` is at most 40 ms after that `compositionend` (the same
  press). keyup, `focusout`, `pointerdown` and any other keydown disarm it. Blur-ended compositions never arm; a missed
  keyup cannot swallow a later press. Safari's order (`compositionend`, then a keydown with keyCode 229) is caught by
  `isImeComposingEvent`. Tests cover Chrome, Safari, blur and missed-keyup sequences, and a later Enter submitting once.
- P2 module identity (D2): kept. One page resolves every relative import against its own base, so a page loaded under
  `/threads/` never mixes `/assets/` and `/threads/assets/` for the same module; HTML is never aliased. Tests add traversal
  and the shell path. GOAT 1 `ElectronProtocol.ts:243-270` has the same index fallback and no nested-asset rule.
- P2 copied links on mobile: the shared parser change gives mobile chips for channel-scheme links too; same-origin web
  links stay text on mobile (no origin). Documented, no mobile code change.
- P2 second-instance argv: `main.ts` opens the first recognised value (`argv.some`); D3 now reads "every value that
  reaches `open-url` or `openIncomingUrl`". Fix forward if needed.
- P2 Send with no provider: added to `apps/web/src/bot-home/BotWelcomeModel.test.tsx` ("retains a starter draft and opens
  the picker on Enter"): the open picker shows the provider panel and Add a provider; the old
  `ModelChip.test.tsx` all-disabled expectation (star hint) encoded #5664 and changes to the panel; a remote picker shows
  no Add action.
- P2 ratchet: count-based like the other perf-safety ratchets, with fixture cases for spread and inline `onSubmit`.

### A-gate round 2 (same reviewer, continued): NEAR-PASS

All three P1s RESOLVED. Residuals carried into B and C: IPC tests at the 256-character bounds; remote machines' first
completions stay silent and a browser clock ahead of the host only keeps today's silence (documented, tested with a card
created before the first live pass); the 40 ms window and Safari order are checked in the unit sequences (a real-IME browser
run is NOT RUN); the built `index.html` references are relative (`./favicon.ico`, `./theme-boot.js`, `./assets/*`, checked on
the `--base=./` build), and a protocol test asserts a nested route resolves its module and its root files.

### File change map

- `apps/desktop/src/electron/ElectronProtocol.ts` (+ test): nested-route asset suffix fallback (D2).
- `apps/desktop/src/app/deepLinks.ts` (+ test): `parseAppThreadLink`, thread forms in `classifyIncomingDeepLink`,
  `describeIncomingDeepLink` (D1, D3).
- `apps/desktop/src/mainIpcHandlers.ts`, `apps/desktop/src/main.ts`: log the decision for running and pre-ready links (D3).
- `apps/desktop/src/preload.cts`, `apps/web/src/env.d.ts`: optional `machineId` on the deep-link payload (A-gate P1).
- NEW `apps/web/src/lib/threadAppLinks.ts` (+ test): link base from the page, link builder, start-path parser (D1, D4, D5).
- `apps/web/src/sidebar/threadLinkMarkdown.ts` (+ test): channel/origin link (D5).
- `apps/web/src/desktop/useDesktopBridges.ts` (+ test): start-path thread open, also without a desktop bridge (D4).
- `packages/goat2-client/src/shared/threadLinkPaste.ts` (+ test), `apps/web/src/composer/composerEditorPerf.ts`: parse the
  new links (D5).
- `apps/web/src/notifications/coordinator.ts`, `apps/web/src/notifications.test.ts`: born-live priming (D6).
- NEW `apps/web/src/providers/ModelPickerNoProviders.tsx`, `ModelChip.tsx`, `ModelChip.test.tsx`,
  `apps/web/src/bot-home/BotWelcomeModel.test.tsx`, 9 x
  `apps/web/src/i18n/translations/<locale>/providers.json` (D7).
- NEW `apps/web/src/ui-state/imeForm.ts` (+ test); `OnboardingIdentity.tsx`, `OnboardingJoinPeer.tsx`,
  `apps/web/src/auth/CloudAuthGate.tsx`, `FirstRunIdentity.test.tsx`; `scripts/lib/ratchet-perf-safety.ts` (+ test),
  `scripts/ratchets.json` (D8).
- `pen/protocol/CONTRACT.md` (D9).
- NEW `apps/web/e2e/no-provider-picker.spec.ts`: Light/Dark evidence for D7.

### Verification

- `node --test apps/desktop/src/app/deepLinks.test.ts apps/desktop/src/electron/ElectronProtocol.test.ts` (red before D1/D2).
- `pnpm --filter @goat2/web exec vitest run --project unit` on the touched web tests (red before D4-D8).
- `pnpm --filter @goat2/client` test for `threadLinkPaste`; `node --test scripts/lib/ratchet-perf-safety.test.ts`.
- `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`, `pnpm check:i18n`, `pnpm check:frontend --changed origin/goat2`,
  `pnpm check:parity`, `node scripts/check-discipline.ts origin/goat2`.
- Playwright `no-provider-picker.spec.ts` Light/Dark, uploaded with `scripts/pr-evidence-upload.sh`.
- NOT RUN (planned): packaged Nightly `open goat2-nightly://...` on macOS (needs a signed Nightly build of this head); the
  protocol, classifier and renderer paths are covered by the tests above.

## Build (B, 2026-12-13)

Commits on top of `origin/goat2` `6561eb7f60af` (red first: each new test was run and failed before its fix):

- #5665 `5a6b9e5807`: `ElectronProtocol.ts` `nestedRouteAsset` (red: `/threads/assets/app.js` answered 404);
  `deepLinks.ts` `parseAppThreadLink`, `describeIncomingDeepLink` (red: missing exports); `mainIpcHandlers.ts`/`main.ts`
  log lines, `machineId` through `preload.cts`; web `lib/threadAppLinks.ts`, `threadLinkMarkdown` (red: still
  `goat-thread`), `useDesktopBridges` start path and remote ids (red: path kept, remote ignored), shared
  `threadLinkPaste` and `composerEditorPerf` (red: no chip). `shortcuts.test.ts` now expects the origin link: the
  copy contract changed by the coordinator's decision.
- #5671 `083ac834ed`: `coordinator.ts` `bornWhileWatching` priming; `notifications/bornLive.test.ts` (red on the
  original coordinator: no completion banner, no first-ask banner).
- #5664 `4ffb6a5c35`: `ModelPickerNoProviders.tsx`, 3 keys x 9 locales; `ModelPickerNoProviders.test.tsx` and
  `BotWelcomeModel.test.tsx` (red: no panel). `ModelChip.test.tsx` no longer asserts the Favorites star hint for an
  all-off provider list: that expectation was the bug.
- #5660 `80ea6c2ce6`: `ui-state/imeForm.ts` on the identity, join-peer and both sign-in gate forms;
  `FirstRunIdentity.test.tsx` (red: the composing Return saved the name); ratchet `form-ime-submit-guard-missing` frozen
  at 36 (forms elsewhere still to audit); `ime-enter-guard-missing` now reads `./ime` inside `ui-state/`.
- `880d6ff577`: new tests moved out of files at the 1000-line cap (`file-lines-over-1000`).
- #5659/#5670 `984f3ef777`: `pen/protocol/CONTRACT.md` "Verification page".
- Evidence: `apps/web/e2e/no-provider-picker.spec.ts` (Light/Dark, fake scene 2LEV-2): Send asks for a model, the picker
  says a provider is needed, Add a provider opens Settings > Providers. Before: the original `ModelChip.tsx` shows
  "FAVORITES / Star a model to keep it here."

### goat-cloud follow-up (#5659, #5670)

The checks live in the private goat-cloud login service; this repository only states them (contract above). Open there:
show the requesting machine's `name`, repeat the user code with an out-of-context warning and offer deny on `/device`
before any provider redirect; throttle wrong codes on `POST /v1/oauth/<provider>/start` per source with 429 and
`Retry-After` (generic 404 before the threshold). Until goat-cloud ships them, both issues stay open (the PR says Refs).

## Check (C, 2026-12-13)

### C-gate round 1 on `1134562eef` (xai/grok-4.7 xhigh, anthropic/claude-opus-5-5 xhigh): both NEAR-PASS, 0 P0/P1

Folded (P2/P3):
- Picker said "no provider" while a list was loading or another machine's read failed (opus P2): `ModelPicker` gets
  `loaded`; an unloaded list shows the existing "Models are still loading" text. Test in `ModelPickerNoProviders.test.tsx`;
  `BotWelcomeModel.test.tsx` now renders with an empty (loaded) provider list, as a fresh host sends.
- Ids decoded twice (grok P2): ids from channel and app-route links (and machine ids) are already decoded;
  `deepLinkThreadKey` checks them as written and keeps the encoded check only for goat-thread ids (`x%2Fy`, `100%done` test).
- Ratchet too lenient (both): a form counts as guarded only with the IME form props spread and not overridden after the
  spread; an IME-guarded `onKeyDown` misses Chrome's second Enter. Ceiling 37 (adds the artifact workspace-save form).
- `long_only` for a born-live completion reads createdAt to completion (grok P3); malformed `<scheme>://app/threads/...`
  links are refused, not loaded (grok P3); in-message link ids follow the desktop id rule (grok P3); nested-asset fallback
  only under `/threads/` and `/popout/thread/` (opus P3); no hex fallback in `ModelPickerNoProviders.tsx` (opus P3);
  Russian remote copy says "that machine" (grok P3).

Open, recorded (P2/P3, not folded): a copied link for this machine's thread carries no machine, so opening it on another
machine lands on a missing thread (same as the old goat-thread link; follow-up: write this host's node id and map it back);
the mobile Markdown renderer (`crates/goat2-client-markdown`) does not yet render channel links in messages; a card
forgotten and re-added could alert an old completion again; a second launch with two thread URLs opens the first.

### Local proofs

- Playwright `providers.spec.ts` + `composer-enter.spec.ts`: 23 failed / 19 passed on this branch and the same 23 on
  `origin/goat2` sources (868bcae59b), no failure only here: pre-existing, outside this diff. `no-provider-picker.spec.ts`
  2/2 (Light, Dark).
- Desktop full `node --test`: 1784/1792 with 2 load-sensitive failures (`DesktopShellEnvironment` real login shell,
  `updaterHardening` relaunch helper) that pass alone (40/40); not touched by this diff.

### C-gate round 2 on `7fdce2ee8c` (fold `1634980b2d` + clean merge of `origin/goat2` `868bcae59b`): grok PASS, opus PASS

No P0/P1. Folded after: the form ratchet's override list also covers the `...Capture` handler props (opus P3). Fix-forward
(P3): a failed remote provider read shows "still loading" rather than the read's error; a second spread after the IME
form props is not seen by the ratchet.

### Gates on the merged head (`7fdce2ee8c`, plus the ratchet capture fold)

- `pnpm -r typecheck` exit 0; `node scripts/check-ratchets.ts` exit 0 (`form-ime-submit-guard-missing` 37/37,
  `ime-enter-guard-missing` 0/0, `file-lines-over-1000` 0/0); `pnpm check:i18n` 0 missing; `pnpm check:frontend --changed
  origin/goat2` ok; `pnpm check:parity` 0 findings; `node scripts/check-discipline.ts origin/goat2` 0 findings;
  `pnpm lint:oxlint` exit 0, nothing in changed files.
- apps/web unit + unit-compiled: 1193 files, 8098 passed, 0 failed. Browser project `popupPolish`, `RemoteDescendantOpen`:
  7/7. apps/desktop `node --test`: 1792 tests, 0 failed. packages/goat2-client: 2182/2182. apps/mobile
  `pastedThreadChips.test.ts` 4/4. `ratchet-perf-safety.test.ts` 12/12.
- NOT RUN: a packaged, signed Nightly opening `goat2-nightly://threads/<id>` on macOS (needs a Nightly build of this head;
  protocol, classifier and renderer are covered by the tests above); a real Korean IME in a browser (event sequences are
  unit-tested); Rust (no Rust change); the goat-cloud changes for #5659/#5670 (other repository).

### Fast CI: web entry bundle over the first-frame ceiling (merge of `origin/goat2` `dda50f1b05`)

Fast CI on `964c672a43` failed "Check the web entry bundle": the "threads with a terminal drawer" first frame was
2,962,974 B gzip against its 2,960,000 B ceiling (`apps/web/scripts/check-entry-bundle.mjs`). `origin/goat2` alone was
264 B under it; this bundle's link parsing, IME form guard, notification and deep-link code add about 2.6 KB, all of it
on paths the first frame runs. The ceiling stays as it is. Instead the account mesh join panel
(`apps/web/src/auth/AccountMeshJoinPanel.tsx`, 32 KB raw in the entry chunk), which shows only while an account join
runs, is now a `deferredSurface` in `CloudAuthGate.tsx`: starting a sign-in prefetches it, a gate opened on a join already
running fetches it on mount, and a chunk that fails to load shows `DeferredLoadFailedNotice` with a retry in its place.
`apps/web/entryIsolation.ts` now forbids it in the entry closure. Settings > Account keeps its static import (that page is
already its own chunk). The no-provider picker panel stays in the picker's chunk, so it renders with the picker.

- Before (merged tree, panel static): `node apps/web/scripts/check-entry-bundle.mjs` failed at 2,962,974 B gzip, the same
  number CI measured on the merge ref.
- After: passed, "threads with a terminal drawer" 2,958,876 B gzip (1,124 B under), "threads" 2,913,196 B, "bots"
  2,568,476 B.
- `AccountMeshJoinPanel.test.tsx` mounts the gate mid-join, so it preloads the chunk in `beforeAll` (as the command
  palette tests do); src/auth + HostedLiveAuth + onboardingO1Pitfalls + AccountSettingsPage: 13 files, 97/97.
