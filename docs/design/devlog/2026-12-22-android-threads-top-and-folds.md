# Android Threads tab: what stands above the threads, and how it folds (Beta .23, lane A8)

2026-12-22 · base `pr/android-native-beta22` `b12ecfe497` · compared with `goat2` `51d82f5052`

## Problem

The top of the native Threads tab held a stack of bot attention rows and a "Create group" row before the first thread, and
child threads folded into a bordered pill. React Native and web do neither.

## What React Native and web do

| Part | React Native (`apps/mobile/src/features`) | Web (`apps/web/src`) |
|---|---|---|
| Bot attention events | No row; `goatBotLocalAlerts.ts` reads them only for computers that report `goatBotAttention` | A sound and an OS notification (`notifications/coordinator.ts`), no row or card |
| Thread groups | `MobileThreadGroupsSection` is mounted only by tests | Sections only when groups exist (`orchestration/ThreadGroupSections.tsx`), after the top sections; a thread's menu starts a group (`sectionMenu.ts`) |
| Bots fold | Heads the list, green dot per run, bot face per row, stays 2.5 s after a run (`threads/ThreadListBotsFold.tsx`, `threadListBotsFoldAtom.ts`) | The same (`threads/BotCodingFold.tsx`) |
| Child threads | One plain line, dots at the right edge, opens in place (`threads/thread-list-v2-group-rows.tsx`) | The same (`sidebar/Goat2SidebarLaunchGroup.tsx`) |

## Decisions

- The attention rows are gone, and with them the `subscribe_attention` subscription, which only the list opened. It never led
  to a notification: it was open only while the Threads tab was on screen, and `PhoneAlertPoster` posts nothing while the app
  is visible. Phone notifications come from `phone_alert` frames and FCM as before.
- Nothing about groups shows without a group. The first group starts from a thread's menu ("Move to group").
- Groups stand after the bots fold and Priority, as flat sections with the list's own header.
- The "New group" button left the groups' header too, so an empty group can no longer be made on the phone (web has none either).
- The child-thread fold is a 30 dp line with up to eight dots, filled from the host's counts. Nested rows are only indented.
  30 dp is React Native's height; `DESIGN.md` asks for 48 dp touch targets on Android.
- Bot rows show the bot's face and no running time, as in React Native.
- The bots fold keeps a thread for 2.5 s after its run (`ThreadsBotsFoldHold.kt`), and a list with only bot work still says that
  there are no threads.

## Left as it was

- A bot's failed or finished work may reach the phone without any alert while the app is in the background. That was so before.
- The Working, Snoozed and Settled headers still say "Expanded" or "Collapsed" in English to a Korean screen reader
  (`designsystem/components/GoatListSectionComponents.kt:74`, outside this lane).
- The one-line Decisions link stays at the top. React Native shows it only without the tab bar.
- A thread in a group is also listed below; web takes it out of the project's own list.
- The machine and project filters also filter the bots fold; React Native's fold ignores them.
- React Native's "Other machines" rows for threads this phone has not loaded have no Android counterpart yet.
