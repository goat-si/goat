# 2026-12-18 — GOAT Design Philosophy (`PHIL-01`..`PHIL-07`) and Full Web/Mobile Audit (Wave 6A)

## Goal

Write the seven owner-approved GOAT design principles into the canon (`DESIGN.md` §1.3 and the `goat2` skill) and audit
`apps/web/src` and `apps/mobile/src` against them, so the follow-up fixes can be dispatched as small disjoint PRs.
This PR changes documents only. No runtime file is touched.

## Baseline

- Base: `origin/goat2` `bc36b46b923` (observed with `git log -1 origin/goat2` on 2026-12-18).
- Every `path:line` below was read with `nl -ba` at that commit.
- Excluded from the audit because a merged or running lane owns them (no finding is reported in these files):

| Lane | Files |
|---|---|
| Wave 5C `#6323`, 5D `#6327`, 5E `#6332` (merged) | work-log glyphs, resize highlight, timeline overlap, web composer model/speed/effort controls (`apps/web/src/providers/ModelChip.tsx`, `ComposerEffortPopover.tsx`, `EffortSliders.tsx`, `ModelPickerPanel.tsx`, `composerControls.css`) |
| Wave 5F (running) | `apps/mobile` `ThreadSettings*`, `thread-settings-*`, `ReasoningStepSlider.tsx`, `ComposerModelControl.tsx` |
| Wave 5G (`#6331`) | `EnrichedMarkdownText*`, `enrichedLinkPresentation.ts`, `useEnrichedLinkVariants.ts` |
| Wave 5H (`#6339`) | Usage `By machine` placement (`apps/web/src/usage/TokensCostView.tsx`, `V1UsageScreen.tsx`, `apps/mobile/src/features/usage/UsageRouteScreen.tsx`) |
| Wave 6B (running) | `apps/mobile` `useCompactComposerEditor.ts`, `ThreadComposer.tsx`, `ComposerEditor.tsx`, `GoatBotComposer*` |
| Wave 6C (running) | `apps/mobile` `ThreadFeed.tsx`, `useThreadHeaderOptions.tsx`, `ThreadScreen.tsx`, `GoatBotNativeFeed.tsx`, `modules/goat-thread-feed` |
| Bot sprint (`#6341` and routines) | `apps/web/src/settings/routines/*`, `apps/web/src/bot-home/{BotChat,botChatRows,botChatText,botReplySanitizer,BotLiveStatusFooter}.*`, `botChatPolish.css` |

## What changed in the canon

- `DESIGN.md` §1.3 adds `PHIL-01`..`PHIL-07` with a rule, a review question and a shipped reference file for each.
- `DESIGN.md` §5.1 now describes the composer rail and effort controls that Wave 5E shipped (icon-only permission
  control, fused `⚡ logo model effort` phrase, full-bodied effort slider). It drops the retired `EffortSegmentedControl`
  and says that a row with a selected fill carries no checkmark.
- `DESIGN.md` §11 adds a `PHIL-01..07` review gate.
- `.agents/skills/goat2/references/design-system.md` gains the same seven rules as a pre-edit checklist item, and the
  skill description and `AGENTS.md` point to them.

## Method

1. Three read-only research tasks (Codex `gpt-6.1-terra`, `xhigh`) read disjoint slices: web Settings, Fleet and
   Command Palette; web threads, diff, pickers, Inbox, Usage and Media Studio; and mobile. They returned 17 candidates.
2. Targeted sweeps by the lane over both apps for chromatic Tailwind classes, checkmarks on selected rows, segmented
   controls and conditional toolbar controls added 11 more candidates.
3. Every candidate was reopened at the cited lines. Four were dropped (listed at the end), and the rest are below.

Severity follows the lane brief. **P1** is a clearly visible violation on a primary shipped surface. **P2** is visible on
a secondary surface or only in some states. **P3** is polish.

## Findings

