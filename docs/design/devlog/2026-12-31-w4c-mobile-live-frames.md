# W4-C: the phones ask for a moving picture of a browser tab

## Goal

The full view of a browser tab on iOS and Android follows the screencast of the host (`2026-12-31-browser-live-screencast.md`) and shows WebP
as well as JPEG.

## Baseline & Audit Evidence

Base `ebfcb0ba2d`, read from the code.

- iOS asked for 960 pixels every 200 ms, Android for the default. Neither sent a `frameCap`, so no host would ever send them a screencast.
- Both phones already decode by the bytes of a picture and not by its MIME type. The image decoders of iOS 14 and of Android read WebP.
- Android started to decode anew with every picture and dropped the one it was working on. When pictures come faster than one is decoded,
  the view stands still.
- The Android card in a thread and the full view used one subscription name for the same tab.

## Decisions

- Only the full view of a browser tab sends `frameCap.maxFps` 60. The cards in a thread and the view of a desktop ask as before.
- Width and interval stay as they were. A host without the screencast answers with the same polled JPEG as today, also when a screencast
  stops.
- Android decodes one picture to its end and then takes the newest. iOS keeps one waiting picture for a fast stream, where it keeps eight
  for a slow one. A slow phone skips pictures and does not fall behind.
- On Android the full view has a subscription name of its own, so the card can neither slow it down nor end it.
- An Android view hears that a connection is gone only for the connection that carries its stream. For a computer behind a hub that is the hub.

## Review

GPT-6.3 Astra at `7c487d10be`, round 1: NO-GO for one finding. On Android the view went blank when any other machine disconnected, because its
listener did not say which connection it belongs to. The polled picture came back by itself. A screencast does not send a page at rest
again, so the view would have stayed blank. Fixed, with a case of two machines that fails without the fix.

Also fixed: a picture of the tab before could show for a moment after a change of tabs, from a decode or a frame still on its way.

Round 2 at `081622924c`: NO-GO for one finding. When a machine came back, the view subscribed again and the replay of the core repeated that
subscription under a second id. Closing the view ended one of the two. The race is on `goat2` too, with a slow stream. The replay leaves
this topic out now, because no listener knows the id it would give. The case of two machines goes on with a reconnect, and fails without
the fix with one stream still running.

Round 3 at `db1b94e416`: GO, with the takeover below named as open.

The design audit of #8124 asked for that one before landing. When a second socket takes the place of the first without a break, the machine
never shows as away. The host ends the stream with the older socket, and the view kept its last picture. `goat2` sent the request again,
but under an id that no listener knew, so the picture stood still there too. A takeover now tells the live pictures of that connection that
they are cut off, and the view asks for its stream again. The picture is gone for a moment, and control has to be taken again.

Round 4 at `2ed041812d`: NO-GO for two findings in the first form of that fix. A tab picked at the same moment could start a second request
beside the first, and one of the two streams then ran on after the view had closed. And a machine that lost its socket while the next was on
its way could be back before the view saw it away, so nothing asked again. Both changed by structure:

- One worker per view asks for streams, one at a time, and reads the wanted tab anew each time.
- A view without a stream looks again every second, so it depends on no single event.
- Every opened view names its streams for itself. The end of an old view cannot end the stream of a new one.
- A socket that goes between the request and its listener is noticed when the listener registers.

The tests have a socket that is replaced unseen, and a takeover between the request and its listener. Both fail on `2ed041812d`, and the
second also fails with only the check at the registration taken out. A tab picked during a request is covered too, but that case passes on
`2ed041812d`: the overlap needs two threads, and the test has one.

Round 5 at `4c1725d40a`: GO. It named as minor that a picture which was still being read when its stream ended could come back after it. The
design audit made that blocking, and rightly: it is the same stale picture that looks live. Every stream has a number now. A picture is read
outside the lock, and whether its stream is still the current one is checked under the same lock that ends a stream. The test plays late
events of the old stream before the next one has its first picture and after. On `4c1725d40a` the old picture shows again.

Round 6 at `2228c985e0`: NO-GO for one finding. A picture passed the check of its tab, the person picked another tab, and then the picture was
shown under the new one. The view model now checks the tab in the same step that publishes the picture. The test picks a tab at that point,
and fails on `2228c985e0`. Fixed with it, from the minor findings: a picture of an ended stream that is still being decoded no longer shows in
the next stream, a view whose machine is away always says so, and one that has closed no longer changes the state of the next. These three have
no test of their own.

