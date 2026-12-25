# iOS Build 34: reconnect and the words "slow connection"

## Goal

A phone that changes networks or comes back to the app keeps its threads on screen while the connection is made again, and says
"slow connection" only when the connection is slow.

## Baseline & Audit Evidence

Baseline `dbb943458b` (`origin/pr/ios-native-build33`, 2026-12-25), read from code:

- `LiveGoatCoreClient+Reconnect.swift:730`: every path signature change cancelled the dials on their way.
- `LiveMobileSocketGovernor.swift:352`: a second dial to a machine evicted its open socket, and `:745` cleared its threads.
- No code knew the relay's close code 4430, so a wake, a path change or a pull dialed again at once.
- `ThreadOpenPresentation.swift:119`: a silent refresh that took 4 seconds counted as slow, and `:235` called messages that the
  machine had confirmed "saved".
- A probe ended on any of six frame types, also on frames that were on their way when the connection died.

## Decisions

- `LiveLinkMonitor` holds the phone's copy of the supervisor's link health rules. The Rust core decides as soon as it has them.
- `UniFFINativeClientBridge+LinkHealth.swift` gives each new core call a disfavored stand-in. The first build against a core with
  the call uses the core's own, without a flag. SwiftPM caches the manifest, so a condition in `Package.swift` could stay stale.
- Every dial goes through `connectMachineSocket` (`LiveGoatCoreClient+Dial.swift`), so the relay's minute is checked there once.
- A dial beside an open socket is a replacement. The old socket goes when the new one is connected. If the old one answers its
  probe first, the replacement is given up, except when it was dialed for a direct route.
- An upload gets no second socket beside it. A silent probe waits up to 30 seconds while bytes move.
- What waited on the replaced socket fails to its caller. Nothing is sent again on its own.
- The governor's queued closes and dials are not run on the phone; only its requests for a sign of life are. This client closes and
  dials by itself, and running both would close sockets twice.
- The screen says "slow" when the link does and a person has waited 4 seconds. A dead socket under a silent refresh is still
  looked for after 4 seconds.

- `stopped` is said only when nobody wants the machine any more, or when it no longer lists this phone (4401), because the core then
  forgets the whole machine. A dial that is given up beside or before another one is `closed`.
- Every request of the governor and every path change sends a new ping, also while an older one is open. Only a pong with the number of
  the newest ping, or a later one, ends the probe.
- `client-ping/1` is offered by the core when a managed socket opens. The phone asks for the grant at each probe and offers nothing.
- The core blocks dials only for 4430. A person who asks again gets past 4401 and never past the relay's minute.

## What the core does with it

Read from `925de8e415` (`RECON-A1`, merged to `goat2` as `f79941054c`):

- iOS never calls `request_connect`, so the supervisor counts its machines as observed. Their health comes from
  `report_link_observation` alone.
- For an observed machine the supervisor emits no `ProbeSocket`, `DialSocket` or `CloseSocket`. The probes and the second socket on iOS
  are therefore this client's own, and `setParallelReplacementEnabled(true)` has no effect there until iOS dials through the supervisor.

## Proofs

Run on a Mac with only the Command Line Tools. The core and the XCTest files were built for macOS with `swiftc`, a small stand-in for
XCTest, and empty bodies for the views that this compiler cannot check. This is not `swift test`.

- 33 of 33 tests in `Build34LinkHealthTests` and `Build34ReconnectTests` pass. On the baseline, 7 of 8 behavior tests failed.
- 875 of 907 test files: 6,424 of 6,837 tests pass, against 6,333 of 6,801 on the baseline. No test that passed on the baseline fails.
  The others need the app bundle, the string catalog, the Rust core or iOS, or are flaky on both sides. After this run only the
  4430 rule for a person who asks again changed; the 238 connection tests were run again, and 2 fail that need the string catalog.
- The files that call the core type-check against the generated bindings of this branch, and against the same bindings with the calls
  of `925de8e415` added by hand. The compiler's output shows that all calls go to the stand-ins in the first case and none in the second.
