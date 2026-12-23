# Android native: come back after a host reboot or a GOAT update

## Goal
When a paired computer restarts, updates GOAT or loses its network, the Android app reconnects by itself, and a pull to
refresh always redials. No state may need the app to be killed. Lane AND-B22-A9.

## Baseline & Audit Evidence
Baseline `4cb2409956` (`pr/android-native-beta21`), 2026-12-22. Reported by the owner on a real phone: after a host reboot
or update the app does not reconnect, and pulling does nothing until the app is force-killed. Findings below come from
reading the code; each one has a test that failed on the baseline.

1. **A GOAT update looked like a removed phone.** When GOAT quits, Pen ends live phone sessions with a plain 4401 and
   answers new dials with 4401 `unregistered` until GOAT is back (`pen/internal/session/session.go`,
   `pen/internal/daemon/clients.go`). `handleTerminalSocketClose` read a 4401 without a reason as revoked and stopped
   dialing. The mark lived in memory, so only a restart of the app cleared it.
2. **Two more latches on the same code.** `LiveHostRpcSessionCoordinator` and the native client's RPC layer
   (`crates/goat2-client-core/src/rpc/ingress.rs`) marked the host revoked on any 4401. The next socket then subscribed to
   nothing or was refused.
3. **Pull to refresh never dialed.** It subscribed again over whatever socket was attached, dead or not, and gave up when
   none was. Each pull also left the older subscriptions open on the host.
4. **A failed "Reconnect" beside a dead socket ended all retries.** The dead socket stayed attached and the keepalive no
   longer watched it.
5. **A paired computer that another hub still listed as online was not redialed**, because "connected" included relayed.
6. **Dropping the last connected computer did not start the offline watchdog**, so a hung dial of the selected one stayed.
7. **A relayed thread stopped for good** once its hub gave up on the owner (`remote_unreachable`).
8. Opening the app respected a 60 s retry pause that was collected while the host was down.

Added by the Audit-G5 review: the saved computers were read once at launch and a later pairing could replace the unread
list (SL-03); deferred outbox messages had no retry timer (SL-02); a busy keystore asked to pair again (SL-07); browser tabs
of an ended session stayed (SL-08); Git and pull request screens opened offline never subscribed (SL-10).

## Decisions
- Only `unlisted` revokes. Waits follow React Native's `packages/client-runtime/src/goat2/session.ts`: 3 s after a live
  session ended, 5 s for `unregistered`, 30 s for a refusal without a reason.
- Pull to refresh follows `packages/client-runtime/src/connection/checkNow.ts`: one status question per link, 5 s for the
  answer, 10 s in all. Only an answer that names the question counts. A link that answers is kept.
- A pull and opening the app skip backoff and the circuit breaker. The relay's own 4430 limit (60 s) still applies.
- A pull succeeds when the machine on screen answers, or another connected one does while that machine is away: a sleeping
  computer must not block an approval on a connected one. The dial of the machine on screen goes on.
- Relayed threads follow `packages/goat2-client/src/remoteThreadRecovery.ts` (1 s to 30 s, at once when the machine is back).
- The keepalive stays at 45 s + 10 s, the shared Rust values.
- Subscriptions made while offline are kept only for the five Git and pull request topics. One-time questions still fail
  at once.
- A saved list that cannot be read blocks pairing with "Could not access saved computers." until a read succeeds. A list
  that reads but does not parse is copied to its own key and a new list is started.
- A pull asks again for the shared lists, open threads and every screen that keeps up with a new id (Git, pull requests,
  thread groups, attention, storage cleanup): a hub may have ended a relayed stream while the phone's link stayed up. Thread
  groups, attention and storage cleanup get their frames under the id they first got, because they drop every other id.
- A subscription is ended by its bridge id. The coordinator's Rust ids have the same "sub-N" form but another counter.
- Ending a retry pause keeps the host in the supervisor: removing it handed its hub role to a standby at once.
- A 4401 without a reason (older Pen) names both causes, as React Native does, and retries go on.
- The native supervisor reports every unknown close as "transport_closed" (`supervisor/governor.rs`), so the app keeps
  "closed 4404" and "closed 4429" itself and hands them to Settings in `connectionStateFor`.

## Work Log
- `core/transport`: `LiveHostLinkCheck`, `LiveRemoteThreadRecovery` and `LiveOutboxRetryTimer` are new;
  `LiveGoatCoreClientReconnect`, `LiveGoatCoreClientPairing` and `LiveGoatCoreClientMigratedPhoneKeys` changed.
- `core/rpc`: socket lifecycle, runtime, session coordinator, host connector and outbox sync.
- `core/ffi`: `clearHostRevocation` and `nextOutboxRetryDeadlineMs` call exports the current native library already has.
- The shared Rust latch is fixed by lane Wave22R-R3, not here.

## Verification
- Red first: on the baseline 18 of 23 cases in `Beta22HostRebootReconnectTest` and 9 of 12 in
  `Beta22StuckStateRecoveryTest` failed (inert signatures added so that they compile). The others guard behaviour that must
  not change.
- First review: one P1 (thread groups and attention froze after a pull) and P2/P3 findings, fixed here. The new cases for
  the frozen groups, colliding offline ids and a damaged list failed on `d98aae5b81`.
- Second review: one P1 (closing a screen could end another stream once the two id counters had drifted apart) and two P3,
  fixed here. The new cases failed on `52cf26081e`.
- All 47 cases pass with the Kotlin fallback supervisor and with the host build of the native library.
- With the native library, three cases in `Wave19RDirectAndStubUniFfiTest` and `WaveArchAndroidBeta7DirectUniFfiTest`
  fail, the same three as on the baseline.
- `:app:testPreviewDebugUnitTest`: 3,468 tests, 2 failures, both also on the baseline (`AndroidPerfIntegrationGlueTest` cache
  count, `Wave12FGoatBotFullTest` day label).
- `check-discipline`: 0 findings. `check-native-mobile-ratchets`: no file over 800 lines, no `java.util.Base64`.

## Open
- NOT RUN: a real phone or emulator against a host that updates or reboots.
- The socket itself is a fake in every test here, also with the native library.