Round 7 at `251e8e0d30`: NO-GO for one finding that is older than this change. A browser opened without a tab shows the newest page, and a
relayed machine sends the phone no list of tabs. "Take control" asked for the page that the last control state named, which can be another one,
so a tap could land on a page that is not on screen. Taking control now asks for the page on screen. The test takes control twice with a
connection lost in between, and fails on `251e8e0d30`. Fixed with it, without a test of their own: a list of tabs that arrives while a tab is picked no longer brings
the old selection back, a picture from before an emergency stop cannot undo it, and a quick pick of two tabs is always noticed.

Round 8 at `d0e199d372`: NO-GO for one finding in that fix. It also made the view stay with the page it got. That starts another stream, and the
host ends control with the stream it was taken on, so the first tap would have been refused. The view keeps its stream again.

Round 9 at `1e6b9dda87`: NO-GO for one finding. The last picture stays on screen while the app is in the background. In a browser without a selected
tab another page can be the newest one by then, and taking control before the first new picture gave that page under the old picture. Such a
view drops its picture when its stream starts again. The test fails on `1e6b9dda87`. The worker also watches the selected tab itself now, so
no quick change of tabs is missed.

Round 10 at `9de87c3c29`: NO-GO for two findings of the same kind, both in a browser without a selected tab. Text typed for one page could be sent
to the next before its first picture. Such a view takes no input now until it has a picture. And the numbers of its streams started anew each
time it opened, so an older picture could stand for a new one that was still being decoded. They differ now. Both tests fail on `9de87c3c29`.

Rounds 11 and 12 at `7fb95c8fcb`: NO-GO for one finding. Asking for the newest page at every take was wrong while the stream goes on. When a page
opened just then, the first tap went to it and not to the one on screen, which `goat2` gets right. I first argued that `goat2` ends worse
in that case, and the reviewer showed that the one wrong tap is new. "Take control" is as on `goat2` again. The view forgets the page it
knew when its stream starts again, and only then asks for the newest. One test covers both. It fails with the rule of `7fb95c8fcb` and with
that of `goat2`.

Round 13 at `75b093412d`: NO-GO for one finding, which the coordinator accepted as a known limit. See the last of the open gaps.

## Verification Proofs

Linux x86_64.

- Android, preview debug, with the Rust library: `testPreviewDebugRustListUnitTest` 712 passed.
- Without it: `testPreviewDebugUnitTest` 4,582 run, 22 skipped, 0 failed, and `testPreviewDebugComposeUnitTest` 547 passed.
- A WebP picture shows in the full view, light and dark, rendered headless. The test for it is not committed.
- `check-discipline`, `check-ratchets` and `check-native-mobile-ratchets`: passed.

NOT RUN: iOS build and tests, because this machine has no Swift.
NOT RUN: a test that sends pictures faster than a phone decodes them. That the Android view stood still then is read from the code.
NOT RUN: a test of the change of tabs while a picture is on its way.
NOT RUN: the rate on a phone. The host part that lets a viewer follow the screencast is not in `goat2` yet.

## Open Gaps

- A moving page can take up to 6 MB a second, the limit of the host. The phones ask for the same rate on mobile data.
- Android makes a new bitmap for every picture.
- A picture that arrives after the request and before its listener is dropped. A page at rest would then stay blank until its tab or
  connection changes. The two steps follow each other at once and the picture has to come from the machine, so this is read from the code
  only. It is so on `goat2` too.
- In a browser opened without a tab, a page that opens while the person has control becomes the picture, and taps still go to the page they
  took. It is so on `goat2`, on Android and on iOS. The phones cannot change the stream without losing control, so the host has to keep such
  a stream on the page that its viewer controls.
- After its stream started again, a browser without a selected tab does not know the page of its first picture. When another page opens between
  "Take control" and the answer of the host, a tap can go to that page before its picture is there. The first take has the same race on
  `goat2`, but a take after a reconnect did not. Remembering the page is worse: a page that opened while the connection was away would be on
  screen, and taps would go on to the old one. The host has to name the page in each picture. That also closes the gap above.
