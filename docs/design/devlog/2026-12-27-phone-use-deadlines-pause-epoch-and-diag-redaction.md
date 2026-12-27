# Phone Use: bounded screen passes, pause epoch, disconnect causes and private exports

## Goal
An app that hangs never hangs GOAT Bridge. An input given before a pause never runs after the resume. A phone that is away says why.
A problem report names no device, network, chat or person.

## Baseline & Audit Evidence
Baseline `33da927b80` (2026-12-27). Read from the code:

- `DeviceControlAccessibilityService.readScreen` and `ScreenTreeExtractor.collect` asked other apps for windows and elements without
  a limit of time. Only the number of visited elements was bounded.
- The bridge protocol had no hold, so a long press could not turn into a drag.
- The host's bridge fence counted pauses, but a waiting frame was compared with the control lease only
  (`android_bridge_client.rs`, `Fence::check`). A pause and a resume in between let it out.
- `CommandEngine` took the lease that was live when a step ran for a command that named none, so the rest of a batch went on after a
  pause, a resume and a new claim.
- A companion phone that left gave `control_locked` or `foreground_app_unknown`, because its lease ends with the connection.
- `problem_report.rs` replaced secrets, paths, emails and URL parameters. Device ids, IP and MAC addresses and chat ids went out as
  they were, and a query after a bracketed IPv6 host was kept.

## Decisions
- A pass runs on a thread of its own and is left behind at its deadline, because a call into another app cannot be interrupted. It
  answers `deadline_exceeded` and never a part of the screen, since a part cannot be checked for codes and password fields.
- `deadline_exceeded` of the phone becomes `ax_timeout` for an agent. The host's own `deadline_exceeded` speaks about the time left in a
  screen cell.
- The pause epoch is the existing count of stops plus pauses that nobody explains. The second count is kept apart, because the
  automatic resume of an emulator must only yield to a pause somebody made.
- A command is stamped when it comes in, before it waits for the device. The check sits where every acting sidecar call gets its
  parameters. The refusal keeps the code `stale_control_epoch`, whose advice (claim again) is right, with `stale_pause_epoch` in the detail.
- The new check never holds back `TouchEnd`, `TouchCancel` or `phone.releaseHid`. The control lease still does for the first two, as
  before: the pause itself lifts the finger, and a late `TouchEnd` could finish a tap that the person stopped.
- A pause and an emergency stop owe the release of the finger, noted under the same lock as the pause. Input waits for a release that is
  still running and makes up for one that failed. `phone.releaseHid` needs no lease and works while paused and after the resume.
- The releases of one phone run one at a time. Each one (pause, emergency stop, `releaseHid`, control given back, auth handoff) notes a
  debt under the lock that ends the lease, and input waits until none is left. A release covers the debts noted before it started.
  An emergency stop waits 80 ms for its report, but the release goes on and holds input back until it ends.
- A frame can also wait on its way to a companion phone or in the phone's queue. So the phone tells its own pause epoch, each input
  names the one it was admitted under, and the phone refuses an older one. A review found this path.
  A phone that tells none is not connected. The app has no release yet, so none is in use.
- `health` answers although the screen cannot be read, with `screenError`. A failed health would end the connection.
- Disconnect causes are a closed list with fixed texts, so no words of the phone reach an agent or a log. The first cause counts.
- Exports use numbered markers (`[DEVICE_1]`) and one numbering per report. The local log keeps the real values, because the person
  needs them there. The scanner lives in `goat2-secret-redaction`, so the host and the mobile bundle share it.
- A name in a field called an id (`userId: alice`) is replaced in the whole report, except words such as `general` or `admin`.
- The offline report of the web client has TypeScript versions of the identifier scanner and of the link, email and home folder rules.
  Shared cases hold both sides to the same answers, and both answered 60,000 generated texts with the same identifiers.
- A link ends at a space or quote. It used to end at the first comma or bracket, so `?token=x&state=y` kept `&state=y` on the host too.
- Loopback addresses stay. Commit ids, versions and the ids of this app stay.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/phone-use-deadlines-pause-epoch-and-diag-redaction` | Stage-2 S2-3 | bridge app, phone engine, device host, exports | see the pull request |

## Verification Proofs
Results for the exact head are in the pull request.

## Open Gaps
1. A companion app older than this ignores `holdMs` and moves at once. Next step: none until the first release of the app.
2. A lowercase UUID is replaced only next to a word such as device or simulator, because the ids of this app look the same.
3. The secret rules of the client and the host differ. The host also finds payment card numbers, for example.
4. NOT RUN: a physical phone. The two-part drag relies on how Android continues a stroke.
