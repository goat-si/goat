# Active routines and bounded Web previews

## Design and audit at 4f6ac622f7ff220a2d9c3f48b9fdc251c012f131

Observed in apps/web/src. Scanned 1,073 non-test TSX files for dynamic prompt, instructions,
description, body, command, payload, summary, text, error, preview and preformatted output.
569 matched list, map, row or card markers. Traced candidates to render styles and interaction
context. The scope is default list and summary content. Keep full decisions, approvals,
editors, transcripts, diffs, dialogs opened for detail and authored rich documents readable.

| Surface and baseline path:line relative to apps/web/src | Disposition |
| --- | --- |
| settings/routines/useRoutinesController.ts:82,309, settings/routines/types.ts:240,254, settings/routines/RoutinesMode.tsx:48, settings/RoutinesSettingsPage.tsx:407,449, settings/routines/RoutinesSidebar.tsx:15,257 | Start Active from enabled, including failures. Replace redundant totals with counted Active, Paused, All segments in both main views. Retain Failed access and sidebar search. Clear stale selection on filter changes and membership loss. Offer Paused from zero active, distinct from no search matches and no data. |
| settings/routines/RoutineRowCard.tsx:231,387,390,405 and settings/routines/RoutineCreationCard.tsx:164 | Bound both prompts, list title and project (lines 213,228), webhook details and last error. Keep actions and run metadata outside. GOAT 1 apps/web/src/components/settings/ScheduledTasksSettings.tsx:611,657 at 916b5ccc1b2 clamps two lines and exposes a switch. Add disclosure and status navigation here. |
| SkillsMcpSettingsScreen.tsx:231,375,676,884 and components/settings/settingsLayout.tsx:515 | Bound skill descriptions, fallback path and displayed server command. Keep origin sanitization, badges and counts. Args remain in the editor. |
| settings/projects/ProjectScriptsCard.tsx:185 and settings/secrets/SecretRowCard.tsx:234 | Bound script command, preview URL (line 187) and existing description metadata only. |
| bot-home/ProactiveBriefingCard.tsx:285,410 and orchestration/OrchestrationBoard.tsx:167 | Bound briefing, item and Needs you summaries. |
| hosted/MobileLiteWorkspace.tsx:258,397 and hosted/hostedRuntime.ts:490 | Bound user reply preview with a sibling toggle outside the thread button. Approval summary is decision content. |
| components/pullRequest/PullRequestReviewForm.tsx:32,35,38,45,54 and components/pullRequest/PullRequestStaleReviewComments.tsx:19,33 | Bound recovery list bodies, retain paths and actions. Leave active editors and rendered review threads intact. |
| settings/bot/editCards.tsx:110, settings/ChannelCommonParts.tsx:596, settings/ChannelsSettingsPage.tsx:577, settings/SlackToolOptInsPanel.tsx:98 | Instructions use a textarea. Connections show identifiers and catalog copy. |
| slot-features/bot-inspector/BotOverviewRoutines.tsx:287,310, ProactiveInspectorSection.tsx:286, bot-home/WorkerPanel.tsx:529,546 bot-home/generalWorkTimeline.css:80 and slot-features/bot-inspector/BotOverviewTasks.tsx:282,351 | Existing ellipsis, clamps or detail buttons. app/BotChat.tsx:565 and bot-home/WorkerPanel.tsx:434 render conversation events, not routine list cards. |
| settings/connectors/StarterCatalogDialog.tsx:166, settings/connectors/ConnectorApprovalCard.tsx:196, codexHooks/CodexHookReviewModal.tsx:355 | Catalog clamped. Commands and args in explicit approval detail must remain fully inspectable. |
| inbox/InboxSidebar.tsx:118,148,176, inbox/inbox.css:328,488, inbox/InboxDecisionCard.tsx:153,225, inbox/InboxRequestCards.tsx:226,657, dock/DockQueueChrome.tsx:328 | Single-line summaries, scrollable code or explicit decision detail. |
| fleet/FleetMachinesTable.tsx:215,383, agents/AgentListRow.tsx:21, agents/AgentTimelineSection.tsx:82, agents/AgentDetail.tsx:669,742 | Bounded rows and separate scrollable task detail. |
| components/chat/TimelineWorkEntryRow.tsx:635,647,730, V2ItemInspector.tsx:143,267, CodeModeInnerCallsCard.tsx:401, RemoteReportsCard.tsx:226, ThreadAutomationsPanel.tsx:513,523 | Bound the separate failed work message at TimelineWorkEntryRow.tsx:335. Preserve Retry and Show log. Other rows use truncated summaries, scroll wells and intentional expansion. No change to replies, tool schemas or diff content. |
| composer/ComposerQueuedMessages.tsx:345,501, composer/ComposerTriggerMenu.tsx:672, components/CommandPaletteResults.tsx:267,334, components/ThreadSearchMatch.tsx:46, media-gen/MediaGenCard.tsx:187, media-gen/media-studio.css:424, artifacts/ArtifactViewer.tsx:469, features/genui/GenUiNodeView.tsx:719 | Truncated picker and media rows, short action metadata, search excerpts or selected content. |

## Implementation and verification plan

C3 Web presentation only. No host, persistence, contract or dependency changes. One shared
inline text component measures actual overflow on mount, text change and resize. Wrap long
tokens, clamp to three lines and preserve complete text and line breaks. Only clipped previews
get a native localized button with aria-expanded and aria-controls. Use semantic colors.
Leave Memory, global sidebar, Appearance and thread parenting untouched.

Gate D-1 precedes code changes. Reproduce with synthetic long text in Chromium and test
status membership, search, empty recovery, toggling, geometry, full text and collapse.
Check affected units, catalogs, Chromium, recursive types, lint, ratchets, i18n, production
bundle limits, discipline and whitespace. Independent final review precedes one push and
one ready PR with before and after evidence. Stop on blocking findings or failed gates.

## Implementation evidence

- Design review of 8f7f274f201 passed with zero P0/P1. Both P2s addressed. The script preview
  URL gets a separate disclosure and both All routines controls restore the full list.
- On the old implementation the targeted Routines unit run failed 3 tests. Chromium failed
  all 10 preview cases at b59cecdb295. The added multiline workspace failure test also failed
  before the timeline change (1 failed, 6 passed). The first attempt at shared UI placement
  and a direct resize observer violated the layer and ratchet checks. Use the Web shell and
  lib/observeResize.ts instead. No exceptions or limit changes.
- At 9be016f2afa, affected Web unit tests including catalogGroups passed 158/158. Chromium
  CardPreviews, preparationRetry and McpOAuthRow passed 21/21. Inspected Light and Dark
  captures, including the 768-wide sidebar, paused recovery and scrollable expansion.
  Expanded text stays within 16 lines or 45% of viewport height. Short text has no toggle.
- Final exact-head commands, review and screenshot receipts belong in the PR.
- NOT RUN: live host, packaged desktop and release CI. Web tests use synthetic data.
