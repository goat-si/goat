# iOS Build 26: shell, accessibility and iPad

## Goal

Items AP-07, AP-12, D3-NEW-03, D3-NEW-06, TH-11, TH-12, DM-05 and PL-03 of the Build 26 audit, and I-08, I-19, I-25, I-27
and I-28 of the in-app link audit. Base: 2f3c2e15df.

## What changed

| Item | Before | Now |
|---|---|---|
| AP-07 | Three app targets shipped without the asset catalog | Dev, ProductionCutover and DevCutover include `Assets.xcassets` |
| AP-12 | No contrast or diff color choice | High contrast and Blue / Orange diffs in Appearance, laid over any theme |
| D3-NEW-03 | Two `Date >=` comparisons in owned files | `!(a < b)`, and a test helper that finds new ones |
| D3-NEW-06 | Refreshing Usage limits only read the cache again | It sends `refresh_providers` first and names the computers that failed |
| TH-11 | No Home Screen quick actions | New task and up to three recent threads |
| TH-12 | Few hardware keyboard shortcuts on iPad | Search, threads 1 to 9, Files, Terminal, Review and a command palette |
| DM-05 | No usage widget | A Subscription Usage widget and the App Group snapshot it reads |
| PL-03 | An iPad paired as "iPhone" | It pairs as "iPad" |
| I-08 | No page for one issue, and no shared way to open a web link | `GoatRoute.issueDetail` and `InAppWebLinkOpener` |
| I-19 | `goat-thread://` links worked only in a thread's feed | They open from every screen and sheet |
| I-25 | A decision push lost its thread and computer | It opens the thread, or Decisions when it names none |
| I-27 | `%2F` in a repository broke a pull request link | `group%2Fapp` stays one repository, and `..` is still refused |
| I-28 | `threads/<id>?machine=` opened the thread list | It opens the thread on that computer |

## Decisions

- `IssueDetail` is the one native route name that RN does not have. The route parity test lists it by name.
- The app layer registers `ForgeIssueDetailView` for `issueDetail`. The computer reads an issue through the project's folder, so
  without that folder the link opens in the browser.
- A web link prefers the project it came from, then one with the same repository on that computer, then one on the same forge.
- A `localhost` link is opened at the computer's private address. With only a relay or a public address, the app says which
  computer the server runs on.
- Rust `links/parser.rs` refuses every encoded slash. For a nested repository it checks a copy of the link with the slashes of
  that one segment replaced, so its other rules still apply.
- A screen can present a sheet the navigator does not know, as Pull Requests does for Issues. A page opened by a link would lie
  under it, so `GoatLocalSheets` closes such sheets first. A sheet that refuses to be dismissed stays, and a link tapped in it does
  not open. A notification, quick action or link from another app then opens under it, so it is not lost.
- One window takes a notification link or quick action. With several windows it may not be the window that received the action.
- A machine name in a thread link follows Web's rule, without separators or whitespace. In web links the computer, project,
  thread and bot are one segment each.
- A push of kind `needs_you` still opens Inbox, even when it carries a thread.
- The widget extension is built but not embedded in `GOAT2Native`, because its App ID, App Group and profiles do not exist yet.

## Left open

- No feature screen calls `goatOpenWebLink` yet. Those files belong to other lanes. Until they do, a web link tapped in them
  opens as before.
- `pullRequestLinksOpenInApp` is on by default and has no switch in Settings.
- Web and RN check that the computer supports pull requests before they open one in the app. iOS exposes no such capability to
  check. It matters once a screen calls `goatOpenWebLink`.
- In a subagent's transcript sheet, the "Thread unavailable" alert for an id that several computers have still belongs to the
  thread feed under it. That is in `ThreadFeedScrollView.swift`, another lane's file.
- The widget shows no data until the App Group exists.

## Verification

- Red first: 28 of the new tests failed on the base for the first eight items. For the link items, the tests of all five
  failed with the new behavior switched off.
- Strict build with 0 warnings. The full suite had only the two failures the base also has on this machine,
  `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway` and `Build24IntegrationTests.testTheThreadsTabShowsNoMadeUpFace`.
- `GOAT2Native` and `GOAT2NativeWidgets` build for the simulator in Debug. The ratchets pass.
- The command palette and the Appearance section were rendered in Light in English and Dark in Korean. The render showed the
  Red / Green sample in blue and orange while Blue / Orange was on, which is fixed and tested.
- NOT RUN: a build with the Rust core. The iOS Rust targets are not installed on this machine, so the branches behind
  `canImport(GoatClientCore)` were compared with the FFI source and not compiled.
- Independent review of 7d34d0fa77: FAIL with one P1, two P2 and six P3. The P1 was the Issues sheet above. All are fixed in
  e946fd23ee except the capability check under Left open.
- On e946fd23ee: strict build with 0 warnings and the full suite with only the two base failures.
  `Build24ConversationBranchingTests.testForkLoadsEarlierMessagesWhenThePageStartsAtThePrompt` failed once in an earlier full run
  and passed in eight runs alone and in the next full run. This branch does not change the code it tests.
- Second review, of e946fd23ee: PASS, with three P2 and one P3. Fixed in 6116ecccc4, which had no review of its own: links in a
  transcript sheet, links from outside with a sheet open, a notification link opening in every window, and a second tap while a
  sheet closes. With the fix switched off, three link tests failed.
- On 6116ecccc4: strict build with 0 warnings, 5,398 XCTest tests with 86 skipped and only the two base failures, 871 Swift
  Testing tests pass, both simulator builds pass, the ratchets pass and the discipline check has 0 findings.
- On the iPad simulator with demo data and a temporary test sheet: a thread link and a localhost link in that sheet close it and
  then show the thread and the alert. Command K opens the palette, Down moves the selection and Escape closes it.
  A settings link sent with `simctl openurl` closes the sheet and shows Appearance, two quick taps open one thread, and a sheet
  with dismissal disabled stays open.
- iOS called the scene delegate on each of three launches, which is where a launch's quick action arrives.
- NOT RUN: choosing a quick action from the Home Screen. Phone Use refused the long press there (`foreground_changed`).
- NOT RUN: two windows, and installing this build over an older one before choosing a quick action.
- NOT RUN: Korean input in the palette with a hardware keyboard, the widget on a Home Screen, and any physical device.
