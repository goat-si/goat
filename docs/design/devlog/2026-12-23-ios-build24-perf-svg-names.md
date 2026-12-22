# iOS Build 24: unrelated thread work, safe remote SVGs, card and board names

## Goal

An open thread does no work for changes on other machines, remote SVGs draw without scripts, and thread
cards and board members show names people recognise. Items: PERF-06, PERF-09, PERF-10, PERF-11, RM-22,
UX-06, UX-13, UX-14, UX-15, and two problems found on Build 23 with a real fleet.

## Baseline & Audit Evidence

- Base: 40fefe7343 (Build 23), 2026-12-22.
- Every workspace change made the open thread scan and sort all cards on the main thread.
- No host accepts decision.list from a phone, so each decision list sent a request that failed first.
- Data images were hashed on each SwiftUI body pass. Remote SVG links opened in a web view with scripts on.
- A reply showed each messaged thread twice, sometimes as "Another thread". Board members without an alias
  showed their raw member id.

## Decisions

- Waiting children and header readiness are read off the main actor. The screen changes only when the
  result differs. A failed header load retries at most every 5 seconds, and only for the open thread.
- The decision list reads the inbox list the connection already has. A connection without one asks again
  with acceptParts, because the host refuses lists over 8 MiB otherwise.
- Remote SVGs are limited to 2 MB and 60 seconds, sent without cookies, and drawn by ThreadSafeSVG.
- A reply mounts one stack of thread cards. Titles come from the listed thread first.
- A board member is named by its thread title, then its alias, then a short id.

## Branch & Commits

goat2_ios_b24_l6_perf_decision_svg_a11y: 8143e8e541 and the commit that adds this entry. No pull request.

## Verification

- swift build --build-tests with warnings as errors passes.
- Full macOS suite: 4,910 tests, 84 skipped, 0 failures. An earlier full run had three failures that
  passed alone and in both later full runs.
- Build24PerfSvgA11yTests: 27 tests pass. They also pass in a scratch copy of the package linked to a
  macOS build of the Rust client, which compiles RustThreadBoardProjectorBridge.
- GOAT2Native Debug simulator build passes. File length ratchet 0 / 0, discipline 0 findings.
- Independent review of 8143e8e541: PASS, no P0 or P1. Three of its P2 findings were fixed afterwards: the
  header retry limit, the Korean swipe hint, and a dropped assertion. That follow-up was not reviewed again.

NOT RUN: on-device or simulator UI pass, CPU measurement, iOS build linked to the Rust client (the iOS Rust
targets are not installed on this machine).

## Open follow-ups (P2)

- Remote .ico links still open in FileWebPreview, which runs scripts. A server could return a scripted SVG
  there. The brief covered .svg links only.
- These one-second timers still ignore the app state: ThreadWorktreeSetupCardView, ThreadGitProgressOverlay,
  ThreadAgentsRouteScreen, ComposerConnectionNotice.
- Visible swipe button labels in ThreadRowActions and the load-earlier rows in ThreadFeedRowView are English
  only. The load-earlier rows also use .caption, which is below 12pt at small text sizes.
- VoiceOver reads the subagent group's elapsed time from the last redraw.
- NO_REPLY is not filtered in AgentAwarenessModels and GoatBotFullViewModel+Home.
- TurnThreadCardsView keeps target lookup code that only tests use, and a recreated target-only card can
  request its turn item again.
