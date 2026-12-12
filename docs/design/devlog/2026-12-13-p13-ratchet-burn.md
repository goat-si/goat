# 2026-12-13 P13 ratchet burn: hot-map-subscriptions, loop-string-concat, unwired-stub-placeholders

Lane: P13-Ratchet-Burn. Base `e4d2a513d27` (origin/goat2, contains `a99696f0cce6` sharded opt-in CI). Branch `goat/1bfc2ca8`.
Out of bounds: `apps/web/src/runtime-overrides/**` (P13-3), `apps/web/src/surfaces.ts` (P14-5) and `apps/mobile/**` (no
mobile production file changes in either PR).

## Baseline (measured on base with `measureRepoRatchets`, scripts/lib/ratchets.ts)

| Ratchet | Ceiling | Measured | Target |
|---|---|---|---|
| hot-map-subscriptions | 31 | 31 (29 apps/web, 2 apps/mobile) | 0 |
| loop-string-concat | 217 | 217 (181 outside apps/mobile, 1 of them in runtime-overrides) | 37 planned, 40 reached (below) |
| unwired-stub-placeholders | 35 | 35 (30 `Unshipped::*` uses in Rust, 5 literals) | 27, rest needs product or owner decisions (below) |

## Class

C2 for WP1 (TypeScript, behavior-preserving refactors across apps/web, apps/desktop, apps/chrome-extension and packages/*,
one new apps/web hook helper). C3 for WP2 (Rust: an internal trait in goat2-host-ports changes shape; every WsHost test
double follows). No wire, MCP schema or persisted-state change in either.

## WP1 (PR 1, TypeScript): hot-map-subscriptions 31 -> 0, loop-string-concat 217 -> 37

### Ceilings first (red)

Lower `hot-map-subscriptions` to 0 and `loop-string-concat` to 37 in `scripts/ratchets.json` before any fix:
`pnpm check:ratchets` fails on base (31 > 0, 217 > 37). Green when the fixes land. Every finding is fixed in code except the
two apps/mobile false positives below, which get a reviewed exemption (reported as two exemptions, not two fixes); the
detector rules themselves do not change.

### hot-map-subscriptions

Two kinds of findings:

1. Hooks over `useSyncExternalStore` that return a whole snapshot (`useHostedWorkspaceStore`, `useHostedAuthStore`,
   `useHostedQrLoginStore`, `useHostedVersionStore`, `useCloudAccountStore`, `useCloudAccountManageStore`,
   `useSnoozeSettingsStore`) and one zustand store read whole (`useThreadFindStore()`). Each hook takes a selector
   (typed), built on one helper `apps/web/src/lib/selectedSnapshot.ts` with zustand `useStore`'s semantics
   (`useSyncExternalStore(subscribe, () => selector(getSnapshot()), () => selector(getServerSnapshot()))`). Call sites
   select the fields they read: a primitive or one stable member, or several fields under zustand's `useShallow`, which
   returns the previous object while the fields are equal, so getSnapshot stays cached (a selector that returns a fresh
   object without `useShallow` is the detector's own finding). The detector cannot see the wrapper's internals, so the
   helper's tests pin: repeated reads of one snapshot return the same value, a `useShallow` object selection keeps its
   identity across an emit that leaves its fields equal and re-renders on a change, an unselected field change does not
   re-render (red against a whole-snapshot read), a selector or key change re-selects, an emit between render and
   subscribe is seen, and StrictMode renders the same. `useCloudAccountStore(enabled)` keeps its boolean form; the two
   callers that read it whole with no argument move to the selector form `useCloudAccountStore(selector, enabled?)`.
2. zustand selectors that return a whole keyed collection (`byThreadKey`, `activityByTabId`, `summariesByThreadId`,
   `draftThreadsByThreadKey`, `entries`, `groups`, `byThreadId`, `threadLastVisitedAtById`, `uploadsByImageId`).
   Each selects what the component derives from it: the entry for its key (`state.byThreadId[threadId]`), or the derived
   list/flags under `useShallow` (for example the draft thread keys in ChatTerminalDrawers, the open browser tab ids
   that Goat2BrowserHost re-renders for). Where a component renders every entry (the stash menu, a review group list),
   the selection stays the collection under `useShallow` only when the component reads all of it, and says so.

apps/mobile, two findings, false positives: `existing-thread-settings-route.tsx` calls its file-local context reader
`useExistingThreadSettingsRouteStore()` (`use(Context)` of a store object the provider creates once with `useState`); the
session subscription is the explicit `useSyncExternalStore(store.subscribe, store.getSession)` beside it. Renaming it would
only dodge the pattern (A-Gate P1), so the file is not touched. Instead the detector gets an exact, reviewed exemption list in
the repo's allowlist pattern (`PRE_EXEC_ALLOWLIST`, `PLACEHOLDER_WAIT_STATES`): `HOT_MAP_CONTEXT_READERS` in
`scripts/lib/ratchet-perf-safety.ts`, keyed by file, naming the hook, the exact call count and the reason. A call is
exempt only in that file, for that hook, up to that count, and only while the hook's own function declaration in the same
file is a context read: either `return use(X)` / `return useContext(X)`, or exactly the guarded form
`const v = use(X); if (!v) { throw ... } return v;` (one identifier argument, a then-block holding only a throw, no else, the
same binding returned untransformed); any other statement, call, subscription or transformed return makes the calls
findings again; an entry whose file is gone, whose hook no longer reads context or
whose count is above the calls left is a finding (stale check). Red first in `scripts/lib/ratchet-perf-safety.test.ts`: a
context reader is exempt only with its entry, a second call past the count, a hook that subscribes, and a stale entry are all
findings.

Proof: the helper's tests above, the existing component and hook tests for every touched file, `pnpm check:ratchets`
(`react-compiler-bailouts` 0 and `manual-memo-hooks` <= 25 stay; no useMemo/useCallback added).

### loop-string-concat

180 sites in about 80 files (the runtime-overrides one stays). Each becomes `parts.push(...)` then one `join("")`, or
`text.slice(start, end)` only where the loop copies an unbroken range of the input unchanged (no skipped, escaped or
converted character inside the range, UTF-16 index walk on both sides), or a bounded-chunk byte conversion
(`String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000))`-style, never an unbounded spread) for byte-to-binary loops.
Not allowed (they keep the O(n^2) copy and only escape the detector): `reduce((a, b) => a + b, "")`, template-literal
reassignment (``out = `${out}x` ``), moving the `+=` into a helper called per iteration. Output must be byte-identical: every
changed function keeps its existing tests, and a function with no test gets a characterization test written against base
first (passes on base and after) covering the edges the rewrite could move: empty and large input, surrogate pairs and lone
surrogates where text is walked, chunk boundaries for byte loops (packages/browser-core `tab_fetch.js`: the first-1024-byte
PDF sniff and a signature split across chunks). Page scripts stay self-contained (no imports) and get a test that evaluates
the script source on its own.

Work split (no file in two slices; workers do not commit):

- Slice A (packages): goat2-client, shared, client-runtime (not runtime-overrides), contracts, pen-protocol.
- Slice B: secret-redaction, browser-core (page scripts keep plain ES5-safe syntax), channels-bridge, apps/chrome-extension,
  apps/desktop.
- Slice C: apps/web (not runtime-overrides, not surfaces.ts).
- Lane owner: hot-map-subscriptions, the ceilings, this devlog.

### WP1 gates

`pnpm -r typecheck`, the test suites of each touched package (`pnpm --filter <pkg> test`), `pnpm check:ratchets`,
`pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2 HEAD`,
`node scripts/check-surface-parity.ts`, `pnpm lint:oxlint`. Light/Dark Chromium screenshots of surfaces with touched
components for PR Evidence. CI labels: `ci:web`, `ci:mobile` (packages that apps/mobile consumes change; no apps/mobile file
changes, so PR Evidence needs Chromium screenshots, not the simulator proof).

## WP1 result

| Ratchet | Before | After | Ceiling |
|---|---|---|---|
| hot-map-subscriptions | 31 | 0 (29 fixed, 2 reviewed exemptions) | 31 -> 0 |
| loop-string-concat | 217 | 40 | 217 -> 40 |

Red: with the ceilings lowered first, `pnpm check:ratchets` failed (`hot-map-subscriptions 29 / 0`, `loop-string-concat 170 / 37` mid-way,
exit 1). Green: see Verification.

### hot-map-subscriptions, per site

Snapshot hooks now take a selector (`apps/web/src/lib/selectedSnapshot.ts`, six tests, also under React Compiler in
`unit-compiled`); `useCloudAccountStore(enabled)` keeps its boolean form for its other callers.

| Site | Now reads |
|---|---|
| GeneralSettingsSnooze.tsx | settings, status, unknownPresetCount (one selector each; it shows all three) |
| app/Workspace.tsx (hosted workspace) | active, gate, mobileView. The top-bar cluster, the hub-offline banner and the full-screen overlays moved into `app/hostedGate.tsx` components that read their own fields, so host lists and lite threads no longer re-render the workspace root |
| app/Workspace.tsx (hosted auth) | status, error and the temporary session's expiry. The auth clock (`nowMs`, emitted every tick) re-renders only `HostedTempSessionCountdown` |
| auth/CloudAuthGate.tsx | QR login phase |
| hosted/HostedConnectionPill.tsx | updateAvailable and latest (update pill); running (connection pill) |
| hosted/HostedQrLoginPanel.tsx | the seven fields it shows (not qrSessionId, nonce, fakeMode) |
| settings/AboutSettingsPage.tsx | running, latest, updateAvailable, checking, error (not lastCheckedAt) |
| settings/AccountSettingsPage.tsx | hosted auth status, session, error (not the clock); the six account-manage fields it shows |
| settings/onboarding/SetupChecklistSection.tsx, fleet/FleetControlBand.tsx | account data (and skippedLocal) |
| fleet/RemoteMcpConnectBand.tsx | hosted active |
| timeline/ThreadFind.tsx | threadKey, query, start, focusRequestId, requestId (not offset, navigationId, localSelection, which change while stepping) |
| timeline/ThreadStatusLineBanner.tsx | this thread's local visit time |
| browser/hostedBrowserTabs.ts (`useGoat2HostedBrowserTab`) | this thread's browser state and its open preview ids |
| browser/Goat2BrowserHost.tsx | ids of tabs with activity (not the counters); the open preview surface keys (not every right-panel change) |
| components/chat/ChatTerminalDrawers.tsx | draft thread keys |
| forge/usePrReview.ts | this review scope's groups |
| useComposerAttachmentUploads.ts | upload states of this draft's attachments (an attachment added after the render falls back to `readAttachmentUpload`, as a missing state already did) |
| Goat2BrowserHost.tsx (tabs by thread), agentCursorStore.ts (cursor summaries), preview/SpacesChip.tsx (tabs and panels), sidebar/ThreadSidebarList.tsx (visit times, through `useThreadLastVisitedTimes` in `uiStateStore.ts`), composer/useThreadComposerState.ts (stash entries), hooks/usePullRequestLinking.ts (links by thread) | Whole-collection consumers: each draws or answers for every entry, so the selection stays the collection under `useShallow` (it skips only emits that leave the entries equal) and a comment says why. No render saving is claimed for these seven |
| apps/mobile existing-thread-settings-route.tsx (2 calls) | Reviewed exemption `HOT_MAP_CONTEXT_READERS`; file untouched |

oxlint's stricter `goat2/store-selector-hygiene` (`.oxlintrc.json`) follows the same change: the six snapshot hooks that take a
selector now leave its `selectorlessHooks` list (only `useCloudAccountStore`, which keeps its boolean form, stays), and
ThreadFind.tsx and ThreadStatusLineBanner.tsx leave the warn-only override, so their selectors are checked at error level.
The one whole-map read it still warns about moved with the sidebar's visit times into `useThreadLastVisitedTimes`
(`uiStateStore.ts`, now the override's only file); ThreadSidebarList.tsx stays at the 1000-line cap the `goat2` tip
brought it to. Looking each row's visit time up per row is the follow-up that clears that warning.

### loop-string-concat

180 sites rewritten with parts arrays and one join, ranges sliced from the source where the loop copied an unbroken range
(secret-redaction's cookie-guard tokenizer, diff tree paths), bounded byte chunks for binary strings, and for the shell
tokenizer (`packages/goat2-client/src/work-log/commandParsing.ts`) a per-character state for the Windows-path test the
loop used to run as a regex over the whole token at every backslash. Equivalence evidence beyond the existing suites:

- `tokenizeShellCommand`: a differential test against the base tokenizer (copied into the test) over handpicked
  Windows/relative paths and 5,000 seeded random inputs; it fails when the path check is mutated (dropping the "." state).
- `tokenizeJsForCookieGuard` (secret-redaction): base vs new over 200,000 seeded random inputs, 0 differences, and a
  300,000-character input 4.7x faster under V8 (852 ms vs 182 ms for 20 runs). Run once from a scratch script, not kept.
- New characterization tests (written first, passing on base) for every changed function without one.

After merging `goat2` at `44433b5eb3e` (P13-3 landed and moved the web's device stream to `apps/web/src/device/stream.ts`), its
Android `sendText` got the same rewrite as `packages/client-runtime/src/device/stream.ts`, pinned for both copies by
`stream.androidText.test.ts` (whole-character frames of at most 300 UTF-8 bytes, 64-frame cap; passes on base and after).

Left (40): 36 in apps/mobile (out of this lane), 3 in
`packages/browser-core/src/page-scripts` (Chromium page scripts whose byte-identical copies in
`crates/goat2-host-screen/src/direct_cdp/js` are pinned by SHA-256 in `browserCore.test.ts`), 1 in
`packages/browser-core/src/shared/secretForms.ts` (`_compileSkeletonForms`, a private path nothing calls, so no
characterization can reach it).

## WP2 (PR 2, Rust): unwired-stub-placeholders 35 -> 27

Triage of all 35 (base line numbers):

| Findings | Disposition |
|---|---|
| `goat2-host-ports` api.rs:286 (`watch_projects` default); `goat2-host-ws` dispatch.rs:219 attention, :224 project clones, :250 settings; dispatch_rest.rs:180 fleet, :190 fleet summary, :211 host status; peer/panel.rs:344 peer settings | Dead in the product: `impl WsHost for Host` (goat2-host-core ws_host.rs) always serves these feeds; only WsHost test doubles reach the trait defaults and the `Unshipped::Feed` arms. Remove the defaults: `watch_attention`, `watch_project_clones`, `watch_settings`, `watch_host_status` return their receiver (no Option); `watch_projects` keeps its `Result` (forge can refuse) and loses only its default; every test double implements them (test code). The refusal arms go. Production callers that change with the signatures: ws/remote_app.rs, ws/feeds_status.rs, dispatch_rest.rs (fleet usage keeps its own capability refusal, `serves_fleet_usage`), peer/panel.rs (computer-use settings stay fail-closed); each keeps a test. -8 |
| goat2-parity mesh30/server.rs:38 | Kept: the fake still refuses those subscriptions; new wording would only hide it (A-Gate P1). |
| dispatch.rs:205 (inbox), dispatch_rest.rs:273 (phones) | Kept: the product host has no inbox feed during restart recovery and fills phones in a OnceLock; the Option is real. |
| execute_11_13.rs:97,126,232,258; schedule_writes.rs:396,410,419; validate.rs:575,578,593,600; remote_symmetry.rs:294 | Unshipped `freshSession` and webhook schedules. Product work. Kept. |
| thread_actions.rs:100,132; authorize.rs:38,64 | Unshipped checkpoint fork and merge-back. Kept. |
| mcp_ops.rs:225; authorize.rs:173 | Unshipped cross-thread attachments. Kept. |
| peer_launch.rs:70; ports mcp/remote_dispatch.rs:108 | `reportDelivery: "inbox"`: refused on every path, GOAT 1 has no such mode. Owner decision: define it or drop the enum value (MCP schema change). Kept. |
| checkpoint lists.rs:211; remote_panel unary.rs:87 | `DiffScope::ToolCall` fallback (contract decision) and the text hosts older than 2026-12-06 send (wire compatibility). Kept. |
| apps/web host/remoteAction.ts:13; apps/mobile UsageRouteSections.tsx:279 | Remote project settings are not forwarded by any host; per-model daily usage does not exist in the data. Kept. |

Ceiling: 35 -> 27. Proof: `cargo test -p goat2-host-ports -p goat2-host-ws -p goat2-parity`, `cargo test -p goat2-host-core`
(ws_host), the goat2-host integration tests whose doubles change, `cargo clippy --no-deps` on the touched crates with
`-D warnings`, `cargo fmt --all --check`, `pnpm check:ratchets`. CI labels: `ci:rust-test`, `ci:rust-full`.

## PR order

WP1 and WP2 touch different keys of `scripts/ratchets.json` and separate devlog files (WP2 writes
`2026-12-13-p13-unwired-wshost-feeds.md`), so each passes alone on `goat2` and either can land first; the second merges
`goat2` once if the JSON hunk conflicts.

## C-Gate

Dual review on `88aad6b8054`/`261b6d99899`: Claude Opus 5.5 xhigh PASS, xAI Grok 4.7 xhigh PASS, no P0/P1. Opus re-ran two
inline differentials (DeliverySession tail matching, markdown-clipboard trailing spaces: 300,000 cases each, 0 differences).
P3s fixed forward: the context-reader check accepts only React's `use`/`useContext` of a const the file creates with
React's `createContext`; the redaction edge test covers a card after a credential edit; the table PNG test asserts the drawn
runs join back to the cell text (it fails when the last run is cut by one character).

## A-Gate

Round 2 (same reviewer): NEAR-PASS, no P0/P1. P2 folded: the context-read check names the guarded form the real hook
uses; P3 folded: the ceilings section names the exemption.

Round 1 (Codex gpt-6.1-terra xhigh): FAIL, two P1. (1) The mesh-30 fake rewording only hides a refusal: dropped, WP2 target
27. (2) Renaming the mobile context reader only dodges the pattern: dropped; the two false positives get an exact reviewed
exemption with a stale check and detector tests instead. P2 folded: selector cache tests, `watch_projects` keeps `Result`
and the production callers are listed, byte-equivalence edges for string rewrites, PR order.
