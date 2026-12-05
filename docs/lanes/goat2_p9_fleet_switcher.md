# goat2_p9_fleet_switcher: phone machine switcher and bot provider choice

Lane thread thr_48835b67a92747a898e228b57fc1718e (driven from the coordinator's Part 9 brief). Base: origin/goat2 9cce85520b.
GOAT 1 reference: v1 `916b5ccc1b2`. TS-only lane (apps/mobile); no Rust or contract change.

**Scope.** Design PRD (private, goat-si/goat2-design) `prd-src/part9/index.md` done-conditions 9 and 10, screen spec
`prd-src/part9/screens.md` section 12.2 items 1 and 4. From item 9 only the Machine Pill -> Fleet Switcher Sheet part
(reach any machine in two taps with search and filters); the boot, socket and bootstrap budgets belong to other lanes.

## Audit (origin/goat2 9cce85520b)

| Done-condition part | State | Evidence |
|---|---|---|
| 9. Machine Pill opens the Fleet Switcher Sheet on Bots, Threads and Inbox | LANDED | `MachinePill.tsx`, `FleetSwitcherSheet.tsx` (0237ea6fcb, 402ad6bcea); owner decision 2026-12-03 moved the pill from the bottom dock into each tab's header filter row (6124cc349f), so "bottom" in the PRD text is superseded |
| 9. Sheet: search, health filter chips with counts, Pinned (5), Recent (5), virtualized list sorted Needs you -> Online -> Offline -> Error, + Pair machine; pill tap + row tap switches | LANDED | `FleetSwitcherSheet.test.tsx` "filters 30 machines by health chip & search and switches in 2 taps"; `ThreadListFilters.test.tsx`, `InboxTabScreen.test.tsx`, `BotsTabScreen.test.tsx` |
| 9. Library tab machine switch | PARTIAL | Library opens its own `LibraryMachineSheet` (200a3b2d7e, f8a58e3692): search only above 8 machines, no health filters, no Pinned/Recent, not virtualized. Slice 1 |
| 10. Create a member bot and edit main or member bot with any enabled, ready provider: grouped by provider, model, effort from `optionDescriptors` | LANDED | `MobileNewBotModel.tsx` in `MobileBotEditSheet` (8ac55e24e8), New bot creates then Edit sets the model; `MobileNewBotModel.test.tsx`; host `member_bots_created_on_claude_antigravity_grok_and_codex_run_on_their_providers` |
| 10. Provider groups show each provider's sign-in state | OPEN | groups list ready providers only; an enabled provider that is signed out or failing is simply missing. Slice 3 |
| 10. Switch mid-conversation without a break | PARTIAL | composer model pill switches main and member bots (`goatBotModelPillMenu.ts`); the host keeps the running turn and applies a cross-provider switch on the next turn (`bot_provider_switch_while_running_keeps_active_turn_and_applies_on_next_turn`), but the phone says nothing and has no "switch now". Slice 2 |

## Slices

1. Library uses the shared Fleet Switcher Sheet (no All machines row, Library's own order kept).
2. Bot chat: while a turn runs on another provider than the bot's chosen one, a line above the composer says the switch
   happens next turn, with Switch now (stops the running turn so the switch applies at once).
3. BotProfile model picker: provider groups with a sign-in dot; enabled providers that are not ready show why.

## Landed

| Slice | Squash | Light check |
|---|---|---|
| S1 Library uses the shared Fleet Switcher Sheet | 7e0539b9d5d | PASS aaaaa596d08; P2 (Library picks missing from Recent) fixed in S2 |
| S2 deferred provider switch line + Switch now | 259f841d8da | PASS 29a205305a; P2 member on the main bot's model read the member machine's settings (fixed in S3: the main bot's own menu names it); P3 Korean "(으)로" (fixed in S3) |

Known limit (S2 review P2, kept): Switch now follows the chat's send gate, so a member whose machine is not the main bot's
home (a chat that cannot send either) shows the notice without Switch now.

Follow-ups (P2, not blocking): a member on the main bot's model still draws its pill label and "Same as" subtitle from its
own machine's settings, while the deferred notice now uses the main bot's model (S3 review); verify the provider group
header and model radios with VoiceOver on a device.

NOT RUN: iOS simulator check. This lane host (cpaui-MacBookAir) has only the Command Line Tools, no Xcode, so
`xcrun simctl` is unavailable; installing Xcode is a toolchain change. Screens are covered by the jsdom screen tests.
