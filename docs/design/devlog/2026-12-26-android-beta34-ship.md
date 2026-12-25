# Android Beta .34: a reconnect without a gap, and what the Rust supervisor changed about it

Branch `pr/android-native-beta34`, based on `goat2` at daf46af20b.

## What it joins

| Part | Where |
|---|---|
| Link rules in Rust (#7383), on `goat2` already | [entry](./2026-12-25-mobile-fast-reconnect-core.md) |
| A second socket beside a doubtful one, "slow" only for a slow connection | [entry](./2026-12-25-android-b34-reconnect.md) |
| Download link, "computer" and "main computer", the relay's pause after 4430 | [entry](./2026-12-25-android-pre-launch-words-and-relay-cap.md) |
| The first hello of a computer (#7385, 94128c1feb) | merged into this branch |

`DirectSupervisorUniFfi.create` now attaches the link rules. With bindings from `goat2`, `DirectLinkHealthUniFfi.IS_DIRECT_COMPILED` is true.

## Found while joining

Neither lane could run its code against the real Rust supervisor with link rules. Each of these has a test in
`Beta34JoinedLinkTest` that failed before its fix, except the last one, which was found by reading.

- **No phone for five minutes.** The app closes a socket at times without a word to the supervisor. The next dial then looked like one beside a
  working socket. When it failed, Rust rested its route for 300 s, and the phone has one route to a computer. The retry timer ran without a
  pause meanwhile. Now the supervisor forgets such a socket before the next dial, and a refused dial waits a second.
- **The same five minutes after a good network change,** found in review: once the open socket answered, Rust gave the second dial up. When the
  open one ended later, the adapter had no id for it and reported a made-up dial beside it as failed. It names the open one now.
- **A second dial the supervisor no longer waits for,** found in review: when it opened, it could block the route of another computer for five
  minutes, or be closed by the check of the older socket. The app compares the id of its dial with the one the supervisor waits for now.
- **The pause after 4430 could end early.** For a second socket, a tap on Reconnect removed the host in Rust and the pause with it. For one
  the app dialled by itself, Rust never heard of the 4430. The adapter keeps that pause itself now.
- **A path change during a check asked nothing new.** `ProbeSocket` came again and was dropped. Each one sends a new `client_ping` now.
- **Reconnect made the supervisor forget a socket that is still open,** so nothing watched it any more.
- **The check of an older socket could close the new one** when the app dialled that by itself.
- **A dial command for a socket that is open already** could start a third one.

## Decisions

- In `attachCurrent` the order of #7385 stays: `startConnection` and `botRoster.connect`, then `attachedSockets`, then `pendingSockets.remove`.
  When a socket ends on the way, the one it was to replace is closed too, as in #7385. The watchdog is armed there, so the phone dials again.
- The Rust supervisor shows only its own questions as a check. Two tests of the stand-in say so now.
- `client_pong` takes the urgent lane: only the frame types listed as bulk wait. Android reports no round trip times to the supervisor.

## Proofs

Counts, the review and the release are in the pull request and in the notes of `goat2-native-android-v0.1.0-beta.20261226.34`.

NOT RUN: a phone or emulator, a real relay, a real 5G connection that dies, a push to a phone, `ci:mobile` (the coordinator asked for no
`ci:*` label), a check of the new words by native speakers.
