# Web: React Compiler bailouts, batch 2

## Goal

Lower the `react-compiler-bailouts` ratchet from 87 to 45 or fewer by making components and hooks in `apps/web/src`
compile, with the same runtime behavior, no new `react-effect-hooks` or `manual-memo-hooks` findings and no casts to
`any`. Lock the lower count in `scripts/react-compiler-bailouts.json` and `scripts/ratchets.json` (only that `max` goes down).

## Baseline & Audit Evidence

Baseline `origin/goat2` `24ce2b1db0` (2026-12-09): `node scripts/react-compiler-bailouts.ts` prints 87 bailouts in 4376 files.

Out of scope (left listed):

- GOAT 1 lifted files under `apps/web/src/v1/` outside `seam/` (v1-lift pins their bytes): `HostedBrowserWebview`,
  `DevicePanel`, `DeviceStreamView`, `DeviceWorkspace`, `PullRequestComposer`, `PullRequestMarkdown`.
- `seam/goat2/palette/command-palette/*` (pinned by a `split:` line): `usePaletteOpenIntent`, `usePaletteViewNavigation`.
- `seam/goat2/updates/UpdateEverythingDialog.tsx` (updater lane), `apps/web/src/host/client/**` (Part 3 Wave 7).
- `threads/useSidebarCards.ts` and the sidebar render caches (`useClosedLaunchGroups`, `ThreadSidebarArchivedView`,
  `ThreadSidebarListShown`, `useListProps`): render-time caches read and written on purpose.

Compiler facts checked on probe files with `oxc-transform-react` (the compiler apps/web ships). They guide the
rewrites; each changed function is still checked on its own compiled output (plan audit round 1, P2):

1. A nested `try/catch` compiles; `try/finally` does not, and neither does a `throw` statement inside a `try`
   block that has a `catch`. A call that throws inside that block compiles.
2. With a `react-hooks` suppression comment removed, `useEffect(fn, deps)` keeps the hand-written `deps` array.
3. A `useMemo` whose deps leave out what the body reads is either rebuilt on the values it reads (no diagnostic) or
   reported as "Existing memoization could not be preserved". Suppressed `useMemo` sites are out of scope here.
4. No `react-hooks` lint rule is configured in this repository (no oxlint/eslint config names it).

## Plan (revised after plan audit round 1)

Out of scope in addition to the list above, because their render reads or writes mutable state outside React and
compiling them would change which reads happen on rerender (audit P1): `host/steerHandoff.ts#useSteerHandoff`
(clock and `seen` mutation), `composerReply.tsx#useReplyToResponseAvailable` (another component's ref),
`useHtmlRenderTheme` (shared module cache), `HostProvider` (module write every render), `assetUrls.ts` (cache and clock
reads in render, plus a suppressed `useMemo`), `ComposerPromptEditor` (mount-time `useMemo`), `ThreadFind` (ref read in
render), `PresentRightPanel` (closer called from UI handlers, so `useEffectEvent` does not fit) and the other
latest-value refs read from ordinary event handlers.

Rewrite rules:

- **try/finally and throw inside try** (HandoffCard, SecretRequestCard, ThreadAutomationsPanel, UserVideoAttachment,
  SidebarOpenSubagent, SidebarThreadUndoNotice, WorktreeTableSection#Inventory, MergeBackControl, ComputerUseAppsSection,
  RemoteWorktreeRemove, DeviceAuthModal, DeviceSettingsControls, PublishRepositoryDialog, InitializeGitRow,
  LocalGitActionsControl, V1ThreadPrChip, useGitHubPullRequestSearch, SetupRefusalPrompt, useForkPaletteItems,
  usePrDiscussion, usePrPeople, V1UsageScreen): the async handler that holds the `try/finally` (or the `throw`) moves,
  statement for statement, into a module-level function in the same file; the values it closed over (props, state,
  setters, refs) become one argument object the component's handler passes at call time. The same code runs in the same
  microtask order, so guards such as `useForkPaletteItems`' `inFlightRef` and ComputerUseAppsSection's
  `inFlightRevokeByThreadRef` clear exactly when they do today (plan audit round 2, P1). Module functions are not
  components or hooks, so the compiler leaves them alone. The first-round `withCleanup` helper is dropped.
- **react-hooks suppression on an effect** (FileChangeInlineDiff, TurnArtifactCard, useComposerTriggers, Navigate,
  usePaginatedBranches, useProjectPathSearch, useGoat2BranchRefs): remove the comment, keep the deps array byte for byte;
  the compiled output is checked to pass the same deps array.
- **manual memo not preservable** (ProviderUpdatesTrigger, useComposerAttachmentUploads, useThreadSearch): read the
  fields the memo depends on into locals so the compiler keys on the same values, or drop a memo whose deps already
  equal what the compiler keys on.
- **naming the compiler misreads** (V1ThreadDetailsPopover `anchor` is a ref, branchDelete `ref.current` is a VcsRef
  field, livePictureSource default parameter, ScrollToEndButton `props.buttonRef`, SidebarResizeHandle `drag.ref`):
  destructure or rename; no behavior change.
- **latest-value ref read only inside an effect's listener** (V1FilesSurface `toggleTreeRef` read in the keydown listener
  its effect adds): `useEffectEvent`. Any further ref case is taken only when the ref is read solely by effect logic.