### Bundle A — Web status color silence (`PHIL-02`, `PHIL-03`, `INV-08`)

One PR, `ci:web`. Replace chromatic hues on running, completed and default states with neutral ink, and keep color only
for danger, needs-you and Fleet telemetry (§1.2 item 1, §2.2).

| # | Sev | Principle | Location | What the person sees | Fix |
|---|---|---|---|---|---|
| A1 | P2 | 03, `INV-08` | `apps/web/src/components/ThreadStatusIndicators.tsx:527-531` (`colorClass: "text-teal-600 dark:text-teal-300/90"`, `pulse: true`) | A teal pulsing terminal glyph on sidebar thread rows while a terminal runs | Neutral `--fg-muted` glyph with the shared stepped running treatment, no hue |
| A2 | P2 | 03 | `apps/web/src/components/ThreadStatusIndicators.tsx:842-852` (`group-hover/sidebar-row:text-violet-600`, `text-success-foreground`) | PR badges on sidebar rows turn violet or green on hover. Violet is not a design token. | Keep the PR state in the glyph shape and label and hover to `--fg-primary`. The color of a PR state stays in the PR panel, where §1.2 allows explicit status badges. |
| A3 | P2 | 03, `INV-08` | `apps/web/src/agents/V1AgentsDetailsSection.tsx:162-167` (`"bg-info"` running, `"bg-success"` completed) and `:300-303` (`text-info` running count) | Blue dots and blue "N running" text for launched agents, green dots for finished ones, in Thread Details | Running uses the neutral stepped ring, completed is a clean row, and failed stays neutral ink (§1.2 item 1) |
| A4 | P2 | 02, 03 | `apps/web/src/components/chat/ThreadAutomationsPanel.tsx:344-350` (`running: "bg-info"`, `success: "bg-success"`) and `:516-521` (bordered status badge on every row) | Every schedule row shows a dot and a bordered badge, even `Idle`. Running is blue and success is green. | Show nothing for `idle`, a neutral indicator for running or paused, and `--signal-danger` text for error. Drop the badge border (`INV-03`). |
| A5 | P2 | 02, 03 | `apps/web/src/components/chat/TurnArtifactCards.tsx:191-195` (`dot: "bg-success"` for created/saved, `"bg-info"` for updated) | Artifact cards in the timeline carry a green "Created"/"Saved" or blue "Updated" dot whenever the artifact's machine is online (offline cards get a gray dot) | Drop the dot for the default `created`/`saved` state, show `Updated` as muted text only |
| A6 | P2 | 03 | `apps/web/src/components/chat/ComposerTasksBadge.tsx:48-59` (`h-[3px]`, `"bg-success"`, `"bg-primary"`) | A 3px segmented task bar in green and ink next to the composer | One full-bodied monochrome progress track (`PHIL-03`), completed segments in `--fg-primary`, pending in the recessed track |
| A7 | P3 | 03 | `apps/web/src/components/settings/ProviderModelsSection.tsx:588` (`fill-current text-warning`) | Favorite models get an amber filled star in Settings > Providers | Filled star in `--fg-primary` |
| A8 | P3 | 03, tokens | `apps/web/src/composer/ComposerTriggerMenu.tsx:163` (`bg-emerald-500`) and `:197` (`text-amber-500`) | A raw emerald "app running" dot and a raw amber shield in the `@` menu | Neutral running dot. The computer-use notice uses the `--signal-warning` token. |

Files: `ThreadStatusIndicators.tsx`, `V1AgentsDetailsSection.tsx`, `ThreadAutomationsPanel.tsx`, `TurnArtifactCards.tsx`,
`ComposerTasksBadge.tsx`, `ProviderModelsSection.tsx`, `ComposerTriggerMenu.tsx` and their tests.

### Bundle B — Web invariant silhouette and toolbar grammar (`PHIL-04`, `PHIL-05`, `PHIL-07`)

