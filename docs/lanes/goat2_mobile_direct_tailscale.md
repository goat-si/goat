# Lane goat2_mobile_direct_tailscale

Owner request (2026-12-04): until Pen works reliably for every phone, GOAT 2 mobile should do what GOAT 1 mobile does over
direct pairing / Tailscale, so the phone can reach a machine without Pen. GOAT 1 refs are at `916b5ccc1b2`
(`~/Developer/goat`), GOAT 2 refs at `origin/goat2` `cefef98d8`. Class C4 (mesh/Pen, phone auth): full review, max two rounds.

**Status: proposal A built (coordinator chose A on 2026-12-04; B stays documented, not built).** Slices and proof are in
"Progress" at the end. Proposal A landed in train 25 (`f425d22b0`). Rows 5, 6, 7, 10, 12 and 15 close with the default
flip (2026-12-05): `GOAT2_PHONE_QR_DIRECT` is on unless set to `0`, `false` or `off`.

## What GOAT 2 already does

GOAT 2 has no GOAT 1-style direct HTTP pairing, by a fixed decision: the phone talks to a machine only through Pen 2
(`docs/lanes/PART4.md:22-30`: "Pen 2", "LAN direct from the first remote stage (mDNS → roster LAN address → Tailscale →
relay)", "the hub, hub proxy and v1 connection runtime are not ported", "without an account only Tailscale"). The host's
phone router is fed only by Pen deliveries and never mounted on TCP (`crates/goat2-host-ws/src/ws/phone.rs:1-7`); the host
itself listens on 127.0.0.1 only (`crates/goat2-host/src/server.rs:1`, `crates/goat2-host-kit/src/net.rs:51`).

Pen 2 itself already has a relay-free path, under the same Noise authentication as a relayed one: a direct listener on
every interface that admits private-network peers only, Tailscale ranges included (`pen/protocol/CONTRACT.md:853-857`,
`pen/internal/cli/common.go:178-190`); an `addrs` record with the node's Tailscale addresses (`CONTRACT.md:879`); mDNS
`_pen._tcp` on the LAN (`CONTRACT.md:881`); and an `addrs` stream that tells a paired phone its LAN and Tailscale
addresses, which the phone caches and races ahead of the relays (`CONTRACT.md:883-889`). So **a phone that is already
paired reconnects over LAN or Tailscale without any relay.** What is missing is the first pairing over Tailscale, and
everything for a machine that has no relay at all.

## Parity table

