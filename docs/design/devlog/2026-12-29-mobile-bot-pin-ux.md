# Bot pins on the phone without visible buttons

## Goal
Pinning a bot is easy to find and never in the way. The Bots tab on iPhone and Android shows faces, names and
messages only. Pin and Unpin live in the long-press menu, a swipe on iPhone, the bot's own page and the screen
reader's actions.

## Baseline & Audit Evidence
Baseline `404f735b81` (2026-12-29).

- Observed (owner screenshot): an Unpin pill under every pinned bot except GOAT, and an arrow plus a pin icon on every row.
- Read in code: pins are saved per computer on each phone (`goat.bots-pinned.v1`, `BotPinStore.swift`,
  `BotPinnedStore.kt`). They do not sync between devices. The rules (main bot fixed, six at most) are in
  `crates/goat2-client-core/src/domains/bot_session/roster_layout.rs` and did not change.
- Read in code: a long press on iPhone opened a Hide bot dialog. Android has no Hide action.
- Read in code: thread rows have no arrow on either platform. Android's shared swipe row moves to the left only.

## Decisions
- Remove the pills, pin icons and row arrows on both platforms (owner). Settings and Library keep arrows, which lead to pages.
- iPhone rows: system context menu with Pin or Unpin, and Hide. Hide no longer asks first: Hidden bots brings the bot back.
- iPhone faces: a system `Menu` with a primary action (tap opens the bot, a long press opens the menu) and the bot's name as its
  title. The faces share one List row, where iOS 27.3 joined every `contextMenu` into one. The menu opens over the face, so it names the bot.
- iPhone: swipe right to pin. The tab became a `List`, because `swipeActions` outside a List needs iOS 27 and the app
  supports iOS 18.
- iPhone, six pins: the swipe shows Pin (6/6), disabled, and has no full swipe. Without a swipe action iOS took the swipe for a tap and opened the chat.
- Android: no swipe. A swipe to the right starts at the system Back edge, and rows of this app swipe to the left only.
- At six pins iPhone leaves Pin out of the menu, as Apple asks for context menus. Android shows it disabled with the
  reason, because its menu would otherwise be empty and the long press would do nothing.
- Both: a Pin to top switch on the bot's page (Home sheet), not shown for the main or a hidden bot. The list and the switch
  use one model, so they cannot disagree.
- Both: the unread line keeps its room, so a new message moves no name. Four pinned bots make two rows of two on iPhone too,
  as on Android.
- Moving is animated unless Reduce Motion is on or the animator scale is 0. There is no question before pinning.
- Also fixed on the way: the word Unread in Android rows was always English, and iPhone used the wrong computer's pins after the
  active computer changed while another one was picked.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/mobile-bot-home-pin-ux` | MOBILE-BOT-HOME-PIN-UX | iPhone and Android Bots tab, bot Home sheet | not pushed (2026-12-29) |

## Review
Independent Opus review of `f147c52cce`: no P0, two P1. Fixed: on Android a search said no bot could be pinned. The other
one was confirmed on the Simulator: a long press on GOAT opened the menu of another bot and offered Unpin. Fixed with a `Menu` per
face in `eaac2768a0`. Round 2 on that commit: no P0 or P1. Its three P2 and three P3 are handled: an explicit menu style, taps checked
on the Simulator, a wider source guard and corrected notes here. A tail review
of `eaac2768a0..96936df4b9`, which includes the disabled swipe and its count, found no P0, P1 or P2 and four P3. The same held for `bdc5822fc7`, with one P3 on this file. Also fixed: faces cut off or jumping while they move on Android,
the switch matching a bot of another computer or missing before the Bots tab was opened on iPhone, and missing gesture tests.

## Verification Proofs
iPhone, `swift test` on macOS:
- Whole suite without `Build26NewTaskListInboxTests`: 7,610 tests, 106 skipped, 1 failure
  (`testReplyAfterASilentMarkerAndLeakedEchoShowsOnlyTheAnswer`, thread message sync, BASECHECK). One test of the left out class
  hangs on this Mac in a Contacts service call.
- Final code (`bdc5822fc7`), the bot test classes: 119 tests, 2 skipped (opt-in pictures), 0 failures.
- Final code, whole suite without the same class: 7,615 tests, 106 skipped, 2 failures. One is the BASECHECK above. The other,
  `testThePageTalksWebRTCWithTheSystemWebView`, reached its 10 s limit under load and passed alone.
- `BotPinActionsTests` (16): what each bot offers, the switch, on a rendered list the VoiceOver actions and the leading swipe,
  the unread line in English and Korean, that the faces use no `contextMenu`,
  that a full strip keeps the swipe and refuses a seventh pin, and that a search counts every pinned bot. These run on a Mac, where a face is a plain button: they do not cover the iPhone `Menu`.

iPhone Simulator (`GOAT Dev iPhone`, iOS 27.3, Korean, paired to a scratch Dev host with five bots), through Phone Use:
- The two pins of the baseline app were still there after the new app was installed over it.
- With five pins, a long press on each face opened a menu with that bot's name. Unpin removed the last face, not the first.
- A long press on GOAT opened no menu. Letting go opened its chat, as a tap does.
- After the menu style was set: a tap on each of the five faces opened one page, and one Back led to the list. Four showed their own bot,
  the fifth was a bot of a deleted host and showed the unavailable page. Taps between faces did nothing. Long presses were repeated.
- A swipe with a full strip opened the chat before the fix. After it the list stayed and the pins did not change (first with bots of
  two hosts, then with six member bots of one host).
- A full swipe left the disabled button stretched over half the row. Without full swipe it settles at its size. The label is not cut off
  in Korean or Russian.
- Pictures of the final build in Light and Dark: two and five pins, both menus, the full strip swipe and the switch.
- Row menu, short swipe with its button, and full swipe pinned the bot. The switch on the bot's page and the list agreed.
- Pictures: before and after with two pins and five pins after, in Light and Dark. Zero, one, three and four pins, the row menu, the
  swipe, the switch and text size accessibility-large in Light. The face menu in Light and Dark.
- The unread line was rendered headless in Light and Dark: the scripted bot answered before its chat was left.

Android, Robolectric:
- `BotPinRenderTest` (8): menu pins and unpins, GOAT offers nothing, TalkBack action, full strip, names in line, no animation.
- `BotPinTouchTest` (2): a held finger is felt once, opens the menu and not the bot. A tap opens the bot.
- `BotsTabStateTest` (18, one for pins during a search), and `testPreviewDebugComposeUnitTest` (one process per class): 782 tests, 1 skipped, pass.
- These need `native/goat-pen-rs/generated` to be absent or complete. An iOS core build leaves Kotlin bindings there without a
  library for the Mac, and 296 tests then fail with an `UnsatisfiedLinkError`.
- Native ratchets, surface parity and client parity pairs: pass.

## Open Gaps
- Pins do not sync between devices. That needs a host contract and is not part of this work.
- NOT RUN: VoiceOver itself, haptics, Reduce Motion, iOS 18 and a real iPhone. Rows have a swipe and faces a menu besides their
  accessibility actions, so VoiceOver may offer Pin or Unpin twice, and may offer the
  disabled Pin (6/6) without the reason.
- An On switch in Dark is a white knob on a near-white track. All switches of the iPhone app with this tint look so. Not changed here.
- NOT RUN: Android emulator. A popup menu is not drawn in headless renders, so the open menu has a picture of its contents only.
- NOT RUN: `pnpm check:ratchets` (no `node_modules` in this worktree). No TypeScript changed.