One PR, `ci:web`.

| # | Sev | Principle | Location | What the person sees | Fix |
|---|---|---|---|---|---|
| B1 | P2 | 04, 05 | `apps/web/src/components/DiffPanel.tsx:990` and `:1075`, `:1097` (`{diffFileKeys.length > 0 && (`, `{testFileCount > 0 && (`) and `:1014-1032` (`variant="segmented"` beside ghost `Toggle`s) | Diff toolbar icons appear and disappear as files load or when test files exist, so the remaining icons shift. A bordered segmented track sits among flat ghost toggles. | Keep every toolbar slot and dim unavailable ones in place. Render layout (stacked/split) in the same flat ghost-toggle grammar as wrap and whitespace. |
| B2 | P2 | 04 | `apps/web/src/components/CommandPaletteResults.tsx:52-55` with `apps/web/src/components/CommandPaletteContent.tsx:68-75` (`max-h-[min(28rem,70vh)]` and no minimum) | The `⌘K` panel shrinks to a short empty line when a query has no results, so the footer jumps up while typing | Give the result panel a stable height for the session and render the empty state inside it |
| B3 | P2 | 04 | `apps/web/src/slot-features/media-studio/MediaPromptBar.tsx:183-200` (`{studio.ratios.length > 0 ? (`, `{resolutions.length > 0 ? (`), `MediaStudioMode.tsx:179-190`, `MediaStudioOptions.tsx:127` and `:162` (`return null`) | Switching to a model without ratio or quality options removes those chips and sidebar sections, so the following controls move | Keep the chips and sections and show them dimmed with `Auto` when the model has no choices |
| B4 | P2 | 05 | `apps/web/src/usage/UsageHeader.tsx:116-149` (`variant="segmented"` and `variant="outline"` provider menu in one `flex` group) | A segmented view switch and an outlined dropdown button side by side in the Usage header | Express the view switch and the provider filter in one grammar (two flat `▾` dropdowns, or a flat segmented switch with a flat `▾` filter) |
| B5 | P3 | 07 | `apps/web/src/media-gen/media-studio.css:1515-1520` (`flex: 0 0 288px`, no narrow `@media` rule) | At the `768px` narrow desktop width checked in §11 the providers pane keeps 288px and squeezes the media stage | Below a narrow breakpoint, open the providers pane as an overlay sheet over the stage |

Files: `DiffPanel.tsx`, `CommandPaletteResults.tsx`, `CommandPaletteContent.tsx`, `MediaPromptBar.tsx`,
`MediaStudioMode.tsx`, `MediaStudioOptions.tsx`, `media-studio.css`, `UsageHeader.tsx`. `UsageHeader.tsx` is not in the
Wave 5H file list.

### Bundle C — Web nested boxes and mixed settings grammar (`PHIL-01`, `PHIL-05`)

One PR, `ci:web`.

