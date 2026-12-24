# Agent alert scope, bot chat suggestions and the pending request list

## Goal
P1-15 (lane W3-L3), web part. A person who picks "Only my agents" sees a dock badge that follows the choice, the empty
bot composer offers the host's next prompt as the thread composer does, and every request a bot is waiting on stays
visible in its chat, with a clear alert when another one arrives while one is open.

Loop: satisfy-spec, class C3, one work phase (P, A, B, C, D). Stop when the acceptance rows below are proven or a row is
listed under NOT RUN. Outcomes: DONE, or BLOCKED on a constraint this lane may not change (caps, host-core).

## Baseline & Audit Evidence
Baseline `2dabcb1fe38` (#7306), read 2026-12-24.

- The roadmap row says "Only my agents" exists on Android only. Observed in code: the host contract already has it
  (`crates/goat2-contracts/src/notifications.rs:107`, wire `notifications.agentScope` = `all_agents` |
  `owned_agents_only`), the host applies it to pushes and the push badge (`crates/goat2-host-core/src/push/doorbell.rs:33-95`),
  iOS has it (`apps/mobile-ios/Sources/Features/Settings/Notifications/SettingsNotificationsViewModel.swift:242`), Android has
  it, and web has the settings row in nine languages (`apps/web/src/NotificationSettingsScreen.tsx:545`) and applies it to
  banners and sounds (`apps/web/src/notifications/coordinator.ts:389`).
- The gap: the web dock / taskbar / favicon badge (`apps/web/src/notifications/needsYouBadge.ts`) ignores the choice, the
  settings row has no test, and each web reader compares wire strings itself.
- The host offers suggestions on every thread, bots included (`crates/goat2-host-core/src/prompt_suggestions.rs:82-120` has
  no kind check). Only `ThreadColumn.tsx:756` shows them.
- The dock (`apps/web/src/dock/useRequestDock.tsx`) shows one request, a pager and a "Show all" switch. A new approval sorts
  first and replaces the question the person is typing into, because without an explicit choice the first entry is active.
- `apps/web/src/app/BotChat.tsx` is exactly 1000 lines and `file-lines-over-1000` is 0. `useRequestDock.tsx` is 978.

## Decisions
1. **No second setting.** `AgentAlertScope` = `all` | `owned_only` is a typed client reading of the existing host field
   in `@goat2/client` (`agentAlertScope.ts`). The wire values stay, so iOS, Android and older hosts keep working. A new
   persisted field would give two sources of truth. Unknown or absent reads as `all`, the host's default.
   Value chain: created in the settings Select, written by `withAgentAlertScope` into `update_settings.notifications`,
   read back by `agentAlertScopeOf`, consumed by coordinator, badge and settings row. Contracts, host, iOS, Android: N/A,
   they already carry the wire value.
2. **The badge follows "Only my agents".** With `owned_only` it counts the inbox's counted local items whose thread has an
   owned lineage, plus the owned cards it could not read, never another machine's. The host's push badge has the same rule
   with two deliberate differences: it says 0 until its inbox has settled and skips a thread it could not read, the local
   badge counts the owned cards in both cases. The bell, the tray and the Inbox list stay complete: they are lists inside
   the app, the badge is an alert. Lineage is read at each publish over the few waiting cards only, so a parent or bot
   change is never stale. The shared lineage rule now also refuses `thr_sidecar_` threads, as the host does.
3. **Suggestion:** BotChat uses the thread's hook, gate and ghost component. Extra gates: a fenced bot and a draft addressed
   to another bot offer nothing. The ghost lost its 70% opacity and its Tab key uses the control radius for 24px and below
   (`--radius-mark`, DESIGN.md 2.3), in thread chat too, since both share the component.
4. **Pending list, bot chat only (opt-in `pendingList` on the dock hook).** With two or more requests the pager and the
   "Show all" switch give way to a list of every request (type, first line), five rows before it scrolls, the open one on
   `--raised-row-selected`, its panel below, "Not now" in the header. One tab stop. Click, Up, Down, Home and End select and
   keep the focus on the row. Thread chat, worker panel and agent detail keep the pager.
5. **An arrival never takes the composer away.** The open request is remembered from the first one on. It changes when the
   person picks another or it closes, and then the one in its place is next. An arrival gets a "New" mark until it is
   opened, and a polite live region outside the drawer names it. After "Not now" the dock stays folded and the cap says
   New: unfolding would hand a question the message being typed. No sound while the chat is on screen (the coordinator's
   rule for a viewed thread stays). Out of view each new ask already alerted, now with a test.
6. The memory lives in `keptDocks`, so leaving the chat or a reconnect finds the same request open and marks only what
   opened meanwhile. The first live list is the baseline and marks nothing.

### Plan audit (independent, Opus 5.6 high, 2026-12-24): GO-WITH-FIXES, 2 blockers
Accepted into the plan before the build: the folded dock (5), the hold from the first request and after an answer (5),
memory across a remount (6), the always mounted region, `surfaces.composer.types.ts`, no new `useRenderPhase`, the
recorded badge differences, remote cards by store key, `thr_sidecar_`, list keyboard and height, the roadmap correction,
stale comments. Not taken: waiting for the first settings frame before the badge publishes (see Open Gaps).

## File map
| File | Change |
| --- | --- |
| `packages/goat2-client/src/agentAlertScope.ts` (+ test, export in `exports/settings.ts`) | type, read, write, owned lineage moved from the coordinator |
| `apps/web/src/notifications/{prefs,coordinator,needsYouBadge}.ts`, `ThreadNotifications.tsx` | read the typed scope, scoped badge that recounts on a scope change |
| `apps/web/src/NotificationSettingsScreen.tsx` | the row uses the typed scope |
| `apps/web/src/dock/DockPendingList.tsx`, `dock/pendingArrivals.ts` (+ tests) | list, header, live region, arrival state |
| `apps/web/src/dock/useRequestDock.tsx`, `DockQueueChrome.tsx`, `requests/useDock.tsx` | opt-in, hold the active request |
| `apps/web/src/app/BotChat.tsx`, `composer/insertDroppedThreadContext.ts` | suggestion, `pendingList`; bot and thread chat share one drop helper, which keeps BotChat within 1000 lines |
| `apps/web/src/composer/ComposerSuggestionGhost.tsx` | contrast and radius |
| `apps/web/src/i18n/translations/*/dock.json` | `dock.list.*` in nine languages |
| `apps/web/e2e/bot-pending-list-and-suggestion.spec.ts` | light and dark proof and captures |

Out of scope: `apps/mobile-ios/project.yml` and entitlements, `artifacts/`, `BotLibrary.tsx`, `sidebar/`,
`crates/goat2-host-core/src`, any cap or budget.

## Acceptance
| Row | How it is triggered | Proof |
| --- | --- | --- |
| Badge scoped | shared-bot ask + own ask, switch scope; parent bot loses ownership with no change to the child card | `needsYouCount.test.ts` |
| Scope row writes the wire value and keeps other fields | pick "Only my agents" | `notificationSettings.test.tsx` |
| Suggestion in bot chat: shown, Tab fills without sending, hidden while running, asked, addressed elsewhere | `thread_prompt_suggestion` frame | new BotChat test |
| All requests listed, selectable by pointer and keys | 3 open requests | dock test, e2e |
| Arrival keeps the typed answer, marks New, announces once | approval arrives while a question is typed | dock test, e2e |
| Reconnect marks only what is really new | requests empty while disabled, then return with one more | arrival test |
| Second ask alerts out of view | `openAsks` 1 to 2 | coordinator test |
| No layout shift, 4.5:1 | bounding boxes, computed contrast | e2e |
| Budgets and ratchets | `pnpm --filter @goat2/web check:entry-bundle`, `pnpm check:ratchets`, `check:i18n`, `check:frontend`, `typecheck` | output |

### Code review (independent, Opus 5.6 high, 2 rounds, 2026-12-24)
Round 1 GO-WITH-FIXES, 1 blocker: behind a folded dock a message could decline an approval the person had never opened.
Eight smaller findings (a silent replacement behind the fold, repeated announcements, memory lost to a pager composer on
the same thread, a plural, "Not now" lost on a reconnect, focus lost with a closed row, an untested helper, this entry).
All fixed, each code finding with a test that failed first. Round 2 PASS with two leftovers, also fixed the same way:
a message past a folded dock declines only the approval that was open when it was folded, and an arrival that lands
together with a replacement is still announced. The leftovers' fix came after round 2 and was not reviewed again.

## Active Branches/SHAs
| Branch | Owner | Scope | Base |
| --- | --- | --- | --- |
| `goat2_w3_l3` | W3-L3 | this entry | `bd6059e164` |

## Verification Proofs
On the change rebased onto `bd6059e164`, Linux, Node 22 (the repository asks for 26), 2026-12-24.

- `vitest run --project unit --project unit-compiled` (apps/web): 12,014 passed, 20 failed, 3 skipped. None of the 20 is in
  a file this change touches. Run alone, 18 of them fail the same way on the untouched base `bd6059e164`
  (`AccountMeshJoinPanel.recovery`, `developerSettings`, `ProofTimelineCard`, `failedMarks`, `liveVoiceV2`), and the other
  two (`keybindingsHost`, `checkpointRollback.guards`) were 5 s timeouts under load that pass alone.
- `vitest run` (packages/goat2-client): 4,191 passed.
- `playwright test bot-pending-list-and-suggestion bot-activity-needs-you`: 17 passed, light and dark. The composer and its
  text box keep their exact boxes when a suggestion or a request arrives, every text reaches 4.5:1.
- Browser project, `BotCalmChat`, `AsyncWaitingComposerStability`, `ThreadModeAgents`: 30 passed.
- `check:entry-bundle` passed, no budget changed: bots 2,553,643 of 2,593,000 B gzip, `live-voice-session` 20,878 of 21,000,
  `goat.media-studio` 22,439 of 23,000.
- `check:ratchets` passed, no cap changed, no Rust touched. `check:i18n`, `check:parity`, `check:frontend`,
  `check:regex-linear`, oxlint on the changed files, and the web and client typechecks: exit 0.
- Failed before, pass after: the badge scope, the suggestion, the list and the arrival tests. The settings row and the
  second ask out of view already worked and only gained tests.

NOT RUN: Rust, iOS and Android builds and tests (no file of theirs changed). A real host, a packaged desktop app and an OS
badge (the count is proven at the publish call). A screen reader. The other Playwright specs. CI.

## Open Gaps
- iOS extensions: enabling the four targets, the App Group and entitlements needs macOS, Xcode and signing.
- iOS and Android bot chat: next prompt suggestions and the arrival mark, the mobile half of P1-15.
- At startup, until the host's settings arrive, the badge can show the count of every agent for a moment.
- Thread chat, the worker panel and agent detail keep the pager, where a new approval still becomes the open request.
