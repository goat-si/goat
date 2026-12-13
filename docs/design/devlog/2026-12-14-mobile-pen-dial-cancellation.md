# Mobile Pen connection attempts that outlive their caller

## Evidence and scope

Base `9c0b9e1923acd0bf553821e501e085d21205bff7`. Read-only observations on 2026-12-14.

- The local Pen daemon log spanning Dec 2–14 contained four oldest-session replacements for a listed phone (Dec 8 twice, Dec 10 and Dec 12). The nearest logged uplink reconnect to any of them was 1,771 seconds away. Of 103 uplink reconnect entries, one fell on Dec 13. The logged retry delays ranged from 251 to 780 ms. None of these observations identifies the reason the phone opened another session.
- A local host status sample at 18:57:55 UTC on Dec 13 showed seven relayed member links and zero direct links, with 13,275,858 bytes in and 88,202 out. After 537 seconds the same link counts showed another 1,747,134 bytes in and 11,722 out. These are aggregate mesh counters. The host log did not contain per-phone frame sizes, handshake timings or network transitions. Inferring a phone bandwidth problem or a heartbeat change from these counters would be unsound.
- `pen/internal/daemon/phoneslots.go:14,65-82` allows four ordinary slots per key. A fifth may finish a roaming handshake. Confirmation then lets `pen/internal/daemon/accept.go:171-187` and `clients.go:343-366` close the oldest registered session. Keeping that behavior for intentional roaming is essential.

## Decision

Prioritize the lifetime of a losing connection attempt. A replacement can lose after it has started dialing
(`packages/client-runtime/src/connection/connectedLease.ts:253-275`). The client cancels the open
(`apps/mobile/src/connection/penSocket.ts:452-462`). Both native modules forward cancellation to the Go
operation. At baseline `apps/mobile/modules/goat-pen/go/socket.go:281-291` attaches the stream only after
dialing. The HTTP media proxy at `media_proxy.go:99-117` also waits for a late stream to close it.
The path race has a 15 s dial budget and the handshake has a separate 10 s limit. Neither limit measures
actual latency. A canceled dial could still confirm and displace another stream.

In the baseline simulation (`go test -count=1 -v ./mobile -run '^TestLatencyBudgetsUnderEachNetworkProfile$'`
from `pen/`), cold/maximum warm request times in ms were 33/8 on LAN, 220/58 on good 5G,
692/401 on lossy 4G and 510/112 on relay-only CGNAT. The simulated blackhole handoff redial
took 65 ms. All five profiles met budget. These are loopback scenarios, not measurements from a phone.
They give no reason to shorten the 45 s mobile ping cadence (`apps/mobile/src/connection/runtime.ts:97`)
or change the network-change debounce (`platform.ts:321-325`).

The WS route at `crates/goat2-host-ws/src/ws/phone.rs:526` and mobile frame negotiation run downstream.
Switching codecs or QUIC settings there cannot release a pending Pen dial. Keep HTTP pool sharing,
the app's network change handling and the wire protocol intact. #5960 (`3bdbdb1a573`) changed the
resume race and stale tunnel handling, #5964 (`9767bbe78fc`) coordinated React listeners, and
#5958 (`c9d584c3306`) and #5961 (`c39c82a0b8f`) covered native catch-up and Android quiescence.

GOAT 1 `bd37d35b333b`, `packages/client-runtime/src/connection/connectedLease.ts:195`, interrupts
replacement work. Paseo `b7a308ca005f` ties handshake cleanup to channel close. MonoCode `09d04436`, `crates/mobile-link/src/transport.rs:258-295`, cancels outstanding attempts on winner selection. The useful distinction
from t3code `d03a5a3d120f` is that ignoring a stale result alone still leaves work on the network.

The first design review caught a race after the handshake response arrived. Check the caller's
cancellation immediately before confirmation and abort the pending winner if canceled. A confirmation
already in progress cannot be recalled. Test the boundary against four working sessions and the
daemon's slot counts, alongside a stalled peer that never answers.

## Baseline reproduction

At the base, `go test -overlay` ran the two regression files before any production edit.

- `TestCancelReleasesPendingPenHandshake` held the peer after the first binary frame and timed from caller cancellation. WebSocket and HTTP media both returned to the caller while the peer waited 10.001 s and 10.002 s respectively (2 s maximum in the test).
- `TestCanceledWinnerLeavesFourPhoneSessionsAlive` canceled immediately after verification of the response. The daemon reported five confirmations and closed the oldest working stream with 4409. This reproduces the same replacement event category as the local log in a controlled fixture.

## Implementation and local checks

Regression commit `3b62a462de05e87ba257d693500b8a68ad82ff66`, fix `1f23c0f0b9569f0a650d0ae0d42397ee56ee9900`.
Both design reviewers passed the revised plan. The bridge now cancels setup independently of the
stream it hands to the caller. The shared tunnel and pooled HTTP dial keep their existing owners.
Pairing stays on its separate invitation path. At `pen/internal/pathrace/pathrace.go:465,479` the
caller's cancellation aborts an unconfirmed winner or releases a late success before recording it.

- The same loopback run closed the socket and media peers in 74 and 60 microseconds, respectively. This is a single local sample. All four established sessions echoed after the canceled fifth attempt. Targeted tests passed with Go's race detector. The full Go bridge suite passed normally and with `-race`. Go formatting and vet passed in both modules.
- `go test -count=1 ./mobile ./internal/pathrace ./internal/relay` passed in `pen/`. The full `go test -count=1 -p 4 -parallel 4 ./...` had one failure, `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` at `pen/internal/daemon/servicedial_test.go:393`. The writer missed the 4 MiB threshold in 10 seconds. The isolated test failed both on the fix and with both production files in the Pen module restored from the base through a Go overlay. No threshold or test was changed.
- Both Go packages cross-built for iOS and Android arm64. `go tool gobind -lang=go,java,objc` retained existing Java and Objective-C signatures. The new attempt keeps its context private.
- Focused Rust tests passed for mobile transport (19), host WS phone (43) and the Rust mobile bridge (6). Client runtime resume, upgrade and session tests passed (49), as did the client suite (2,431). The mobile suite passed 10,150 with one opt-in fleet measurement skipped. A separate run with the measurement enabled passed all four tests in that file.
- `cargo fmt --check`, `cargo clippy --all-targets -j 4 -- -D warnings`, layer manifests, discipline and oxlint passed. No Rust files changed.
- NOT RUN: Release Hermes, physical handoff or live traffic replay. The Go bridge is exempt under `.github/scripts/pr-evidence.cjs:23-29`. No device or live host state was changed.

## Confirmation boundary review

At `7fdb286003e` the media waiter's deferred close could still arrive after the dial had won.
With that waiter held back, canceling the request after message 2 reproduced five confirmations
and 4409. `40b6b3e802d8c56eece56cd2856af1c754033b94` reads the original request's cancellation
through a bindable boolean callback at `pen/internal/pathrace/pathrace.go:483,497`. The test now
exercises both the socket's explicit close and the media owner's cancellation through the
exported attempt. Both passed under the race detector with four confirmations and four live echoes.
The concurrent peer-close check measured 141 and 147 microseconds with the race detector on.
The mobile, pathrace and relay suites, daemon roaming tests, bridge suite, vet, both arm64
cross-builds and binding comparison passed again. The 52 ratchets passed.