| # | Sev | Principle | Location | What the person sees | Fix |
|---|---|---|---|---|---|
| C1 | P2 | 01 | `apps/web/src/inbox/inbox.css:432-445` (`.goat2-inbox-option` `border: 1px solid var(--border-subtle ...)`) inside `.goat2-inbox-card` `:422-430` | Every answer option of an Inbox question is an outlined box inside the outlined question card | Borderless options with spacing, a neutral selected fill and `:focus-visible` ring |
| C2 | P2 | 05 | `apps/web/src/settings/ComputerUseCursorSettingsCard.tsx:302`, `:316-321` (`role="radiogroup"`, `SEGMENTED_TRACK_STYLE`), `:371`, `:396` | Settings > Computer Use cursor card mixes switch, segmented pill, switch, switch in one group | Make `Name label` a flat `▾` select row like the other choice rows, keep the switches |
| C3 | P2 | 01 | `apps/web/src/settings/VoiceSettingsPage.tsx:495-507` (`` border: `1px solid ${LINE}` ``) inside `CARD_STYLE` (`:465`), plus `SUBTLE_BOX_STYLE` at `:428`, `:488`, `:604` | Each installed voice model is a bordered box inside a bordered section card | Flat rows separated by space inside the one section card. Keep a single `--surface-code-well` tray only where raw detail is shown. |
| C4 | P2 | 01 | `apps/web/src/settings/connectors/ConnectorApprovalCard.tsx:48` (card `border`), `:74` (`rounded-lg border border-border/70 bg-muted/40`), `:121` (`rounded-lg border border-border/60`) | The send-approval card holds a bordered header-field box and a bordered body box | One card. Fields and body are separated by space and one tonal step. Keep the `Full access` guard badge (security exception, `UX-STATE-01`). |
| C5 | P2 | 01 | `apps/web/src/usage/AccountQuotaDistribution.tsx:268-277` (`rounded-md border border-border/70 bg-background`) inside the bordered account card `:160-162` | Machine links are outlined pills inside an outlined account card on Usage > Remaining | Flat links with a neutral hover and `:focus-visible` ring |
| C6 | P3 | 01, `INV-03` | `apps/web/src/composer/V1ThreadComposer.tsx:645-668` (`rounded-full border px-2`) | The usage-threshold chip is a bordered pill inside the composer card | Keep the warning or danger color (genuine status). Drop the border and keep a tonal fill only. |

Files: `inbox.css`, `ComputerUseCursorSettingsCard.tsx`, `VoiceSettingsPage.tsx`, `ConnectorApprovalCard.tsx`,
`AccountQuotaDistribution.tsx`, `V1ThreadComposer.tsx`. `V1ThreadComposer.tsx` is outside Wave 5E's control set,
but rebase on any composer lane that is open when this bundle starts.

### Bundle D — Mobile thread list status, double marks and sheet geometry (`PHIL-01`..`PHIL-05`, `INV-08`)

One PR, `ci:mobile`, Release Hermes simulator proof on the paired seeded host (`AGENTS.md` §8). Start after Wave 5F,
6B and 6C free the shared simulator.

| # | Sev | Principle | Location | What the person sees | Fix |
|---|---|---|---|---|---|
| D1 | **P1** | 02, 03, `INV-08` | `apps/mobile/src/features/threads/thread-list-v2-row-meta.tsx:62-67` (`DONE_STATUS_LABEL`, `"checkmark.circle"`, `"text-adaptive-emerald-700-300"`) used by `thread-list-v2-items.tsx:478-481` (`?? (isUnread ? DONE_STATUS_LABEL : undefined)`) | An unread finished thread on the phone's main thread list shows a green check-circle "Done" label, unless it is the selected row (selected-row colors, `:1095`, `:1122-1125`) or shows `Woke` (`:1058-1086`) | Unread is weight `600` only and Done is a clean row (`INV-08`). Remove `DONE_STATUS_LABEL` from rows. |
| D2 | **P1** | 03, `INV-08` | `apps/mobile/src/features/threads/thread-list-v2-row-meta.tsx:25-36` (`text-adaptive-indigo-600-300`, `text-adaptive-fuchsia-600-300`) and `:49-54` (`Failed` in `text-danger-foreground`) | On rows that are not selected, `Input` labels are indigo, `Request` fuchsia and `Failed` red on the main list (the selected row switches to selected-row colors, `thread-list-v2-items.tsx:1095`, `:1122-1125`) | `Input` and `Request` are needs-you states and use `--signal-needs`. `Failed` stays neutral ink per §1.2 item 1. |
| D3 | P2 | 01 | `apps/mobile/src/features/fleet/FleetSwitcherSheet.tsx:166-187` and `:217-220`, `:254-261` (`selected ? "border-border bg-grouped-card"` plus `"checkmark"`) | The selected machine in the Fleet switcher is both a bordered filled card and a checkmark row | Keep one mark, the filled row without the border, and drop the checkmark |
| D4 | P2 | 05 | `apps/mobile/src/features/settings/MemoryV2Screen.tsx:1279-1317` (`SettingsSwitchRow`, `SegmentedControl` for `Keep daily notes`, `SettingsSwitchRow`) | Settings > Memory mixes switch, segmented pill, switch in one section | Make retention a choice row that opens a menu or pushed picker (`ListChoiceRow`), keep the switches |
| D5 | P2 | 04 | `apps/mobile/src/features/threads/git/GitBranchesSheet.tsx:90-95` (`sheetAllowedDetents: "fitToContents"`, Android) with `:208-218` | On Android the branch sheet grows as branches load, from one loading line to a long list | A fixed detent with a scrolling branch list, loading and empty lines inside it |
| D6 | P2 | 01 | `apps/mobile/src/features/workspace/InboxTabScreen.tsx:1377` (`rounded-2xl border border-border bg-screen`) inside the grouped card at `:1236` | An approval's detail is a bordered card inside the bordered machine group | Show the detail as selectable mono text on a flat recessed tray without a border |
| D7 | P2 | 01 | `apps/mobile/src/features/home/MobileThreadGroupsSection.tsx:172-176` (member `rounded-xl bg-grouped-card`) and `:141-145` (`rounded-full border border-border` Board pill) | Home thread groups hold raised member cards and a bordered Board pill inside the group card | Flat member rows, borderless Board action at rest with the existing filled selected state |
| D8 | P3 | 01 | `apps/mobile/src/features/library/HostMemoryBrowser.tsx:586` and `:611` (`border-b border-border` on every row) | Library memory rows draw a rule under every folder and file | Spacing and the pressed tint, no per-row rule |