- `node scripts/check-native-mobile-ratchets.ts --ios` and `node scripts/check-discipline.ts origin/pr/ios-native-build33` pass.

NOT RUN: `swift build`, `swift test`, `xcodebuild` and the simulator (no Xcode on this machine).
NOT RUN: the app with the Rust core of `925de8e415` linked, and a real change of networks on a phone.

## Fixes after the review of `cbf998ff37`

- `client_pong` takes the urgent queue. It waited behind replays of cards, and that wait counted as round trip time.
- An answer measures the link only if no sync and no upload ran since its question and the question was not extended. Otherwise it only
  ends the probe. The core gets no `answered` then, because it would measure the time itself. It takes the probe for open until the next
  measured answer, and never calls that slow. A link whose answers always outlast the probe's time is therefore never measured, and
  never called slow for its round trip.
- When a replacement connects while it is given up, Rust already dropped the old socket. Both are closed and the machine is dialed again.
- The rows for "could not update" and "offline", and what VoiceOver says for the first, no longer call confirmed messages saved.
- The stand-ins throw only where the core's calls do. `try` before the three others was a warning.
- A socket that closes also ends its syncs in the core. A 4401 on the old socket gives up the one dialed beside it. A new address during
  the relay's minute keeps the open socket, and the next dial uses the address.

Proofs, on the same kind of build as above:

- Every fix has a test that fails on `cbf998ff37` and passes now, except the warnings, which the type check below covers. 40 of 40
  Build 34 tests pass, also in 10 more runs.
- 883 of 907 test files: 6,475 of 6,828 tests pass, against 6,408 of 6,813 with the sources of `cbf998ff37`. Two tests failed only on
  the new side in that run. Repeated, one fails about as often on both sides and the other passes 150 of 150 times on both.
- The Rust core of `goat2` at `daf46af20b` was built and its Swift bindings were generated. With warnings as errors, the adapter of
  `cbf998ff37` fails on exactly the three calls, and the fixed one and the other changed files pass. All 14 calls go to the core. The same
  files pass against these bindings without the 14 calls.

NOT RUN: `swift build`, `swift test`, `xcodebuild`, the simulator, the app with that core linked, and a real change of networks.

## The hello of a replacement (after `b2e2957d3e`)

An audit suspected that the close of the old socket takes the new one's `phone_hello` with it. It did, and a second defect was next to it:

- The cleanup after a close went by machine. It runs on another thread than the frames, and after the old socket left the client's
  tables, so the new socket could have said hello by then. The capabilities, scopes and preview state it had brought were gone until its
  next hello, its first cards request asked as for an old host, and requests that waited on it failed.
- A hello that arrived before the "connected" of its socket kept the subscription id of the old socket's cards. The cards of the new
  socket were then dropped as those of a list that nobody asked for, and the phone unsubscribed from them. This needed no race.

`LiveConnectionOwners` notes which socket the state of a machine belongs to. A socket claims it before anything of its hello is stored,
and waits for a cleanup that is running. The end of a socket cleans up only what is still its own. A hello on another socket forgets the
list of the old one. Previews compare the socket themselves, and a closed socket fails only the requests that waited on it. A 4401 still
clears everything.

Proofs, on the same kind of build as above:

- `Build34ReplacementHelloTests`: three tests fail on `b2e2957d3e` in each of 3 runs and pass now. The others hold the limits of the
  change. 46 of 46 Build 34 tests pass, 5 times in a row.
- 884 of 908 test files: 6,486 of 6,834 tests pass, against 6,426 of 6,820 with the sources of `b2e2957d3e`. No test fails only on the
  new side.
- The changed files compile without a warning against the bindings of the Rust core of `goat2` at `daf46af20b`.

The audit named a delay of about 10 seconds. The tests show the lost state and the wrong request. They do not measure that time.

NOT RUN: `swift build`, `swift test`, `xcodebuild`, the simulator, and a real change of networks.