| # | GOAT 1 capability (`@916b5ccc1b2`) | GOAT 2 today (`@cefef98d8`) | Verdict |
|---|---|---|---|
| 1 | Phone auth: one-time pairing grant (`apps/server/src/auth/PairingGrantStore.ts:27-37`) exchanged for a bearer session (`apps/server/src/auth/SessionStore.ts:138`) over HTTP/WS to the server | Pen 2 Noise IK session on service `goat2`; pairing is a single-use service invite psk plus a six-digit SAS code the person compares and accepts at the desktop (`CONTRACT.md` "Service invites"; `crates/goat2-host-ws/src/phone_pairing.rs:1-15`); later sessions need the key on the service client list (`CONTRACT.md` "Service clients") | **N/A by design** (PART4 decision above). No non-Pen phone auth exists |
| 2 | Server reachable off-loopback: `goat serve --host <ip>` (`apps/server/src/config.ts:89-90`), desktop "Network access" binds 0.0.0.0 (`apps/desktop/src/backend/DesktopServerExposure.ts:40`), off by default | Host stays on 127.0.0.1; the Pen node's direct listener is the reachable endpoint, on by default, private peers only, `GOAT2_PEN_DIRECT=off` turns it off (`pen/internal/cli/common.go:178-190`) | **Present** (through Pen); no UI switch |
| 3 | Advertise LAN and Tailscale endpoints: `apps/server/src/environment/DirectEndpoints.ts:57-96` (kind `tailnet`/`lan`), Tailscale interface IPs `apps/desktop/src/backend/tailscaleEndpointProvider.ts:38-73`, MagicDNS HTTPS `:106-153` | `addrs` record (Tailscale) and `addrs` stream (Tailscale + LAN) to paired phones (`CONTRACT.md:879`, `:883`); phone cache `apps/mobile/modules/goat-pen/go/direct.go:34-39` | **Present** for a paired phone. MagicDNS/HTTPS names: **N/A by design** (Noise authenticates and encrypts; direct candidates are IP literals, `pen/mobile/mobile.go:191-235`) |
| 4 | LAN discovery: none (address typed or in the QR) | mDNS `_pen._tcp` browse on iOS and Android (`apps/mobile/modules/goat-pen/ios/PenLANDiscovery.swift`, `android/.../PenLanDiscovery.kt`) | GOAT 2 has more |
| 5 | Pair by QR over the LAN: QR wraps `http://<lan-ip>:<port>/#token=…` (`apps/mobile/src/features/connection/pairing.ts:38-53`, `:83-100`) | Pen QR `goat2://pair?pen=…`; the pairing races Bonjour/NSD-found LAN addresses beside the relays (`apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:166-172`, `:213-231`). The QR must still name 1-2 allowed relays (`packages/v1/pen-protocol/src/client/pairing.ts:166`, `crates/goat2-mesh/src/pen/invite.rs` `pair_qr`) | **Partial**: works on one LAN when mDNS reaches the phone; fails when multicast is blocked (`CONTRACT.md:883` names macOS Local Network privacy) and no relay answers |
| 6 | Pair by QR over Tailscale: `goat pair --tailscale` publishes Tailscale Serve HTTPS and prints a QR with the MagicDNS URL (`apps/server/src/cli/pair.ts:209`, `:292-355`; `docs/user/remote-access.md:28-48`) | mDNS does not cross the tailnet, the QR carries no address, and the phone has no cached addresses before its first session: the first pairing needs a relay | **Missing** |
| 7 | Machine with no relay/account: works (Connect is off; direct and Tailscale only, `docs/user/remote-access.md:6-18`) | The Pen node runs with zero relays ("direct / Tailscale-only mode", `pen/internal/daemon/shared.go:163-165`, `:190-198`), but the host refuses a phone QR (`crates/goat2-host-mesh/src/phones.rs:728-729`, `NoRelay`), the QR format refuses 0 relays, the phone's Go node needs a relay (`pen/mobile/mobile.go:127-130` through `NodeFromHints`, `apps/mobile/modules/goat-pen/go/direct.go:37-39`) and `penSocket` throws on an empty list (`apps/mobile/src/connection/penSocket.ts:271`, `penRelays.ts:27-31`) | **Missing**; contradicts PART4 "without an account only Tailscale" |
| 8 | Reconnect: ordered routes, learned LAN/Tailscale routes, move back to an earlier route (`packages/client-runtime/src/connection/routes.ts:152-180`, `:254-345`; `remote-access.md:117-143`) | pathrace starts direct candidates first and relays 100 ms later, remembers relay wins per node, refreshes addresses after a relay win or daily after a direct win (`CONTRACT.md:885-887`) | **Present by design** (an automatic race replaces route lists); route-list UI N/A |
| 9 | Manual address + code entry ("Advanced → Enter address manually", `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx:448`) | GOAT 1's URL + code path is still there (`ConnectionsNewRouteScreen.tsx:441-458`, `:703`) and calls GOAT 1 bearer pairing (`apps/mobile/src/features/connection/useConnectionController.ts:72-75`), which no GOAT 2 host serves; the GOAT 2 equivalent is pasting the Pen link (`ConnectionsNewRouteScreen.tsx:407`) | **Partial**: the manual entry reaches GOAT 1 servers only |
| 10 | Pairing diagnostics: three steps Network/Tailscale, Hub responds, Pairing code (`packages/client-runtime/src/connection/pairingDiagnostics.ts:7-93`, `apps/mobile/src/features/connection/pairingDiagnosticsCopy.ts:3-30`) | Copy lifted verbatim (`apps/mobile/src/features/connection/pairingDiagnosticsCopy.ts`) but shown only on the GOAT 1 URL path (`ConnectionsNewRouteScreen.tsx:671`); a Pen pairing failure says "Pen pairing failed" / "Pairing failed" (`apps/mobile/src/connection/penPairing.ts:336`, `apps/mobile/src/features/connection/PairingViewCard.tsx:118`) | **Partial** |
| 11 | Connect / change hub copy and flow (`apps/mobile/src/features/connection/connectHubIntent.ts:18-35`, `:49-71`) | Adapted to machines ("Settings → Machines → Devices → Pair a device"), asks before removing the old machine (`connectHubIntent.ts:18-35`, `:56-74`) | **Present** (adapted) |
| 12 | Settings "Tailscale guide" (`apps/mobile/src/features/settings/SettingsRouteScreen.tsx:183-184` → `packages/shared/src/goatConnect.ts:15`, Tailscale HTTPS KB) | Same link and "Connect with Tailscale for now" (`apps/mobile/src/features/settings/SettingsRouteScreen.tsx:203-213`, `packages/v1/shared/src/goatConnect.ts:15-25`), but GOAT 2 never uses Tailscale HTTPS, and the CLI hint names `goat pair --tailscale`, which GOAT 2 does not have | **Partial** (wrong guide for GOAT 2) |
| 13 | iOS WebSocket on URLSessionWebSocketTask for permessage-deflate (`apps/mobile/src/lib/webSocketConstructor.ios.ts:5-7`, `:166-177`) | Lifted and extended with batched `onMessages` (`apps/mobile/src/lib/webSocketConstructor.ios.ts`), used by the GOAT 1 RPC runtime (`apps/mobile/src/lib/runtime.ts:14`); GOAT 2 host traffic uses the Pen native socket (`apps/mobile/modules/goat-pen/go/socket.go`) | **N/A** for GOAT 2 hosts; present for the GOAT 1 path |
| 14 | Own-CA HTTPS on Android (`remote-access.md:107-109`) | No TLS on the direct path; Noise does the job | **N/A by design** |
| 15 | CLI pairing `goat pair` / `goat pair --tailscale` (`apps/server/src/cli/pair.ts`) | `goat2 connect invite --phone` (`crates/goat2-host-cli/src/cli/args.rs:29`) and Desktop "Pair a device"; same relay requirement as row 7 | **Partial** |
| 16 | Revoke a device's session (`SessionStore.ts:225-231`) | Removing a phone takes its key off the client list; its sessions end with 4401 (`CONTRACT.md` "Service clients"; `phone.rs:6-11`) | **Present** |
| 17 | Route in use shown per machine (`remote-access.md:150-154`) | `MachineStatus.directRoute` `{lan, tailscale}` exists (`crates/goat2-contracts/src/machine.rs:251`, `:365`); the phone shows no path (no `directRoute` under `apps/mobile/src`) | **Partial** (low priority) |

