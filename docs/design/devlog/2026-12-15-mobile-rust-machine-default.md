# Machine WebSockets use Rust on linked mobile builds

## Boundary

At `b64506f7a36` the mobile app used Go unless the user enabled a temporary About switch. `apps/mobile/src/connection/penSocket.ts` already supported both implementations. GOAT 1 `bd37d35b333` shared a connection registry in `apps/mobile/src/connection/pen-transport.ts` lines 36–66. No GOAT 1 source was copied. There is no wire change.

The machine socket opens through the Rust bridge by default when the app can record crash recovery. The path for a pairing invitation stays on Go. The app still needs Go for HTTP, LAN discovery, account rooms and other device services. A failed Rust request is never repeated on another transport. Negotiation still advertises only codecs the selected bridge supports.

1. Launch resolves the existing versioned record. A missing setting and ordinary legacy Go or Rust values select Rust. A prior automatic rollback, an unknown record, missing durable storage or an unlinked module keeps the safe path.
2. The first foreground machine open records pending activation. Two consecutive unconfirmed activations select Go. Idle launches and background suspension alone do not spend a crash attempt.
3. Once a background Rust open is submitted, failure to persist on promotion cannot start a second backend. New foreground opens require a successful guard write. A late module lookup failure cannot erase the adapter responsible for active sockets and invalidation.
4. The temporary setting, restart notice, change listeners and obsolete catalog entries are removed. The Dev builds report a fixed message after the Rust open event, with no peer identifiers or payloads.

## Verification record

- At the starting revision, 20 tests in four files passed. At `a4411a1bc4d`, the new launch, dispatch and About checks exposed 15 failures. After implementation, 35 tests in four files passed. A delayed resolution failure independently reproduced a lost adapter reference before the fix.
- The extended roaming fixture selects the actual TypeScript adapter, with doubles at the native and remote endpoints. A short change keeps the session. Two silent swaps resume without repeating a command after a lost acknowledgement. An unlisted replacement blocks and cleans up. The Go cases still run. The combined four-file run passed 44 tests at the source recorded in `2519c2e9b44`.
- The mobile connection, Settings, catalog, startup, freeze and Hermes selection passed 615 tests before the added roaming cases. The code review found no high-severity regression in this slice and identified a transient failure to persist the healthy state.
- Authenticated address handoff across restarts requires the separate hint-sharing change before this default ships. The existing Go persistence policy, identity checks, forget operations and relay filtering must hold on the new path.

NOT RUN: physical cellular handoff and energy measurements. Component or host-double timings do not measure those outcomes.

A transient write failure during the foreground health check could misclassify the next launch as a crash. The regression expected a single outstanding retry and found zero on the initial fix. The new check permits one retry only and cancels it on transition to background. The five affected suites passed 54 tests. The roaming fixture depends only on the public socket interface.

## Integrated launch checks

On `fa07c79ad83` the iOS Dev Release Hermes build linked the shared direct-address store. A cold launch against an isolated paired Replay host logged the Rust machine open, followed in the same process by three live native profiles. The selected main conversation displayed the seeded messages and composer. The one simulator observation was 3,300 ms from process start to populated roster and 21 ms from props to that frame. It is not a comparative benchmark. The earlier missing-roster incident has no confirmed device root cause.

The integration review identified a second transient write case. When storage refused a healthy marker while the app went inactive, the timer was already cancelled. The test expected two writes across suspension and resume and observed one. The foreground hook now clears the outstanding marker when the health window has no running timer, without scheduling any background work. The six connection suites passed 93 tests, including the resumed write and the two-crash recovery guard. Mobile type checking and scoped lint passed.

## Cross-platform verification

The startup worker landed in #6082 at `71cc3f75006` and overlapping preference loads in #6089 at `d7e49226d35`. Hub reads now wait for the applied response (#6083, `09aa59ea84a`) and can replace a stalled subscription after an empty resume (#6086, `593287649ee`). The encrypted display cache (#6084, `1a2c5cf6f59`) and native roster (#6085, `6c080778d88`) precede native conversation entry (#6093, `ba2033b7e49`). Direct-address sharing landed in #6091 at `7e055265714`.

On the #6093 head `24fc74565286`, 10,933 mobile tests passed. The paired iOS Release Hermes build opened the seeded main chat. An unsent draft entered in Atlas stayed out of Scout, then Restore draft brought the original text back in Atlas. The test cleared the draft without sending. The Android event tests exercised pending layout, five text appends and a structural unread divider. A separate Android control pause prevented emulator interaction.

The combined candidate `c8e55f1342e` opened a Rust machine socket and displayed three live profiles in the same iOS simulator process. Returning from background preserved one copy each of the seeded message sections and composer. The targeted run passed 2,683 tests with the opt-in fleet measurement skipped. The Go bridge race test, mobile, relay, path race and conformance suites, mobile and client-runtime type checks and 25 catalog, Hermes and parity tests passed. The Android cold path now initializes the shared address cache on the first dial worker if it beats the Go module. See the Android checks in [the route-store record](2026-12-15-mobile-rust-direct-hints.md).

NOT RUN: physical network switching, sustained power use, or comparative OpenBot latency. The simulator observations establish functional behavior only.
