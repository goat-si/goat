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
- The first version listens on loopback only. LAN needs limits per address and a decision on store policy for plain `ws://`.
- Remote use gets its own Pen service, `goat2-chrome`, so browser keys never share the phone list (coordinator, 2026-12-31).
- Until the settings interface ships, the route refuses to change another machine. The pairing code never crosses Pen 2.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/browser-w5b-1-e2ee-ws-host-carrier` | settings, pairing code, CPace | see the pull request |
| `feat/browser-w5b-1b-ws-session` | encrypted session to the broker | see the pull request |
| `feat/browser-w5b-1c-ws-listener` | loopback listener and settings route | see the pull request |

## Verification Proofs

- CPace answers the vectors of draft appendix B.3 and refuses the invalid shares of B.3.11.
- Security checks were removed one at a time (message kind, single use of a code, state a grant began in, turn-off, profile clash with a native and with a paired browser). A test failed each time.

NOT RUN: a real Chrome against the listener (the extension side does not exist yet), macOS, Windows, workspace-wide tests.

## Open Gaps

1. The extension side, after the open lifecycle work on `background.ts` lands. Until then nothing can use the carrier.
2. A Pen node change that lets `goat2-chrome` hold a client list, then the relay carrier.
3. LAN listening, remote settings, and the settings interface that shows the code.
4. The store review text promises no WebSocket connections (`docs/chrome-extension/CWS_REVIEW_PACKET.md`). It changes with the extension side.
5. Failed handshakes share one allowance per minute. The extension must stop retrying after "not paired" and "removed", or one removed browser can delay the others. A local program can also use up the failed-handshake allowance and delay a reconnect while it keeps trying. Native Messaging is not affected.