## Decision needed

Which failure is "Pen does not work reliably for every phone"?

- **(A, recommended) The relays**: the phone cannot reach a relay, or the machine has none. Then the fix stays inside Pen
  and adds no new auth: let the pairing QR carry the machine's direct addresses and let a machine without relays pair
  and serve a phone. Rows 6, 7, 5 (partly), 10, 12 and 15 close.
- **(B) The Pen native module on the phone itself** (gomobile build, crash, OS refusal). Then only a non-Pen transport
  helps, which needs a second phone auth on the host and reopens the PART4 decision. Proposal below; not built.

## Proposal A: Pen pairing without a relay (no new auth)

Auth stays exactly as strong as today: the QR's addresses are hints only; a session on one still needs the IKpsk2
handshake with the node's static key and the invite psk, the six-digit SAS code the person accepts at the desktop, and
the service client list afterwards. Close codes on direct paths are already never trusted (`CONTRACT.md:889`). The QR
reveals the machine's private and Tailscale IPs to whoever sees it; it already carries the pairing secret.

1. **A1, contract-first (host/contracts desk, C4, full review).** Pair QR version 2: the version 1 head, then 0 to 2
   relays, then 0 to 4 direct addresses as canonical `ip:port` (the `addrs` record form, private or overlay ranges only,
   the rule of `pen/mobile/mobile.go:191-201`), at least one relay or address; the length cap grows to fit.
   `CONTRACT.md` "Service invites" steps 1-2 say the device gets the addresses too and races them with the relays. Shared
   vectors in `crates/goat2-mesh/src/pen/invite_tests.rs` and `packages/v1/pen-protocol/src/client/pairing.test.ts`; the
   decoder keeps reading version 1. A1 also settles how the host learns its node's own addresses (its own `addrs`
   record from the view snapshot, or a new control op).
2. **A2, host (behind `GOAT2_PHONE_QR_DIRECT`, off by default).** `create_invite` (`crates/goat2-host-mesh/src/phones.rs:693`)
   writes version 2 with the node's Tailscale and LAN addresses, and stops refusing `NoRelay` when it has an address.
   The switch stays off until a phone build with A3 is on TestFlight: older phones refuse version 2 ("unknown pairing
   QR version", `pairing.ts:159`).
3. **A3, phone.** `penPairing` passes the QR addresses as hints to `pair` and keeps them in the machine record (secure
   store; the Go cache lives in purgeable Caches); every dial passes them; an empty relay list is allowed when hints
   exist (`penSocket.ts:271`, `penRelays.ts:27-31`, `apps/mobile/modules/goat-pen/go/direct.go:37-39` with
   `NewNodeWithDirect` semantics, Swift and Kotlin pass-through). These files are shared with
   goat2_perf_mobile_shell, goat2_p0_client_integrity and goat2_mobile_transport; `apps/mobile/src/connection/**` is
   frozen for the transport lane until goat2_mobile_1hop_s2d lands. Each is messaged with the file list before editing.
4. **A4, copy (light check).** Replace the Tailscale HTTPS guide with GOAT 2's steps (Tailscale on phone and machine, same
   tailnet, pair from Settings → Machines → Devices), and give a Pen pairing failure GOAT 1's diagnostics, with the
   Tailscale step when only overlay addresses were tried (lifting `pairingDiagnosticsCopy.ts`).

