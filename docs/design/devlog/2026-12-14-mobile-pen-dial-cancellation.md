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
