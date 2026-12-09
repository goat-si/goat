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

Compiler facts checked on a probe file with `oxc-transform-react` (the compiler apps/web ships):

1. `try { ... } catch (e) { cleanup(); throw e; } cleanup();` compiles; so does `promise.finally(cleanup)`.
   `try/finally` does not, and a `throw` statement inside a `try` block that has a `catch` does not.
2. With a `react-hooks` suppression comment removed, `useEffect(fn, deps)` keeps the hand-written `deps` array
   (the callback is memoized on what it captures, the effect still fires only when `deps` change).
3. A `useMemo` whose hand-written deps leave out values the body reads is rebuilt on the values the body reads, with
   no diagnostic. A suppressed `useMemo` keyed on a version signal it never reads (`assetUrls.ts` `useAssetUrls`) would
   go stale, and `ComposerPromptEditor`'s mount-only `initialContent` would be recomputed on every `value` change.
4. No `react-hooks` lint rule runs in this repository, so the suppression comments only switch the compiler off.

## Plan

Rewrite rules, one per bailout reason:

- **try/finally** (HandoffCard, SecretRequestCard, ThreadAutomationsPanel, UserVideoAttachment, SidebarOpenSubagent,
  SidebarThreadUndoNotice, WorktreeTableSection#Inventory, MergeBackControl, ComputerUseAppsSection,
  RemoteWorktreeRemove, DeviceAuthModal, DeviceSettingsControls, PublishRepositoryDialog, InitializeGitRow,
  LocalGitActionsControl, V1ThreadPrChip, useGitHubPullRequestSearch, SetupRefusalPrompt, useForkPaletteItems,
  storageSettingsHost, VoiceModelDialog, useViewedFiles):
  - `try {B} catch (e) {C} finally {F}` where C cannot throw (state setters, message formatting): F moves after the
    statement and in front of every `return` inside B (and C).
  - `try {B} finally {F}` (no catch): `try {B} catch (error) { F; throw error; } F`, with F in front of every
    `return` in B. Same order of effects on success, early return and rejection.
  - Where the guard must release synchronously in the same tick (ComputerUseAppsSection's revoke guard), the same
    inline rewrite keeps it synchronous; no helper that adds a microtask.
- **throw inside try** (usePrDiscussion, usePrPeople, V1UsageScreen, PrAssignees, PrMilestone): the guard that
  throws becomes an explicit branch that runs the catch's handling directly, or moves into a module-level function
  that throws (outside the compiled function).
- **react-hooks suppression on an effect** (useAssetUrlState, useAssetUrls, FileChangeInlineDiff, TurnArtifactCard,
  useComposerTriggers, Navigate, usePaginatedBranches, useProjectPathSearch, useGoat2BranchRefs): remove the comment,
  keep the deps array byte for byte (fact 2). A suppressed `useMemo` is restructured so the compiler keys it the same
  way as today: `useAssetUrls` reads the cache through a module function that takes `version` as an argument;
  `ComposerPromptEditor` keeps the mount-time content in state keyed on `richText`/`hasChipExtensions`.
- **manual memo not preservable** (ProviderUpdatesTrigger, useComposerAttachmentUploads, useThreadSearch): read the
  object fields the memo depends on into locals (or drop the manual memo where the compiler keys on the same values).
- **reassign module variable** (HostProvider, useHtmlRenderTheme): move the module write into a module-level setter
  function called at the same point in render.
- **frozen value / ref naming** (V1ThreadDetailsPopover `anchor`, branchDelete `ref.current` on a VcsRef,
  livePictureSource default parameter, TimelineOverlays, SidebarResizeHandle, RailMorePopover, ThreadFind,
  steerHandoff, composerReply): rename so the compiler sees what is a ref and what is a value, or move a default
  parameter into the body; each checked against the compiled output.
- **latest-value refs written in render** (V1FilesSurface, skillsMcpHost, storageSettingsHost, VoiceModelDialog,
  InboxDetail, GeneralSettingsScreen#SnoozePresetsRow): only where the ref is read solely from event handlers or
  effects, replace with `useEffectEvent` (React 19.3) or pass the value through; otherwise leave listed.

Safety check for every function that starts compiling: read its compiled output and confirm no render-time read of
mutable module or external state (caches, stores, `Date.now()`) is now memoized on fewer inputs than before, and every
effect keeps its dependency array. Stop and leave a function listed when it does.

Expected result: 45 or fewer (about 45 functions converted).

## Verification Plan

`pnpm --filter @goat2/web typecheck`; `pnpm check:ratchets` exit 0 with `react-compiler-unlisted-bailouts` 0/0 and
`react-effect-hooks`/`manual-memo-hooks` not higher; vitest for the touched folders plus browser-mode tests next to
touched components; `python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf_react_compiler_bailouts_batch2` | perf react-compiler lane | apps/web/src seam files + ratchet | in progress (2026-12-09) |