## Proposal B: a non-Pen phone path lifted from GOAT 1 (only if the answer is B)

Lift GOAT 1's `PairingGrantStore` one-time grants and `SessionStore` bearer sessions with revocation into the host; add a
second phone listener off loopback (LAN/tailnet bind, or behind `tailscale serve` for HTTPS as `apps/server/src/cli/pair.ts`
does); serve the phone router through it with the same `phone_frame_policy` scopes; on the phone, a bearer GOAT 2 target
next to `Goat2PenConnectionTarget` (`packages/v1/client-runtime/src/connection/model.ts:52`) using the lifted
`webSocketConstructor.ios.ts`. Equal strength to Pen pairing needs: single-use grant bound to the SAS-style code the person
accepts at the desktop, TLS or an equivalent channel binding (plain `ws://` on a LAN is weaker than Noise), revocation
that ends live sockets, and the phone slot caps. This is several C4 slices and a second auth surface, and it replaces
"the Pen Noise session proof is the sole authority" (`phone.rs:5-6`). It needs the owner to reopen the PART4 decision.

## NOT RUN

No code was changed, so no tests ran. No device or Tailscale run was made.
## Progress (proposal A)

Coordinator decision 2026-12-04: build A, keep B documented only; old phones must keep pairing; a QR carries no secret
beyond v1's and only private or Tailscale addresses.

