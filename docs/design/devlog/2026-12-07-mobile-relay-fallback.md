# Mobile: reconnect after a network switch when the host moved relays

Date: 2026-12-07. Lane: `goat2_mobile_net_switch_reconnect`. Base: `goat2` at `8fc8e1cb227`.

## Report

The owner's iPhone lost the GOAT 2 host after switching between Wi-Fi and 5G (2026-12-06 ~22:20 UTC), after the
same-day roaming fixes (`6272abdc869`, `031ac630fc4`, `21ed9dd2aae`) had landed, and reconnected only once Tailscale
was turned on.

## Root cause (evidence)

- The phone paired on 2026-12-03 06:14 UTC (host phone list). The host's Pen daemon log shows a single relay uplink,
  `pen-relay.pos090001.workers.dev`, until 2026-12-06 03:30 UTC. From 2026-12-06 07:26 UTC on, its uplinks are
  `158-180-76-7.sslip.io` and `goat2-pen-relay.pos090001.workers.dev` only (its `config.json` relays list the same two);
  the old relay never appears again.
- The phone saves the relays of its pairing QR (`apps/mobile/src/connection/penPairing.ts`, `penMachines.ts`) and
  nothing refreshes them, so every dial raced only the relay the host had left (4404, node offline) plus direct
  candidates. Those are LAN or tailnet addresses only (`pen/mobile/mobile.go` `isDialableDirectIP`; the host's
  `addrs.json` lists its two tailnet addresses), so on 5G they lead nowhere. On Wi-Fi a LAN direct session still
  worked (daemon log: direct sessions from the home LAN closed by the keepalive at 22:11 and 22:19 UTC), which hid the
  dead relay until the phone left the LAN. Tailscale made a tailnet candidate routable, so only that brought it back.
- Ruled out as this incident's cause: ws-ticket node pinning and its pre-auth limit apply to the browser's
  `/v2/ws-ticket`, not the phone's `/v1/client` dial; the host's uplinks were up (reconnects every 25 min at the
  entitlement refresh only); no 4409 or phone-slot eviction lines in the window.
- Seen on the way, not changed here: phone-slot roaming (`pen/internal/daemon/phoneslots.go` `roamVictimLocked`)
  treats every session on one relay as one path, so a phone whose 4 slots are held by half-open sessions on the same
  relay gets 4429 until the relay's 90 s idle timeout ends them.

## Fix

`pathrace.OpenPathsFallback`: fallback relays join a race as soon as every relay the caller named has failed without the
node's own answer, without waiting for pending direct candidates. `pen/mobile` passes its build's allowlisted relays
(`pen/internal/relays`) as fallbacks when at least one saved relay is on that list; relay-less machines keep their
direct-only behaviour. Contract: `pen/protocol/CONTRACT.md` "Several relays", "A phone's fallback relays".

## Verification

- Red first: `TestAPhoneReachesAHostThatMovedToAnotherAllowlistedRelay` (`pen/mobile/relay_moved_test.go`, host on
  relay B, phone saved relay A and a silent direct candidate) failed before the fix with "the node is offline (4404)"
  after its 10 s dial budget; it passes after the fix in ~0.15 s via relay B.
- `TestAPhoneDoesNotDialFallbackRelaysWhileItsOwnRelayAnswers` and `TestFallbackForNeedsASavedRelayOnTheAllowlist`
  guard the normal path and the allowlist condition.

NOT RUN: a physical phone on 5G (owner verifies after the next app build); load/flake proofs (no timing bound beyond
the dial budget).

## Follow-ups

- Refresh a paired machine's saved relays from the host (a relays answer beside "Direct addresses") so the first try
  goes to the right relay.
- Same-relay phone-slot roaming (above).
