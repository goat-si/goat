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

## Proofs

See the final note below.