| Slice | Commit | What | Proof | Review |
|---|---|---|---|---|
| A1 contract | `f4668a609`, fixes `0beaafb3f` | Pen v1.7: `service.invite` answers `direct` (the node's addrs-stream candidates); pairing QR v2 (v1 head, 0-2 relays, up to 4 private/Tailscale addresses); v1 written whenever there is no address | Go daemon tests (new invite-answer test red then green), `cargo test -p goat2-mesh` 146, pen-protocol 493; shared Rust/TS vectors; today's decoder accepts the v1 vector and refuses v2 as `qr/version` (old phones) | terra xhigh APPROVE, two P2 fixed in `0beaafb3f` |
| A2 host | `decc187b1`, fix `3ee26dd2e` | `GOAT2_PHONE_QR_DIRECT` (off by default): QR v2 with Tailscale first; v1 when the node names no address; a relay-less machine pairs over its addresses; no relay and no address cancels the armed invite (`NoPath`); an invite op whose outcome is unknown fails closed (ends the live invite's pairings, registers again) | lidge: `goat2-host-mesh` phones 21/21, `goat2-host-core` lib 576, the fail-closed test fails on the old `phones.rs` | terra xhigh APPROVE; its pre-existing P2 (lost invite ack) fixed in `3ee26dd2e` |
| A3a phone Go | `726f3ca22` | `pen/mobile` `NodeFromHints` needs a relay or one usable hint; a relay-less phone pairs and dials over the direct address; no listener gives no close code (unreachable, never refused) | `go test ./mobile ./internal/pathrace` and the penbridge module; new tests red then green | pending |
| A3b phone | `605407075` | `direct` rides beside `relays` through the pairing record, machine record, `Goat2PenConnectionTarget`, PenSocket, HTTP tunnel and native options; iOS/Android add it to LAN hints | mobile 711 files / 7085 tests, client-runtime connection 604, typecheck | pending |
| A4 copy | this commit | relay-less pairing that reached nobody says which network to check (GOAT 1 diagnostics copy); the Tailscale guide links Tailscale's install page | `penPairing.test.ts` 21 | pending |

**Turning it on.** Done 2026-12-05: TestFlight 29938981 (1.0.0, built from goat2 `8112ebb6711c`, which contains A3b) is
ready, so `GOAT2_PHONE_QR_DIRECT` defaults to on (coordinator). Remaining risk: a phone that has not updated to build
29938981 or later refuses a v2 QR as an unknown version and cannot pair with a machine that has an address to give;
set `GOAT2_PHONE_QR_DIRECT=0` (or `false`, `off`) on that machine's host to show the v1 QR again. A machine with no
address still writes v1. Test: `the_default_pairing_invite_carries_the_nodes_direct_addresses` (host-mesh `phones`).

**Follow-ups (P2/P3, fix forward).** GOAT 1 drops virtual and cloud-provider LAN interfaces before advertising
(`apps/server/src/environment/DirectEndpoints.ts:45-97`, `apps/desktop/src/backend/DesktopServerExposure.ts:81-112`); the
QR ranks Tailscale first but may carry a Docker bridge as a LAN hint (harmless: Noise decides, Go drops what it cannot
dial). The QR carries Tailscale IPs, not the MagicDNS name: Pen's direct candidates are IP literals and a device's
Tailscale IPs are stable. Row 17 (path shown per machine) is untouched.

NOT RUN: iOS and Android builds of the native changes (this lane machine has no Xcode or Android SDK), a device pairing
over Tailscale with a relay-less machine, a macOS run of the host tests.

## Part 10 no-account check (2026-12-05, lane goat2_phone_tailscale_no_relay)

Owner priority 2026-12-05: a person with no GOAT account pairs the phone to their machine over Tailscale (PRD Part 10
done condition 3). The three gaps named in that brief (host refuses a relay-less QR, QR refuses 0 relays, phone Go node
needs a relay) were already closed on goat2 `43ea12e07` by proposal A above (`f425d22b0`, default on since
`b72f0b065`): `create_invite` returns `NoRelay` only with `GOAT2_PHONE_QR_DIRECT` off (`phones.rs` create_invite),
`pair_qr_direct` writes v2 with 0 relays, `NodeFromHints` accepts a usable hint without a relay, `allowedPenRelays`
accepts an empty list beside direct addresses. The no-account chain, link by link:

| Link | Where | State |
|---|---|---|
| a machine with no account has a node in a mesh | `pen_supervisor.rs` runs `up --zero-relay-anonymous`; `up` founds a mesh of one (`pen/internal/cli/up.go` `FoundV`) | present |
| the phone service registers whatever the uplinks do | `pen_service.rs` registers from the first snapshot, then `phones.set_node` | present |
| the invite answer names the direct listener, the QR carries it, no relay needed | `clientops.go` `directCandidates`, `phones.rs` create_invite, `invite.rs` `pair_qr_direct` | present; **new** real-daemon proof below |
| the phone pairs and dials on that address alone | `pen/mobile` `Pair`/`Dial` over `NodeFromHints(.., "")` | present; **new** real-daemon proof below |
| desktop Pair a device says Tailscale and alerts | `DevicesSection.tsx` `anonTailscale` / `anonAlerts` (`83814d1e7`) | present |
| phone pairing screen says Tailscale on both devices and alerts only while GOAT is open | `ConnectionsNewRouteScreen.tsx` `NoAccountPairingNotes` | **new**: always in a build without GOAT Connect, else while signed out |
| a failed relay-less pairing says which network to check | `penPairing.ts` (A4) | present |

New proof: `pen/mobile/relayless_pair_test.go` starts a real daemon with no relay in its config and the anonymous gate
on, registers goat2, arms a service invite, builds the phone's node only from the answer's `direct`, pairs (direct
path, stream reaches the program), lists the phone, dials again (direct). It passes on the current code (20/20 runs);
it is a characterization test of the path proposal A built, so it has no red run. Screen test
`ConnectionsNewRouteScreen.test.tsx` "says how to pair over Tailscale ...": red before the copy, green after.

Follow-ups (P2, fix forward): a machine with no relay and no private or Tailscale address gets `NoPath`, which the
desktop shows as the host's English refusal text (`commands.rs` invite_refusal, reason `not_available`); a
localized line needs its own refusal reason (contract change). A machine on a home or office network usually has a
private address, so the QR is issued there, but a public-IPv4-only or link-local-only machine, or one whose direct
listener is down, gets `NoPath` (review r1 P2). An anonymous machine with a live pairing code may still dial its configured relay
(`goat2_p10_anon_gate.md`, 2026-12-04 exception); the strict flip stays owner-gated there.

The phone's paired-machine row said "Paired · 0 relays" for a relay-less machine; it now says "Paired · Tailscale or
same network" (`PairingViewCard.tsx`, red-first in `PairingViewCard.test.tsx`).

Review: gpt-6.1-terra xhigh round 1 APPROVE at `29c3d91c5` (no P0/P1; P2 doc wording fixed above). The Go test is a
bounded characterization of daemon Pair/Dial on a loopback listener; it skips QR bytes, the host process, the native
bridge, the SAS UI and a real tailnet.

NOT RUN: a device pairing over a real tailnet (no phone or tailnet on this lane machine), iOS/Android builds.
