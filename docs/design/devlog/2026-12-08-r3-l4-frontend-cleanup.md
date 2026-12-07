# R3-L4 frontend legacy cleanup: dead v1 lifts and retired components

## Goal

Delete web and mobile frontend code that no production entry point reaches, graduate the dead v1 lifts out of
`scripts/v1-lift.d/`, and keep `scripts/v1-lift.py --check`, ratchets, typecheck and the web and mobile tests green.

## Baseline & Audit Evidence

Baseline `origin/goat2` `f4b27e3d12` (2026-12-08). `python3 scripts/v1-lift.py --check`: 1455 lifted, 253 bridges,
0 problems. `pnpm check:ratchets`: pass.

Method (observed): an import graph over `apps/web`, `apps/mobile`, `apps/desktop`, `packages` and `scripts`
that resolves relative specifiers, every tsconfig `paths`, `apps/web/src/v1/aliases.json`, Metro platform suffixes
(`.ios`, `.android`, `.native`, `.web`), dynamic `import()`, `vi.mock`, `new URL(...)` and
`import.meta.glob`. Reachability starts at `apps/web/index.html`, `apps/web/src/main.tsx`, `@v1/surfaces` and the
two `apps/web/vite-plugin-v1.ts` redirects (`seam/lib/highlightLruCache.ts`,
`seam/components/chat/ThreadContextDragGhost.tsx`); for mobile it starts at `apps/mobile/index.ts`, the configs
and `apps/mobile/scripts/*`. A name grep over the repo (docs, scripts, configs) then rules out string references.

Brief candidates that stay (observed): `@clerk/expo` is imported by about 12 mobile files, among them
`features/cloud/CloudAuthProvider.tsx` and `features/settings/SettingsAuthRouteScreen.tsx`;
`apps/mobile/modules/goat-websocket` is the iOS socket that `src/lib/webSocketConstructor.ios.ts:180` loads and
`src/lib/runtime.ts:14` wires. Every `packages/v1/*` workspace still has at least one dependent.

## Plan

### 1. Graduate the dead v1 lifts (web)

`ProviderSettingsPanel` lost its only GOAT 2 caller in `6e9dd587b00` (2026-12-01: the GeneralSettingsScreen import was
removed in favour of the new Providers mode). Remove these list entries and delete the lifted files:

| list | entry | lines |
|---|---|---|
| providers.txt | adapted:components/settings/ProviderSettingsPanel.tsx | 1669 |
| providers.txt | components/settings/ProviderSettingsPanel.logic.ts | 185 |
| providers.txt | components/settings/ProviderSetupSection.tsx | 280 |
| providers.txt | components/settings/SettingsPanels.logic.ts | 314 |
| providers.txt | components/settings/EnvironmentRow.logic.ts | 85 |
| providers.txt | components/ConnectionStatusDot.tsx | 92 |
| providers.txt | components/settings/IntervalSecondsField.tsx | 81 |
| providers.txt | components/settings/ExpandableText.tsx | 47 |
| providers.txt | components/settings/commitNumberFieldOnEnter.ts | 9 |
| notifications.txt | components/settings/NotificationSettings.tsx (GOAT 2 uses seam/goat2/NotificationSettingsScreen.tsx) | 99 |
| sidebar.txt | components/sidebar/SidebarLaunchGroup.tsx (GOAT 2 uses seam/goat2/sidebar/Goat2SidebarLaunchGroup.tsx) | 87 |
| palette.txt | components/AddProjectSourceSetupBadge.tsx | 29 |