Safety check for every function that starts compiling: read its compiled output and confirm no render-time read of
mutable module or external state is now memoized on fewer inputs, and every effect keeps its dependency array. A
function that fails this stays listed. Expected result: about 40-43 functions converted, 44-47 left; more ref cases are
taken only if they pass the same checks.

## Verification Plan

`pnpm --filter @goat2/web typecheck`; `pnpm check:ratchets` exit 0 with `react-compiler-unlisted-bailouts` 0/0 and
`react-effect-hooks`/`manual-memo-hooks` not higher; `python3 scripts/v1-lift.py --check` 0 problems;
`node scripts/check-discipline.ts origin/goat2 HEAD`. Tests through the compiler (audit P1): every unit test file next
to a touched file runs twice, once in the `unit` project and once under a scratch config (outside the repo) that adds
`react({ compiler: true })` like the browser project; the `browser` project (compiler on) runs every
`*.browser.test.tsx` next to a touched file. Every converted function also gets a test that runs its changed path through the compiler (plan audit round 2, P1):
existing browser tests where they cover it, otherwise a new `*.browser.test.tsx` under `src/v1/seam/` so CI keeps running
it; the `useForkPaletteItems` guard gets an interleaving test (a queued microtask sees the guard at the same point).
45 or fewer remaining bailouts stays the completion gate.

## Audit

Plan audit (codex gpt-6.1-terra xhigh): round 1 FAIL (cleanup reordering, mutable render reads, uncompiled tests),
round 2 FAIL (helper shifted cleanup by a microtask; coverage tied to existing tests). Both rounds' P1s are answered in
the rules above; the C-gate review checks them on the diff.

## Decisions (build)

Result: 87 -> 45 bailouts. 42 functions compile now; every one was checked on its compiled output
(`oxc-transform-react`, the compiler apps/web ships) for render-time reads of state outside React.

Converted, by rule:

- Handler with try/finally or a throw inside try moved verbatim to a module function (same microtask order):
  HandoffCardContent, SecretRequestCardContent, ThreadAutomationsPanel, UserVideoAttachment, SidebarThreadUndoNotice,
  RemoteWorktreeRemove, DeviceSettingsControls, PublishRepositoryDialog, InitializeGitRow, V1ThreadPrChip,
  useGitHubPullRequestSearch, SetupRefusalPrompt, usePrDiscussion, usePrPeople, ComputerUseAppsSection, V1UsageScreen,
  useHostStorageSettings (also refs), VoiceModelDialog (also a ref). A throw inside try that stays in a hook becomes
  raise(error) (new apps/web/src/lib/raise.ts): the same value reaches the same catch.
- Suppression comment above an effect removed, deps unchanged: FileChangeInlineDiff, TurnArtifactCard, Navigate,
  usePaginatedBranches, useProjectPathSearch, useGoat2BranchRefs.
- Manual memo deps read through locals: ProviderUpdatesTrigger (checkForUpdate is a closure, so calling it unbound is
  the same call).
- Names the compiler misread: V1ThreadDetailsPopover (anchorRef), useCommandPaletteDeleteBranchItem (VcsRef current
  field), useDocumentVisible (default parameter moved into the body, same undefined rule), ScrollToEndButton
  (destructured props), SidebarResizeHandle (destructured drag handlers; none uses this).
- Latest-value refs written during render -> useLatestRef (apps/web/src/lib/useLatest.ts, owner 2026-12-08: written in
  an insertion effect after commit, before any layout effect, passive effect or handler reads it): useHostSkillsMcpSettings,
  useHostStorageSettings, VoiceModelDialog, InboxDetail, V1FilesSurface, SnoozePresetsRow. Each ref is read only from
  handlers, effects or timers. A render React discards (a bail-out) no longer writes the ref; in these hooks such a render
  recomputes the same primitives and the same state and prop objects, so readers see the same values.
- Ref caches replaced by values the compiler caches on the same keys: useMachineOpenState (subscribe per client and
  node), useLiveHostThread (per client), both checked in the compiled output, and useComposerTriggerState (lazy init
  written as === null).
- Module writes from render moved into module functions called at the same point: HostProvider
  (publishActiveHostClient still runs on every render; the compiler does not cache a call whose result is unused,
  checked on a probe), useHtmlRenderTheme (shared cache in cachedHtmlRenderTheme; its inputs are global settings, so
  every instance passes the same inputs) and useDesktopAgentCursor (readDesktopCursor).
