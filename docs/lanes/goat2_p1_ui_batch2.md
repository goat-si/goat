# P1 desktop and phone UI audit

All six reported behaviors were already fixed at `origin/goat2` commit `93ef38baa4566b50454ca5e33ad076753f7a0546`. Three independent read-only reviews on gpt-6.1-terra (xhigh) covered two rows each. No row needed an implementation branch. GOAT 1 references below use `origin/dev` commit `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`.

| Backlog row | GOAT 2 evidence | GOAT 1 comparison |
| --- | --- | --- |
| Update dialog included SSH-only hosts, duplicates and raw codes | Landed in `2b93e08473`. Default discovery uses this machine and its Pen peers. SSH aliases require an explicit host filter. See `crates/goat2-host-service/src/service/fleet_updater.rs:3076` and duplicate-node and SSH cases in `crates/goat2-host/tests/fleet_updater_targets.rs:75`. The mounted dialog shows “Could not check the latest version.”, clears the checkbox and excludes that runtime from “Update 1” in `apps/web/src/v1/seam/goat2/updates/UpdateEverythingDialog.versionUnknown.test.tsx:108`. | `apps/web/src/components/sidebar/useUpdateEverything.ts:136` starts from connected environments. Saved SSH connections are handled in `apps/web/src/components/settings/ConnectionsSettings.logic.ts:684`. |
| Left rail Pulls opened the Threads sidebar | The rail selects Pulls and the main area mounts PullsMode in `apps/web/src/App.tsx:472` and `:893`. Opening a PR inline, returning to the prior view and preserving thread panel state are exercised in `apps/web/src/pulls/PullsScreen.test.tsx:269` and `:382`. | `apps/web/src/routes/_chat.pull-requests.tsx:85` mounts PullRequestsPage as a dedicated route. |
| Escape in browser-only sessions | A focused browser card stops its thread. An expanded card collapses on the first Escape. Active desktop automation takes priority, and the card regains Escape after the desktop emergency stop. See `apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionStack.tsx:94`, `PreviewSessionStack.test.tsx:85` and `PreviewSessionIntegration.test.tsx:197`. | GOAT 1 documents Esc as the computer-use stop key in `apps/web/src/components/settings/CuaGrantSteps.tsx:246`. Its chat shortcuts check preview focus in `apps/web/src/components/chat/useChatShortcuts.ts:115`. |
| PR mention context and errors | Remote searches carry their machine and cwd. An exact lookup failure preserves matching listed PRs and shows the host cause when no match survives. See `apps/web/src/v1/seam/goat2/composer/useComposerPullRequestSource.ts:238` and `:444`. Visible error and cross-tab usage cases are covered by `composerPullRequestMentions.test.tsx:282` and `apps/web/src/composer/mentionUsageStore.test.ts:100`. | `apps/web/src/components/chat/useComposerMenuItems.ts:227` runs exact-number lookup as a separate environment query. |
| Phone PR lookup failures and unavailable computer-use reads | The PR screen distinguishes a non-repository, an empty list and a lookup failure with its reason. The command menu displays the owning host's reason for unavailable app/permission reads. See `apps/mobile/src/features/pull-requests/PullRequestsRouteScreen.test.tsx:293` and `apps/mobile/src/features/threads/use-composer-command-menu.parity.test.tsx:809` and `:870`. | `apps/mobile/src/features/pull-requests/PullRequestsScreen.tsx:366` renders per-target errors and `:411` selects a distinct lookup-failure state. |
| Phone permissions lagged behind the host | Session-scoped grants clear on disconnect. A reconnect awaiting phone hello cannot show the old session's owner controls. See `packages/v1/client-runtime/src/state/session.ts:301` and `apps/mobile/src/state/session.reconcile.test.tsx:293`. The schema bounds are covered in source by `crates/goat2-contracts/tests/rd_phones.rs:162`. | `packages/client-runtime/src/state/session.ts:197` keys the cache by environment and `:247` revalidates it after mount. GOAT 2 also scopes cached grants to the connection. |

The updater's previously reported cache-miss issue for an explicitly requested SSH-only target concerns host apply-time rediscovery (`fleet_updater.rs:1206`). It is separate from default target discovery and was outside this TS lane.

## Fresh verification

Ran from the lane worktree at the audited commit. The test file filters below are relative to the named package.

| Command | Result |
| --- | --- |
| `pnpm --filter @goat2/web test UpdateEverythingDialog.versionUnknown.test updateEverything.logic.test V1PullRequestsScreen.test PreviewSessionStack.test PreviewSessionIntegration.test ComputerUseEmergencyStopApp.test useComposerPullRequestSource.test mentionUsageStore.test` | 65 passed |
| `pnpm --filter @goat2/web test src/pulls/PullsScreen.test.tsx composerPullRequestMentions.test` | 13 passed |
| `pnpm --filter @goat/mobile test pullRequestList.test ComputerUseReadiness.test session.reconcile.test GitConfirmSheet.test GitBranchesSheet.test use-selected-thread-git-actions.test` | 81 passed |
| `pnpm --filter @goat/mobile test PullRequestsRouteScreen.test use-composer-command-menu.parity.test` | 13 passed |
| `pnpm --filter @goat/client-runtime test src/state/session.test.ts` | 9 passed |
| `pnpm --filter @goat/client-runtime test src/goat2/prMethods.test.ts src/goat2/mobileRpcMethods.test.ts src/goat2/phonePolicy.test.ts src/state/commandPermissions.test.ts` | 62 passed |
| `pnpm --filter @goat2/web exec vitest run --project browser PullsScreen.browser.test PreviewSessionStackSurface.browser.test` | 4 passed in Chromium. Vite warned about two optional prebundle entries for use-sync-external-store. |
| `pnpm -r typecheck` | Passed |
| `pnpm check:ratchets` | Passed |
| `pnpm check:i18n` | 6,171 keys across nine locales, zero missing keys and zero new hard-coded strings |

247 tests passed across 26 files. Disk preflight passed before installation and Chromium. A tip recheck at `08d07f533b3e` found one additional fleet relay warning change, outside the six audited behaviors.

NOT RUN: Rust host and contract tests, packaged Electron and physical-phone sessions, and a new light/dark × narrow/wide visual inspection. The audit changed no screens or host code.
