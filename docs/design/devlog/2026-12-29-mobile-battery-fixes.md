# Mobile battery drain: the fixes and what they changed

Base `8d6554eaa5`. Phase 1 and the causes are in [2026-12-29-android-battery-measurements.md](./2026-12-29-android-battery-measurements.md).
Idle, streaming and background windows were measured at `b578c5ab4b`; several computers, unreachable computers and the Bots tab at `17425b31cb`.

## What changed

- **Spinners rest on covered screens.** `GoatSpinner` stops below RESUMED and keeps its place.
- **Adaptive ping on direct links of phones.** Every second while a turn on the screen or a request runs, else every 15 s with a 4.5 s wait.
  Both sides agree with a header at the upgrade, so an older app or an older node keeps the ping of every second. Relay and desktop links
  are as before. Returning to the app, a new network and sending on a silent link ask for an answer at once.
- **One pong per ping.** The manual one is gone. tungstenite answers.
- **Android closes background links after 30 s** when the push relay confirmed this phone's current token for that computer. Without that the link
  stays, with the 15 s ping, because its alerts have no other way. Uploads, open requests and answers from a notification hold it open.
- **The device list** is read again when something changes, so an open thread no longer keeps a second direct link busy.

## Before and after

Android 15 x86_64 emulator, minified release builds, windows of 180 s. "Before" is `8d6554eaa5`.

| State | CPU before | CPU after | Frames before | Frames after | Seconds with direct-link traffic, before | after |
|---|---|---|---|---|---|---|
| Finished thread open, another thread working | 46.3 % (one 60 s window) | 0.28 / 0.29 % | 1964 in 60 s | 0 / 0 | not captured | 58 / 58 |
| Live thread, streaming | 58.1 / 59.0 % | 15.5 / 15.4 % | 8598 / 8668 | 1816 / 1822 | 181 / 179, a second link all the time too | 180 / 180, the second link 6 to 10 s at a time |
| One growing reply | 60.9 / 58.8 % | 10.5 / 11.8 % | 9168 / 8592 | 1135 / 1121 | 181 / 180, the same | 180 / 180, the same |
| Threads list, idle | 0.11 / 0.11 % | 0.09 / 0.11 % | 0 / 0 | 0 / 0 | 179 / 178 | about 59 |
| Three computers paired, two connected, idle | 0.26 / 0.28 % | 0.17 / 0.21 % | 0 / 0 | 0 / 0 | 181 / 179 | about 65 |
| Home, battery "Unrestricted", no confirmed push | 0.07 / 0.06 % | 0.04 / 0.02 % | 0 | 0 | 178 / 178 | 24 / 19 |
| Home, battery "Unrestricted", confirmed push | the same as above | 0.07 / 0.01 % | 0 | 0 | 178 / 178 | 10, then 0 |
| Screen off, battery "Unrestricted", no confirmed push | 0.10 / 0.13 % | 0.08 / 0.02 % | 0 | 0 | 180 / 180 | 26 / 25 |

"About" marks a state where the capture of one of the two windows held too few pings to pick out the link.

Not better, and measured again on both builds under the same conditions:

| State | Before | After |
|---|---|---|
| "Working" spinner that is visible | 73.4 %, 10800 frames | 72.6 %, 10803 frames |
| Every computer unreachable, threads still marked "Working" | 29.1 / 29.3 %, 10809 / 10808 frames | 29.2 / 29.2 %, 10809 / 10808 frames |
| Bots tab, one computer unreachable | 1.86 %, 241 frames | 1.84 %, 240 frames |

A visible spinner still draws at the full rate, as approved. The Phase 1 windows of that state showed fewer frames (3909 to 7154) because the
machine was busy then.

## How long a dead link stays unnoticed

| Case | Node | Phone |
|---|---|---|
| Turn running on the screen | 3.1 to 4.1 s | 7.5 to 20 s (before: 20 s, in one series about 38 s) |
| At rest | 13.3 to 17.5 s, 19.5 s at most by design | 4.1 to 9.1 s |
| App comes back to a link that died meanwhile | not measured | 1.06 to 1.17 s until the new link is open (before: 1.16 to 1.17 s) |

Four returns on each build. On the older build the thread on screen was not confirmed in those four.
Every captured ping of the new build got exactly one pong (885 pings in the windows). Before, each got two.

## Decisions and dead ends

- "Reconnecting" seemed to stay on the screen after quick cuts. It did not: the accessibility reader of the test tool lagged behind a
  streaming screen. A screenshot of the same moment showed a normal title and newer text. Check such a state with a screenshot.
- `ThreadsKeyboardSelectionTest` fails now and then on both builds (3 of 12 before, 2 of 12 after).

- A frame of a running turn that arrives just after the person went to another thread now changes nothing. It had marked the link that was left
  as working (1 s pings). Writing "not visible" to its link is wrong too: the same link may carry the next thread's turn.
- A top-level constant in `SupervisorFallbackEngine.kt` broke every Android build without the Rust library, because the stand-in file has the
  same name. The local builds had the library and did not show it. Compile `:app:compilePreviewDebugKotlin` without the generated bindings
  before a hand-over.

## Follow-ups, all older than this change

1. **One unreachable computer costs data all the time.** It is dialled about every 8 s in front, and each try loads the whole thread list again from
   the computers that do answer: about 180 KB each time, 5 MB in 180 s, on both builds.
2. **A thread of an unreachable computer keeps its "Working" spinner** at the full frame rate for as long as the list is open.
3. Firebase push for Nightly and Beta. Until then those builds keep background links open.

## NOT RUN

- A physical phone, mAh, radio power, Android 14 or older, the battery managers of phone makers.
- Real Firebase delivery. A local relay and a stand-in token took its place: the host sent the alert to the relay while the link was closed,
  and the app connected again and showed the missed thread and its reply on return.
- Any iOS build, test or measurement of the shared Rust changes.
- Two direct links at once. The machine with several computers had one direct and one relay link.
- An independent review of the two fixes made after the merge of `goat2` (`ce07e1e590` and `070aeae79f`).
- Emulator runs and measurements after that merge. All numbers above are from before it.