Also delete `apps/web/src/v1/packages/shared/src/pullRequestComposerTrigger.ts` (150; in no lift set, no importer),
the stale bridge mirrors that `v1-lift.py` no longer generates
(`v1/components/chat/{SnapShotAttachmentDetails,UserVideoAttachment}.tsx`, `v1/components/media/AttachmentImage.tsx`,
`v1/components/sideChat/sideChatFromComposer.ts`), and the seam `v1/seam/components/sideChat/sideChatFromComposer.ts`
(its only v1 caller, DecisionInbox's question form, is not lifted). Then rerun `scripts/v1-lift.py` and diff the
inventory: bridges and seams only the removed files used (for example ProviderCodexHomeRouteSection, SecretsSettings,
TextGeneratorAndUsageSettings, environments/primary/target, ProviderUpdatesAction) are deleted when no other file
reaches them. Drop the `NotificationSettings.tsx` key from `scripts/lib/os-side-effect-allowlist.ts` and the
matching PROVENANCE/CREDITS rows.

### 2. Retired GOAT 2 web components

- `bot-home/NowStrip.tsx`, `nowItems.ts` and their tests (taken off the Bots rail in `a9f8fda6dcb`, 2026-12-04);
  drop the path from `threads/darkModeSurfaces.test.ts`.
- `settings/general/GeneralSettingsSearchBar.tsx` (dropped in `d4751eb9fb3`; SettingsNav search is canonical) and its
  render case in `GeneralSections.i18n.test.tsx`.
- `bot-home/botChatIcons.tsx` (no importer).
- P4 backlog "Remove test-only composer components after banner adoption": delete seam
  `composer/ComposerTasksBadge.tsx` and `ChildThreadApprovals.tsx` and `composerBadges.test.tsx` after moving their
  uncovered case (remote launchedBy children, dual-linked dedup, agent dedup) to `threadComposerBanners.test.ts`
  against the live `deriveChildInputShells`; mark the backlog item done.

### 3. Mobile orphans

`features/pull-requests/PullRequestToolbar.android.tsx` (no `PullRequestToolbar` importer on any platform),
`features/threads/composerSlashSkillSearch.ts`, `components/BrandMark.tsx` + `brandAssets.ts`,
`lib/use-visible-animation.ts` and its only consumer `lib/visible-animations.test.tsx`.

Out of scope: `crates/`, `apps/web/src/settings/memory/`, `apps/web/src/providers/`,
`apps/web/src/v1/components/device/`; generated bridge mirrors that `v1-lift.py` still writes; the unwired
onboarding J1-J5 screens (may wait behind a switch); `agents/AgentTimelineSection.tsx` (design says drop, left for
the agents lane).

Estimate: about -4.6k lines.

## Verification (planned)

`python3 scripts/v1-lift.py --check`, `pnpm check:ratchets`, `pnpm -r typecheck` plus `tsc -p apps/web/tsconfig.v1.json`,
web and mobile unit tests, `packages/v1/client-runtime` tests, `expo export` for iOS and Android,
`scripts/check-discipline.ts`, `python3 scripts/check-layers.py`, `pnpm check:i18n`.


## Build (2026-12-08)

Local commit on top of `f4b27e3d12`; diff by category (`git diff --numstat`): production code +0 / -4314, tests
+110 / -586, lift lists and allowlist -21, docs +128 / -148 (this entry included). Deleted: 37 production files and 4 test files.

Decisions made while building:

- `ProviderUpdatesAction`: only the stale mirror `v1/components/ProviderUpdatesAction.tsx` is deleted; the seam stays,
  because `seam/goat2/AboutSettingsScreen.tsx` and `surfaces.ts` import it (plan audit P2).
- Deleted seams with no importer after regeneration: `seam/components/settings/{ProviderCodexHomeRouteSection,SecretsSettings,TextGeneratorAndUsageSettings}.tsx`,
  `seam/environments/primary/target.ts`, with their mirrors and PROVENANCE rows.
- `@goat/shared/goatConnect` left the generated alias map (only the deleted panel imported it by package name);
  `v1/components/chat/ProviderInstanceIconAndContentPolish.test.tsx` now imports the lifted module by relative path.
- `CREDITS.md` keeps its rows for deleted files: it is a contributor attribution record (AGENTS.md: never strip credit).
- Child approvals: the live `deriveChildInputShells` keys remote cards with `threadKey(id, machine)` and dedups agent
  entries by `viewThreadId`, so a remote child appears once when its agent carries the view key (ported test).
  An agent-only child with no card counts as an approval, as in the legacy component. The legacy task badge closed
  on Escape; the live v1 `ComposerTasksBadge` has no Escape handler, so nothing live lost coverage.
- `searchGeneralPageAndOtherSettings` (`settings/settingsSearch.ts`) is now reached only by tests; left for a later
  slice because it lives in a shared live file.

Found, not changed: running `python3 scripts/v1-lift.py` (write mode) on `f4b27e3d12` rewrites the GOAT 2 file
`apps/web/src/i18n/index.ts` with a two-line bridge (an adapted lift resolves `../i18n/index` as a seam bridge, and
`mirror()` of `apps/web/src/../i18n/index.ts` lands on the real file) and writes bridge mirrors under
`apps/web/src/v1/goat2/` that other lanes added without regenerating. This commit keeps neither. `--check` does not
catch either case. The regenerated inventory does carry those lanes' bridge rows (review P3: exact generator output).

## Check (2026-12-08, observed)

- `python3 -B scripts/v1-lift.py --check`: 1443 lifted, 248 bridges, 56 externals, 0 problems.
- `pnpm check:ratchets`: pass (6 ratchets below ceiling). `pnpm check:i18n`: 0 problems, 0 stale.
- `node scripts/check-discipline.ts`: 0 findings. `python3 scripts/check-layers.py` (cargo metadata) and `--manifests`: ok.
- `pnpm -r typecheck`: pass. `tsc -p apps/web/tsconfig.v1-all.json` (not a gate): 997 errors against 999 on the
  baseline, no new error in any file.
- `apps/web` unit: 774 files, 5316 passed, 1 skipped (baseline 777 / 5324; the three deleted test files).
- `apps/web` browser `ComposerStatusBanners.browser.test.tsx`: 7 passed.
- `packages/v1/client-runtime` `pnpm test`: pass.
- `apps/mobile` unit: 800 of 801 files pass, 7787 tests passed. 1 failure is pre-existing and unrelated:
  `colorClassCoverage.test.ts` FE-TYPO-FLOOR-01 flags `features/library/HostMemoryBrowser.tsx:83` `text-[11px]`,
  present on `origin/goat2` since `412e623c069`; neither file is touched here.
- `expo export` iOS and Android: both exported.
- Terra (gpt-6.1-terra xhigh) plan audit: PASS (P2/P3 folded in). Code review round 1: PASS, one P3 (above).

NOT RUN: the web browser suite beyond the composer banners file, Playwright e2e, the desktop app, a simulator or
device run of the mobile app (the deletions are unreachable code, so there is no visual change).

## Rebase (2026-12-08, observed)

Rebased onto `origin/goat2` `10ac3e1364` without conflicts. On the rebased head: `v1-lift.py --check` 0 problems,
`pnpm -r typecheck` pass, no reference to any deleted file. `apps/web` unit: 5337 passed, 1 failed. The failure is
upstream and unrelated: `src/host/fakeHost.pullRequest.test.ts` "advertises comment deletion alongside viewed-file
support in the demo" expects demo PR actions `["dismiss-review"]`, but the fake host on `10ac3e1364` also
advertises `"cancel-workflow-run"`. It fails 3 of 3 runs alone; this branch touches no `host/`, demo or fake-host file.