Files: `thread-list-v2-row-meta.tsx`, `thread-list-v2-items.tsx`, `FleetSwitcherSheet.tsx`, `MemoryV2Screen.tsx`,
`GitBranchesSheet.tsx`, `InboxTabScreen.tsx`, `MobileThreadGroupsSection.tsx`, `HostMemoryBrowser.tsx`. None is in a
running lane's file list. D1 and D2 can ship alone first if the simulator slot is short.

## Recommended dispatch order

| Order | Bundle | Why first | Labels |
|---|---|---|---|
| 1 | D (at least D1–D2) | The only P1s. They sit on the phone's main thread list. | `ci:mobile` |
| 2 | A | Status hues on the web sidebar, Thread Details and timeline, the most frequent screens | `ci:web` |
| 3 | B | Visible layout jumps in Diff, `⌘K` and Media Studio | `ci:web` |
| 4 | C | Nested boxes on secondary Settings, Inbox and Usage surfaces | `ci:web` |

The four bundles share no file, so they can run in parallel.

## Candidates dropped after verification

- Media Studio chip spacing (`media-studio.css:620` `gap: 4px` with `:635` `padding: 0 7px`). The padding is the hit
  area of borderless chips, so nothing is counted twice visually.
- Media option menu height (`media-studio.css:795-796`). Folded into B3, which owns the option-count behavior.
- `apps/mobile/src/features/goat-bot/MobileBotHomeList.tsx:20-26`. The hairlines build the grouped card's frame and row
  separators, which §1.3 `PHIL-01` keeps for real list boundaries.
- Chromatic classes that the canon allows (diff add/remove washes, `--signal-warning`/`--signal-danger` banners, Fleet
  machine health, PR check states in `forge/pullRequestPresentation.tsx`).

## Verification

- `pnpm check:ratchets`: see the PR description for the run on the final head.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: see the PR description for the run on the final head.
- Independent review of the docs and audit accuracy: see the PR description.
- NOT RUN: builds, unit, browser and e2e tests, and simulator runs. This PR changes Markdown only, and the findings come
  from reading source at `bc36b46b923`, not from rendered screens.

