# iOS Connect Apps and one-row Bots header (Cycle 1I)

## Goal

A person can open Connect Apps on the phone, see every app a computer can connect with its real state, and finish the
next step there or read what is missing. Google data reaches an AI only after the person agreed to that AI. The Bots tab
header is one row.

## Baseline & Audit Evidence

- Base `758655c980` (iOS Build 26), branch `goat2_ios_apps_hub_connect_apps`.
- Observed at the base: `/api/connectors` sent a `catalog` array the app dropped, app sign-in opened the outside
  browser, a cancelled sign-in said nothing, and Google client IDs went into a raw secret slot.
- Observed at the base: hosts let a phone sign in to an installed connector, and do not let it install one.
- Reported by the coordinator on 2026-12-23: the owner's Google consent copy and the host contract below. The host side
  is not merged, so no current host sends those fields.

## Decisions

- The screen is a projection without words (`ConnectAppsProjection.swift`). Its rules run in a fixed order: a failed
  check after a sign-in is a failure, and an app the host switched off after a denied install has no "Turn on" button.
- An app that is not installed says "Add on computer" until a host sends `phoneCanInstallCatalog: true`.
- Sign-in runs in `ASWebAuthenticationSession`. Each try has its own identity with computer and state. After every
  ending the app reads the computer again, because the host finishes a sign-in before it sends the person back.
- A return address on 127.0.0.1 is the computer, which a phone cannot open. Those hosts get a guided browser and paste
  step, and a pasted address counts only for the try on screen.
- Google consent follows the host policy. The host's `reason` picks the words of a blocked notice. Consent belongs to one
  computer, app and AI (policy with fingerprint, or provider, account and plan when no fingerprint is sent). When that
  changes on a connected app, its row asks again.
- Consent is posted to the host before OAuth starts. A refusal stops the sign-in. Only a missing path on an older host
  lets it continue.
- When bots use different AIs, each AI of a bot with access to the app is asked about. When the list of bots did not
  arrive, every AI the host names is asked about.
- Before the browser step and the paste step of a Google sign-in, the app reads the computer again. The older paste field
  in Settings > Connectors refuses a Google address that belongs to no open try.
- An app with an `unavailableReason` says "Not available yet" and has no connect, add or sign-in button on any page.
- An older host names no AI. The question then says "the AI you chose", and Help lists the providers' own pages.
- The calendar sentence is the owner's. Mail, files and other Google data have their own sentence, because "schedule"
  would be untrue there.
- The privacy link is `https://trygoat.ai/privacy-policy`. It answered 200 on 2026-12-23. The page did not mention
  Google Limited Use on that day.
- A cancelled notice leaves after 8 seconds, except while VoiceOver runs.
- "Change AI" opens the GOAT Bot settings page, where the bot's model is chosen.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `goat2_ios_apps_hub_connect_apps` | `apps/mobile-ios` and this entry | code tip `63d9996f8b`, then this entry (2026-12-23) |

## Open Gaps

- An expired session can still read as connected, because the host updates only its token record. The dot misses it.
- A channel (Slack, Discord, Telegram, GitHub) reads as connected when its connection is enabled on the host.
- An app connected from another device before this version has no consent record on the phone, so the phone does not ask
  about it. The host has to enforce the policy there.
- The host fields and both consent calls are tested against made-up answers only, until the host lane lands.
- The help page for Grok covers Grok on X. No page for a separate xAI account was found.
- At 320 pt with accessibility text a long machine name shrinks to one letter and an ellipsis. The count stays whole.
- `googleAiTransferPerProvider` is parsed and no screen uses it.
- The first paint of the header dot needs one connector read, repeated at most every 5 minutes per computer.

## Verification Proofs

On `63d9996f8b`, 2026-12-23, except where another commit is named.

- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0, 0 warnings.
- `swift test` without three tests: 6100 XCTests, 88 skipped, 1 failure. 871 Swift Testing tests passed.
  - The failure is `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway`. It also fails on the base `758655c980` on the
    same Mac.
  - The three left out hang: `testALinkInADecisionOpensItsThread`, `testALinkInAQuestionOpensItsThread` and
    `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn` in `Build26NewTaskListInboxTests`. That class also hangs
    on the base. Its other 31 tests pass.
- `xcodebuild build` of GOAT2Native, Debug, generic iOS Simulator, arm64, unsigned: BUILD SUCCEEDED.
- `node scripts/check-ratchets.ts` and `node scripts/check-native-mobile-ratchets.ts`: exit 0.
  `node scripts/check-discipline.ts 758655c980 HEAD`: 0 findings.
- Red first: 43 of 47 tests failed against stubs, 12 of 25 consent tests failed against the older single question, and
  4 regression tests failed with the review fixes taken out.
- `ConnectAppsSnapshotTests` on the shared iPhone Simulator: 144 headless pictures, Light and Dark, Korean and English,
  at 393, 375 and 320 pt, with large text. They are drawn from layers, so the glass behind the header is missing.
- Independent review: round 1 at `36c8ffc546` found 0 P0, 1 P1, 4 P2 and 6 P3. All were fixed. Round 2 at `9d7f42a856`
  found 0 P0, 0 P1 and 2 P2 and some P3, fixed afterwards. The commits after `9d7f42a856` had no further review.

NOT RUN: a real sign-in against a provider, a run paired to a host, a physical iPhone, VoiceOver, Korean typing in the
search field on a device, and the unmerged host side.
