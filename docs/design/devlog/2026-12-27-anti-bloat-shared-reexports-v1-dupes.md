# Anti-bloat round 2: forwarders of @goat2/shared and web copies of @goat2/client code

## Goal

Remove two kinds of duplicate TypeScript that [the first round](./2026-12-27-web-v1-debt-shared-modules.md) left behind, with no change a
person can see.

1. Modules of `packages/shared` that only pass on a module of `@goat2/client`.
2. Files in `apps/web/src` that repeat code whose original lives in `@goat2/client`, `@goat2/contracts` or `@goat2/provider-icons`.

Out of scope are Rust, new npm packages, and the files of the lane that removed unused model picker, provider settings and usage
components ([swap and delete](./2026-12-27-anti-bloat-swap-and-delete.md), #7582). That lane landed while this one was in review, and `goat2`
`929b8d5042` is merged in.

## Baseline & Audit Evidence

- Base `origin/goat2` `7dde74393a9` (2026-12-27). Work class C3, because package boundaries change.
- Observed: 18 modules of `packages/shared/src` were one-line forwarders. Eight more forwarded a module and added a type check or a
  helper that only tests called. `mcpApp.ts` did the same with a few constants and helpers.
- Observed: a script compared every top-level declaration of `apps/web/src` with those of the packages, by syntax tree with comments removed.
  Each match was then read against its original before the swap.
- The web copies date from the rule that seam files may not import `@goat2/shared`. Their originals have since moved to `@goat2/client`,
  which seam files may import.

## Decisions

### Rules

- Callers name the module where the code lives. No forwarder stays at an old path.
- Test cases move to the original module. A comparison between a copy and its original goes with the copy.
- A helper that only tests called is deleted with its cases.
- A copy that behaves differently stays, and the difference is written down below.

### Deleted copies

| Web file | Callers now use |
|---|---|
| `composer/inlineSkills.ts`, `composer/modelShortName.ts`, `composer/videoMime.ts`, `components/chat/mediaKind.ts` | `inline-skills`, `model-short-name`, `video-mime`, `media-preview` |
| `searchRanking.ts`, `textDirection.ts`, `themeCssErrors.ts`, `lib/favicon.ts`, `lib/themePaletteColors.ts` | `search-ranking`, `text-direction`, `theme-css-errors`, `favicon`, `theme-palettes` |
| `workspaceRelativePath.ts`, `projectPathKey.ts`, `pathLinkTarget.ts`, `rightPanel/clipboardPath.ts` | `path`, `file-links`, `media-actions` |
| `agents/agentDuration.ts`, `changes/changedFileKind.ts`, `fleet/machineState.ts`, `forge/visibleThreadPullRequests.ts` | `orchestration-timing`, `changed-file-kind`, the package root, `thread-pull-requests` |
| `sidebar/launchLift.ts`, `composer/backgroundWorkHold.ts`, `browser/searchUrlTemplate.ts` | `runtime/shared/threadLaunchState`, `runtime/shared/orchestrationV2PendingBackgroundWork`, `runtime/shared/preview` |
| `components/pullRequest/pullRequestAnchor.ts`, `forge/pullRequestAnchor.ts` | `pull-request-anchor` |
| `composer/composerCatalogTypes.ts`, `host/composerCatalogRpc.ts` | the package root |
| `face/faceArt.ts` | `bot-face-head` |
| `composer/voiceWav.ts` | `@goat2/contracts/voice` |

Copies inside files that keep other code went too, in `host/fakeProjects.ts`, `files/fileReadError.ts`, `fleet/hostMetrics.ts`,
`terminal/terminalLabels.ts`, `usage/usageNumberFormat.ts`, `agents/agentTitle.ts`, `composer/mentionSections.ts`, `composer/skillRanking.ts`,
`lib/liveVisual/`, `settings/blockedBrowserHosts.ts`, `sidebar/launchFoldFamilies.ts`, `components/Icons.tsx` and a few constants.

### Changes to the originals

- `goatBotSplitEyeArt` takes optional eye centres, so the member faces and GOAT's own face share one drawing.
- The link anchor parser moved from `packages/shared` to `@goat2/client/pull-request-anchor`. `pullRequestDiffPathMatches` needs a hash library, so it
  sits next to its one caller in `apps/web`. One pattern was rewritten so that its run time stays linear, as the check for that folder asks.
- `splitsSurrogatePair` is in `linear-text`, in place of four copies. `mergeSkillAliases`, `mergeSkillSources`, `EMPTY_PHONES_FEED`,
  `readWorkspaceFileErrorMeta` and `subagentOwnerKeyOf` are exported.
- The type checks three forwarders carried are in `packages/goat2-client/runtime/shared/contractFit.test.ts`.

### Results

| Item | Before | After |
|---|---|---|
| `packages/shared` package exports | 46 | 18 |
| Modules of `packages/shared` that forward `@goat2/client` | 27 | 1 |
| Production files deleted from `apps/web/src` | | 26 |
| `web-components-dir-files` ceiling | 709 (656 measured on `929b8d5042`) | 655 |

`packages/shared/src/forwarders.test.ts` now fails when a module of `packages/shared` forwards `@goat2/client` again.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/anti-bloat-shared-reexports-v1-dupes` | anti-bloat shared re-exports lane | this slice | verified at `4a36c72fdb` (2026-12-27); the commit after it changes only this file |

## Verification Proofs

Run at `4a36c72fdb` on Linux with Node 26.12.1. Every row is a fresh run on that commit unless it names another one.

| Check | Result |
|---|---|
| Typecheck of web, client (both zones), shared, contracts, usage-model, pen-protocol, bot-face and desktop | exit 0 each |
| `@goat2/web` unit tests (`unit` and `unit-compiled`) | 13295 passed, 3 skipped, 0 failed |
| `@goat2/client`, `@goat2/shared`, `@goat2/contracts` tests | 4976, 320 and 1142 passed |
| `@goat2/usage-model`, `@goat2/pen-protocol`, `@goat2/bot-face` tests | 59, 466 and 222 passed |
| `node scripts/check-ratchets.ts` | exit 0, no ceiling raised |
| `check-web-flat.mjs`, `check-frontend.ts --changed origin/goat2`, `check-surface-parity.ts`, `check-client-parity-pairs.ts`, `check-web-i18n.ts`, `check-regex-linear.ts`, `lint:oxlint` | exit 0 each |
| `node --test scripts/lib/*.test.ts` | passed |
| `node scripts/check-discipline.ts origin/goat2 HEAD` | 0 findings |
| Web production build and `check-entry-bundle.mjs` | passed |
| Built app opened with demo data in a browser | bot home with the member faces, and a thread with running agents, render |
| Removed copies against the modules callers use now | 960 WAV inputs and 21280 eye drawings, 0 differences. The two sets of palettes were equal. Run before the merge. |
| Independent review of `56200e04ae` (gpt-6.1-terra, xhigh) | 0 P0, 0 P1. Two P2 on test cases lost in the move and one P3 on stale comments, all fixed in `60183947e7` |

- An earlier web run on the overloaded machine failed in `AccountMeshJoinPanel.recovery.test.tsx`. Its first test passed the 5 second limit and the rest
  followed. The file passed alone with a longer limit, and it passed in the run above.
- NOT RUN: Playwright browser suites (`browser`, `browser-perf`) and e2e.
- NOT RUN: Rust, iOS and Android builds and tests. No file they read changed.
- NOT RUN: a review of `60183947e7`, which changes tests and two comments, or of the merge `4a36c72fdb`.

## Open Gaps

### Copies that stay because they behave differently

| File | Difference from the original |
|---|---|
| `timeline/threadSearchOccurrences.ts` | Normalizes text to NFC before it counts (#5839). `thread-search` and its Rust pair do not. |
| `lib/clock.ts` | Stops ticking while the document is hidden. `@goat2/client` may not read the DOM. |
| `providers/modelTraits.ts` | Accepts more reasoning option ids, hides the "persistent" effort, and is typed on the host wire. |
| `files/fileReadError.ts` | Its messages are translated and it knows two more failure tags. |
| `lib/liveVisual/liveVisualShellDocument.ts` | It is the document the app ships. The one in `runtime/shared/htmlRender.ts` differs and only tests call it. |

### Follow-ups in the files kept out of scope

- `packages/shared/src/quotaVerdict.ts` is the last forwarder. Only `usageLimitsBoard.ts` imports it, and since #7582 only its own test calls that
  file. Both can be deleted together, with the `usageLimitsBoard` package export.
- `usage/usageNumberFormat.ts` and `details/remainingPercent.ts` repeat `usageFormat.ts` and `usageLimits.ts` of `packages/shared`, which seam files may not
  import. The originals have few callers left, so the next step is to move them to `@goat2/client`.
- Outside tests, only `runtime/handoff.ts` still imports `packages/goat2-client/runtime/modelTraits.ts`, for two of its exports. The web uses its own
  `providers/modelTraits.ts`.

### Forwarders left elsewhere

- `apps/web/src/host/` has 13 files that only pass on `@goat2/client` or `@goat2/contracts-rs`. They are `agentCursor`, `artifacts`, `askAnswer`,
  `botNotifyDedup`, `cardRevisions`, `cardSnooze`, `deriveThread`, `firstSeen`, `fleetUpdateRpc`, `hostStatus`, `threadCwd`, `threadIdentity` and most of
  `wire`. `store.ts` is partly one.
- Elsewhere in the web these are `lib/projectPaths`, `lib/threadSort`, `lib/safeHttpUrl`, `safeHttpUrl`, `logicalProject` and `timeline/embeddedScriptTokens`, and
  `isMacPlatform` in `lib/utils`.
- Web files that pass on another web file are six `webI18n.ts` files, `components/solar/{index,nodes}`, `latestRef`, `hostSettingsFeed`, `popup/popupRoot`,
  `state/checkpointPendingContext`, `state/fleetSnapshot`, `components/device/useDocumentVisible`, `components/settings/SettingsScopeSentence`,
  `desktop/RestartCoordinators`, `shell/RailDestinationTooltip` and `cloud-agents/icons`.
- `apps/desktop/src/preview/automation/` has six files that only pass on `@goat2/browser-core`. `packages/goat2-client/runtime/goat2/folderPlacement.ts`
  passes on `@goat2/contracts-rs`.

### Small repeats

- About 20 web files declare their own `isRecord`, `nonEmptyString` or `asString`, each one to three lines long.
- In `packages/shared/src/markdownTaskList.ts` only `taskListMarkerOffset` has a caller outside tests.
