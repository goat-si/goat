# Chrome extension WebSocket carrier

## Goal

A person's own Chrome or Aside can connect to GOAT without a Native Messaging manifest: turn the connection on, type a six-character code once, and later use it from another network over Pen 2. It is off by default, and Native Messaging stays as it is.

## Baseline & Audit Evidence

Baseline `7e3afcad7e`, 2026-12-31. Read from the code unless marked otherwise.

- The host's HTTP guard refuses extension origins (`crates/goat2-host-kit/src/http_guard.rs`), so the carrier has a port of its own.
- The broker names a profile by the first eight characters of `instanceId` (`chrome_bridge/auth.rs`, `complete_handshake`).
- The Pen node takes client lists only for the service `goat2` (`crates/goat2-pen-proto/src/control/holder.rs`).
- The TypeScript Pen client has no ML-KEM (`packages/pen-protocol/src/client/noise.ts`).
- Observed: four extension modules without an importer make `scripts/audit-unwired-seams.ts` exit 1.
- An independent plan audit found a pairing bypass through the message kind, a race between Remove and an open handshake, a paired key that was not tied to a profile, and a late save that could restore a removed browser. All four were fixed before the first commit.
- The first review of the commits found that turning the carrier off could lose to a turn-on that was still being saved. Every change that grants access now names the state it began in, and any removal or turn-off refuses it.

## Decisions

- The code feeds CPace (`draft-irtf-cfrg-cpace-14`, Ristretto255, SHA-512). Used directly as a Noise psk, a 30-bit code could be tested offline after one connection. Each code allows one run.
- The result is the psk of the Noise handshake that Pen already uses. Later sessions use the paired key alone.
- Connections use X25519 without ML-KEM until the TypeScript client has it. The host accepts ML-KEM already (coordinator, 2026-12-31: no new third-party package).
- The carrier enters the broker through the existing local socket, so its handshake, grants and heartbeat are unchanged.
- The listener is on loopback only, for good. A listener for the local network over plain `ws://` was considered and declined (owner, 2026-12-31).
- Remote use gets its own Pen service, `goat2-chrome`, so browser keys never share the phone list (coordinator, 2026-12-31).
- The settings route refuses to change another machine, and the card says to open GOAT there. The pairing code is a credential and never crosses Pen 2.
- Remote use has a switch of its own. Turning the port on never opens it (coordinator, 2026-12-31).
- On the local port anything can sit between browser and host and send a close code, so the extension uses codes for messages only. The host tells a browser to forget its Pen address inside the encryption, before it ends the session. A review found the version that acted on code 4410.
- On Pen the extension tries the local port every five minutes. It switches when no tab, command, secret grant or download window is in use.

## Active Branches/SHAs

| Pull request | Scope | State |
|---|---|---|
| #8080 | settings, pairing code, CPace | landed in `3e27e091ce` |
| #8095 | `goat2-chrome` client list on the Pen node | landed in `3e27e091ce` |
| #8081, #8082 | encrypted session, listener and settings route | landed in `0bcbb62fd1` |
| #8098 | connection slots of their own for browsers | landed in `0bcbb62fd1` |
| #8110 | extension carrier | landed in `0bcbb62fd1` |
| #8161 | the extension's way over Pen | open |
| #8132, #8162 | host side of Pen, then ending an access and account deletion | landed in `0bcbb62fd1` |
| #8166 | settings card | this change |
| #8167 | pairing form of the extension | with this change |

## Verification Proofs

- CPace answers the vectors of draft appendix B.3 and refuses the invalid shares of B.3.11.
- Security checks were removed one at a time (message kind, single use of a code, state a grant began in, turn-off, profile clash with a native and with a paired browser). A test failed each time.

- Chrome 161 on Linux with the built extension, on the host route, broker, Pen node and relay of `a771f96274` and `b2b84d7585`: pairing by code, move to Pen when the local port is gone, a request over Pen, return at the five-minute check, and the address forgotten after remote use was turned off and after the browser was removed. The driver was a local script. The build accepted the test relay's `ws://` address and used the test host's port.
- The same with the settings card and the pairing form: a wrong code, a right code, the connected state, removal in GOAT and in the extension.

NOT RUN: macOS, where Chrome may ask for access to the local network, Windows, a relay with TLS, workspace-wide tests.

## Open Gaps

1. **Pairing works only on the computer that runs GOAT**, by the owner's decision above. Remote use therefore helps only a browser that was paired there.
2. Remote settings for another machine, without the code.
3. The store form's answer to "collects user data" needs a decision now that relays carry encrypted data.
4. A browser removed while it was away keeps trying the relays until its pairing is removed in the extension. The Pen node refuses it.
5. Failed handshakes on the local port share one allowance per minute. A local program can use it up and delay a reconnect while it keeps trying. Native Messaging is not affected.
6. The settings card shows some of the host's messages in English in every language. A second window that creates a code does not tell the first that its code was replaced.