- ExpandedImageDialog: the opener capture moved from render to a justified useInsertionEffect (runs at commit before
  the dialog's layout effects move focus); a new browser test checks focus returns to the opener, on base and branch.
- V1UsageScreen reads the time zone through useSyncExternalStore (React calls the getter on every render, as the plain
  call ran), so the compiler cannot cache it for the life of the mount.
- V1ThreadComposer builds its stateless drop handlers when a drag event arrives instead of during render.

Kept listed, with the reason found (the compiled output caches the read on fewer inputs, or a test pinned a difference):

- Clock read in render: SidebarOpenSubagent (formatRelativeTimeLabel defaults to Date.now()), WorktreeTableSection#Inventory
  (storageRelativeTime), useComputerUseSessions, useSteerHandoff.
- Module or external state read in render: MergeBackControl (uncertainMerges WeakMap; a probe shows the compiler caches
  map.get(...) on its arguments), LocalGitActionsControl and PresentRightPanel (client.getSnapshot() in render),
  useForkPaletteItems (port.cards(), client.remoteSideChatFork()), DeviceAuthModal (document.documentElement.lang in an
  href), useComposerAttachmentUploads (readAttachmentUpload fallback), PrAssignees and PrMilestone (evicting module entry
  cache), useViewedFiles (renders from a mutated entry), the assetUrls hooks, useReplyToResponseAvailable.
- useThreadSearch: its memo feeds a set-state-during-render identity comparison; re-keying it risks a render loop.
- ThreadFind: lastAttempt as state made ThreadFindFailure.test.tsx load a fourth time; reverted.
- useComposerTriggers: with useLatestRef, useComposerPullRequestSource.test.ts ("looks up an exact number outside the
  recent page") failed in the uncompiled unit project: a discarded render's fresh item objects are not in the committed
  list selectItem checks with includes. It passed compiled; kept listed because CI runs the unit project uncompiled.
- RailMorePopover: a ref read in a useState initializer is flagged even through a helper.
- Unchanged by plan: pinned v1 lifts, palette split files, UpdateEverythingDialog, sidebar render caches, the remaining
  composer, dock and timeline hooks with render-time scope or epoch refs.

Ratchets: react-compiler-bailouts max 87 -> 45 (only this max changes); react-effect-hooks stays 194/194 (the one new
insertion effect carries a justification comment, which the effect ratchet does not count).

## Verification Proofs

On branch goat2_perf_react_compiler_bailouts_batch2 (base 24ce2b1db0), run 2026-12-09 on the final tree:

- node scripts/react-compiler-bailouts.ts: 45 bailout(s) (baseline 87).
- pnpm --filter @goat2/web typecheck: exit 0.
- pnpm check:ratchets: exit 0; react-compiler-bailouts 45/45, react-compiler-unlisted-bailouts 0/0,
  react-effect-hooks 194/194, casts-to-any 0/0, manual-memo-hooks 141/144 (this diff adds and removes one useMemo
  line in ProviderUpdatesAction, net 0).
- python3 scripts/v1-lift.py --check: 0 problems. node scripts/check-discipline.ts origin/goat2 HEAD: 0 findings.
- vitest --project unit on src/v1/seam src/host src/inbox src/pulls src/settings src/usage src/desktop src/lib:
  594 files, 4000 tests, 1 failure (useComposerPullRequestSource.test.ts), which led to reverting useComposerTriggers;
  after the revert src/v1/seam/goat2/composer: 36 files, 246 tests passed. src/ui-state: 12 files, 73 tests passed.
- The same folders with the compiler on (scratch config): 594 files, 3995 passed, 5 failed in 4 files
  (ComputerUseSettingsPage x2, ComposerSnapShot, BrowserPermissionDock, draftPickerSort); the same 5 fail on base
  24ce2b1db0 with the compiler on, so they predate this change.
- New vitest project unit-compiled (apps/web/vitest.config.ts, run by pnpm --filter @goat2/web test): 39 files,
  372 tests passed. One earlier run timed out at 5 s in timelineEmbeds.test.tsx under load; the same test also timed
  out once in the plain unit project and passed 3/3 alone on base and branch.
- vitest --project browser src/v1/seam (compiler on): 140 files, 743 tests passed. New browser tests
  (hostHooksCompiled, PublishRepositoryDialog, ExpandedImageDialog focus return, compiledChatCards) pass on the branch
  and on the base sources of the files they cover.

NOT RUN: Playwright e2e (apps/web/e2e), browser-perf project, full workspace cargo, mobile.

## Review

C-gate review round 1 (codex gpt-6.1-terra xhigh): FAIL, one P1 (compiled-path coverage depended on an untracked config;
HandoffCard and ThreadAutomationsPanel handlers had no browser test). Fixed: the unit-compiled project runs with every
pnpm --filter @goat2/web test, and compiledChatCards.browser.test.tsx covers take over, the automation actions and
artifact chips. P2s, fixed forward or accepted: useMachineOpenState and useLiveHostThread rely on the compiler to keep
subscribe stable (the app always builds with the compiler; useCallback would add manual memo hooks);
useHtmlRenderTheme's and usePrPeople's compiled code caches a module lookup on its inputs (the theme inputs are global
settings; peopleStore(port) returns a view over the same per-port store).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf_react_compiler_bailouts_batch2` | perf react-compiler lane | apps/web/src seam files + ratchet | pushed for PR (2026-12-09) |
