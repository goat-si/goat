# Pen 2 protocol specification

This document is Pen's own specification of the Pen 2 protocol, written from its Go implementation (the module under `pen/`: `internal/wire`, `relay`, `relayserver`, `session`, `stream`, `mesh`, `login`, `daemon`, `pathrace`, `relays`, `state`, the command line and the reference phone `internal/phoneoracle`), the tests in that module and the test vectors in `pen/protocol/vectors`. It is the reference for every other implementation: the Rust node, relay and command line in `crates/goat2-pen-*`, the host's control-socket client in `crates/goat2-mesh`, the phone client in `crates/goat2-mobile-transport`, and anything that talks to a node's control socket. Every value, limit, label, code and timeout below is what the Go code did. GOAT ships only the Rust node, relay and phone client since Phase 4c, which keep these rules. The Go source is in the repository history at `7ec6721dc39cb0ce1a1beba62518e0583594abd4`, and "the Go code" below means that tree. Where the Go code behaves in a way that looks accidental, the section "Implementation notes" at the end says so instead of guessing an intent.

## Conventions

- **b64** means base64url without padding (RFC 4648 section 5). A 32-byte key is 43 characters. "Canonical" b64 means the decoder refuses non-zero trailing bits, so each byte string has exactly one text. Places that demand canonical text say so; elsewhere the Go decoder accepts any valid unpadded base64url.
- **b32** means RFC 4648 base32 without padding, in lowercase.
- **SHA-256**, **HMAC-SHA256**, **HKDF-SHA256** (RFC 5869) and **Ed25519** (RFC 8032) are the usual primitives. `||` is byte concatenation; ASCII strings are their bytes with no terminator.
- A **JSON line** is one JSON value with no raw newline inside, followed by a single LF (0x0A).
- Times on the wire are Unix milliseconds unless a field says seconds.
- "Closes with N" means the WebSocket or relay session is closed with close code N (section "Close codes").
- **P** is the protocol tag of the build's channel: `goat2-pen` for a release build, `goat2-dev-pen` for a GOAT 2 (Dev) build (`state.Proto()`). Most domain-separation strings start with P, so a release node and a Dev node never complete a handshake, accept each other's records or prove a service delivery to each other.

### Labels that depend on the channel

| Use | Release | Dev |
|---|---|---|
| Session prologue prefix | `goat2-pen/1` | `goat2-dev-pen/1` |
| Record signature prefix | `goat2-pen-mesh/1` | `goat2-dev-pen-mesh/1` |
| Card signature prefix | `goat2-pen-mesh/1 card` | `goat2-dev-pen-mesh/1 card` |
| Join invite id label | `goat2-pen/1 invite` | `goat2-dev-pen/1 invite` |
| Join psk label | `goat2-pen/1 join psk` | `goat2-dev-pen/1 join psk` |
| Service invite id label | `goat2-pen/1 service invite` | `goat2-dev-pen/1 service invite` |
| Service psk label | `goat2-pen/1 service psk` | `goat2-dev-pen/1 service psk` |
| Service MAC label prefix | `goat2-pen-svc/1 ` | `goat2-dev-pen-svc/1 ` |
| Invite token prefix | `goat2pen1_` | `goat2devpen1_` |
| Environment variable prefix | `GOAT2_PEN_` | `GOAT2_DEV_PEN_` |
| Default state folder | `~/.goat2/pen` | `~/.goat2-dev/pen` |
| Default direct listener port | `47021` | `47022` |

### Labels that are the same in both channels

| Use | Value |
|---|---|
| Uplink challenge prefix | `pen-relay-v1` |
| Login proofs and assertions | `pen-login/1 start`, `pen-login/1 poll`, `pen-login/1 forget`, `pen-login/1 register`, `pen-login/1 assertion` |
| Pairing SAS | `goat-pair/1 sas` |
| Local delivery greeting | `PENSVC/1` |
| Pipe ready line | `pen-ready v1` |
| Phone signing seed from a Noise key | `goat2-pen mobile signing seed v1` followed by one zero byte |
| Relay health version | `pen-relay/1.0` |

The vectors in `pen/protocol/vectors` use the release labels.

## Identities

A node, and a phone, holds two key pairs:

- an **Ed25519 signing key**: a 32-byte seed, giving the 32-byte public key `signPub`;
- an **X25519 Noise static key**: a 32-byte private key, giving the 32-byte public key `noisePub`.

The two are independent random values; one is never derived from the other on a node. On the wire both public keys appear as b64 text (43 characters).

**nodeId.** `nodeId = b32(SHA-256(signPub)[0..16])`: 26 characters from `a-z2-7`. It is the node's address at a relay and its name in a mesh. A valid nodeId is exactly 26 characters of that alphabet. A **mesh id** follows the same rule over a different input (section "Records").

**Fingerprint.** `SHA-256(noisePub)[0..20]` as 40 uppercase hex digits in ten groups of four joined by single spaces, for example `CFA5 70C6 53BD 212B 10A9 CB55 1FD7 A1B4 7898 55EE`. People compare fingerprints; the protocol never sends them except in informational answers.

**Node name.** 1 to 32 characters from `a-z 0-9 - _ .`, the first a letter or a digit. Names are labels, not identities: two members may share a name.

**Phone identity.** The phone client stores a 64-byte secret: the Ed25519 seed followed by the X25519 private key. A phone that only keeps an X25519 private key derives its Ed25519 seed as `SHA-256("goat2-pen mobile signing seed v1" || 0x00 || noisePriv)`. A node knows a phone only by its `noisePub`; the phone's signing key is never used on the wire.

**Vector.** `identity.json`: seed `01…01`, nodeId `gr2q7gf5lh6pzfdnurnkvputhm`, and the fingerprint of the Noise key from private key `02…02`.

## Relay

A relay is a WebSocket rendezvous. Each node keeps one authenticated **uplink** to it; any client opens a **client socket** naming the node, and the relay carries that socket's messages to the node as one multiplexed **session** of the uplink. The relay sees only ciphertext: everything a session carries is protected by the Noise session (section "Sessions").

### Endpoints

| Request | Meaning |
|---|---|
| `GET /healthz` | `{"ok":true,"version":"pen-relay/1.0"}`, `content-type: application/json`, `cache-control: no-store` |
| `GET /v1/node/<nodeId>` (WebSocket) | the uplink of node `<nodeId>` |
| `GET /v1/client/<nodeId>` (WebSocket) | a client session to node `<nodeId>` |
| `GET /v1/client/<nodeId>?channel=control` | a client session declared as control (section "Relay metering") |
| `GET /v2/tunnel/<nodeId>` (WebSocket, feature-gated) | a multiplexed client tunnel carrying multiple logical sessions to node `<nodeId>` (optional `?channel=control`; returns HTTP 404 when disabled) |

The path must match `^/v1/(node|client)/([^/]*)$` (or `^/v2/tunnel/([^/]*)$` when v2 tunnels are enabled) exactly. Answers before the upgrade:

| Condition | HTTP status |
|---|---|
| The relay has a public origin and the request's `Host` does not name it | 421 |
| Any other path | 404 |
| nodeId not 26 characters of `a-z2-7` | 400 |
| `Upgrade` header is not `websocket` (case-insensitive) | 426 |
| A socket cap is reached (see the limits table) | 429 |

The relay accepts WebSocket upgrades without permessage-deflate and does not check `Origin` headers. A client builds the socket URL from a relay URL by mapping `https` to `wss` and `http` to `ws` (`wss` and `ws` stay), appending the path to the URL's own path (a trailing `/` is dropped first) and dropping any query or fragment. Only then does a control session add `?channel=control`.

### Relay origin

The **relay origin** of a relay URL is the scheme mapped to `wss://` (from `https` or `wss`) or `ws://` (from `http` or `ws`), followed by the WHATWG host: the host name in lowercase (an IPv6 literal in brackets), and `:port` only when the port is not the scheme's default (443 for `wss`, 80 for `ws`). Examples from `relay.json`:

| URL | Origin |
|---|---|
| `wss://Pen-Relay.Example.workers.dev:443/v1/node/x` | `wss://pen-relay.example.workers.dev` |
| `wss://pen-relay.example.workers.dev:8443/v1/node/x` | `wss://pen-relay.example.workers.dev:8443` |
| `ws://127.0.0.1:8787/v1/node/x` | `ws://127.0.0.1:8787` |
| `ws://localhost:80/v1/node/x` | `ws://localhost` |
| `https://pen-relay.example.workers.dev/v1/node/x` | `wss://pen-relay.example.workers.dev` |

A relay serving the public has a configured public origin (`--public-origin`, or derived from its certificate host) and refuses requests whose `Host` yields a different origin (421), so a node can only sign for the relay it reached. A relay without one (loopback and tests) takes the origin from the request itself: `wss` when it arrived over TLS, `ws` otherwise, with the request's `Host`.

### Uplink authentication

1. The node opens `/v1/node/<nodeId>`.
2. The relay sends one binary message of 32 random bytes, the **challenge**.
3. The node answers with one binary message of 96 bytes: `signPub (32) || Ed25519-sign(signPriv, m) (64)` where `m = "pen-relay-v1" || relayOrigin || nodeId || challenge` (origin and nodeId as ASCII, no separators).
4. The relay accepts when the message is exactly 96 bytes, `nodeId(signPub)` equals the path's nodeId and the signature verifies over `m` with its own origin. Otherwise it closes with 4403.

Until it authenticates, an uplink may send only messages of at most 96 bytes (a longer one closes 4403) and must authenticate within 10 s of the upgrade (else 4403). Text pings are answered before authentication too.

A successful authentication makes this socket the node's uplink. A previous uplink of the same node is closed with 4409, and every client session it carried is closed with 4404. At most 4 unauthenticated uplinks may wait per nodeId; a fifth takes the place of the oldest, which is closed with 4429 (a squatter cannot lock the real node out).

The node waits at most 10 s for the WebSocket to connect and the challenge to arrive. A first message that is not exactly 32 binary bytes makes the node close with 4402. `relay.json` holds a challenge, the signed message, the signature and the answer.

### Entitlement renewal on the uplink (v1.21)

The sign-in's onboarding entitlement (`relayAllowed: false`, a non-anonymous tier, an account ID, the node ID it was issued to, the literal `onboarding` scope and at most 15 minutes from `iat` to `exp`) may open a metered client or tunnel socket only to a live uplink with the same entitled account; the login service grants it only to a node not registered yet, of an account that may use the relay and has a free slot of the node's kind, for 10 minutes, and never on refresh. A waitlist, relay-disabled or over-quota entitlement (`account` alone) grants nothing; an absent, anonymous, or different-account uplink closes it with 4404. This onboarding capability does not authorize uplinks, control channels, account rooms, push, or browser WebSocket tickets; normal entitlement expiry and revocation apply.

A relay that checks entitlements (an Ed25519-signed JWT the node sends as `Authorization: Bearer` on the upgrade) reads an uplink's token at the upgrade and closes the uplink with 4403 when that token expires, plus its clock skew allowance. So that a node can renew without a new socket, which would replace the uplink (4409) and end every session it carries (4404):

1. After authenticating an uplink that presented an entitlement, a relay that takes renewals sends it the text `cap:1:auth-refresh`. It does not when a separate JWT check also bounds the uplink.
2. A node that received it may send `auth:<seq>:<token>` on that uplink: `seq` 1 to 20 decimal digits, `token` the renewed entitlement. A node never sends it to a relay that did not offer it (such a relay closes the socket with 1003, as for any unknown text).
3. The relay verifies the token as on an upgrade (signature, issuer, room, audience against its own origin, `relayAllowed`, uplink scope, revocation), and requires the uplink's own `nodeId`, the account the uplink authenticated with, and an expiry later than the current one. It then makes it the uplink's entitlement (expiry, revocation and quota follow it) and answers `auth-ok:<seq>:<exp>` (`exp` in Unix seconds). Otherwise it answers `auth-no:<seq>:<reason>` and nothing changes: the uplink runs on its current token until that expires. At most one renewal per second is considered; one sooner is answered `auth-no`.

A node ignores text it does not know on its uplink, so a relay may send `cap:1:auth-refresh` to older nodes.

### Messages on a socket

Every socket, uplink or client, carries two kinds of WebSocket messages:

- **Text** messages are control. `ping` is answered with `pong`. `a:<decimal>` is an acknowledgement (below). On an uplink, `cap:1:auth-refresh`, `auth-ok:` and `auth-no:` from the relay and `auth:` from the node are the entitlement renewal (section "Entitlement renewal on the uplink"). Any other text closes the socket with 1003; a text that starts with `a:` but is not a valid acknowledgement closes it with 4402.
- **Binary** messages are data. On an uplink after authentication each binary message is one mux frame. On a client socket each binary message is one session message: a whole Noise message, carried as it is.

No message may exceed 1 MiB (1,048,576 bytes); a longer one closes the socket with 1009.

### Uplink frames

A frame is a 5-byte header and a payload: `type (u8) || sid (u32 little-endian) || payload`.

| Type | Name | Payload | Direction |
|---|---|---|---|
| 1 | OPEN | must be empty | relay to node |
| 2 | DATA | the session message | both |
| 3 | CLOSE | exactly 2 bytes: close code, u16 little-endian | both |
| 4 | WEBHOOK | one JSON message (section "Webhook messages on the uplink") | both, only once the relay offered it; otherwise a protocol error |
| 5 to 7 | reserved | | a receiver treats them as a protocol error |

Any other type, a frame shorter than 5 bytes, an OPEN with a payload or a CLOSE whose payload is not 2 bytes is a protocol error. Examples from `relay.json`: `0101000000` is OPEN sid 1; `03030000003411` is CLOSE sid 3 with code 0x1134 = 4404.

**Session ids.** The relay hands out sids per node, starting at 1 and counting up; it skips 0 and any sid still live, and wraps from 0xFFFFFFFF to 1. Session ids are fresh for as long as the node has any socket at the relay.

**Relay to node.** OPEN announces a new client session. DATA carries one message the client sent. CLOSE says the session ended, with the code the client closed with (a code outside 1000..4999 becomes 1000) or the code the relay ended it with.

**Node to relay.** DATA sends one message to the client of that sid; a DATA for a sid the relay does not know is dropped. CLOSE ends that session: the relay closes the client socket with the node's code when it is 1000 or within 3000..4999, otherwise with 1000. A CLOSE for an unknown sid is ignored. An OPEN from the node, a reserved or unknown type, or a malformed frame closes the uplink with 4402, and then every client session of that node with 4404.

**Node side.** A node that receives an OPEN for a sid it already holds treats it as a protocol error and closes the uplink with 4402. A node holds at most 512 sessions per uplink; one OPEN past that is answered with CLOSE 4429 at once, and an OPEN the node's accept queue (512 entries) cannot take is answered with CLOSE 4429 too. A protocol error in any frame closes the uplink with 4402.

### Webhook messages on the uplink

Only the Rust relay and daemon speak this (`crates/goat2-pen-proto/src/webhook.rs` has every message). A relay without a webhook listener, a Go relay and a Go node never send or see a type 4 frame.

1. After authenticating an uplink, a relay with a webhook listener sends the text `cap:1:webhook-ingress`. A node that does not know it ignores it.
2. While a host is attached to the node (op `webhook.attach`), the node answers with a type 4 frame `{"t":"ready","ready":true}`, and with `false` when the host leaves. The relay answers `welcome` (account id, public host, largest body) or `not_entitled`. Webhooks need a live entitlement for the node's own uplink, checked again for every request and delivery.
3. From then on the relay may send `deliver` and the node `ack` and `request`. The frame's sid is the correlation id: the relay numbers deliveries, the node numbers requests, and an answer repeats the number. A node's frame carries at most 16 KiB of JSON, and at most 64 of its requests may be unanswered.

A malformed type 4 frame closes the uplink with 4402. The node acknowledges the uplink's bytes right after every type 4 frame, whatever the 64 KiB step says. The relay has at most one delivery frame unacknowledged per uplink and leaves its bytes out of the client sessions' window.

### Client sessions

When a client socket arrives:

- If the node has no authenticated uplink, the relay closes the socket at once with 4404.
- If metering refuses it (section "Relay metering"), it closes with 4430 or 4429.
- If the uplink cannot take the session's OPEN and a reserved CLOSE within its window, the relay closes it with 4429.
- Otherwise it sends OPEN to the node; the session is **pending** until the node sends its first DATA for it, then **active**.

While a session is pending, the client may send exactly one message of at most 4096 bytes (the handshake's message 1). A second message, or a longer one, ends the session with 4408. A session that stays pending for 10 s ends with 4408.

Per node, at most 128 sessions may be pending by default (`--max-pending-per-node`). When one more arrives, the relay ends one pending session with 4429: the oldest of the source address holding the most pending sessions (the new client's own address on a tie). At most 512 sessions may be active per node by default (`--max-active-per-node`); when the node answers a pending session while the active cap is full, the relay ends that session with 4429.

When the relay itself ends a session (a timeout, a window, a cap), it closes the client with that code and sends CLOSE with the same code to the node. When the node's uplink goes away, every client session of the node closes with 4404.

### Multiplexed tunnel (v2)

When enabled by the relay's feature switch, `GET /v2/tunnel/<nodeId>` (with optional `?channel=control`) upgrades a single client WebSocket that multiplexes multiple logical sessions to `<nodeId>` using the same 5-byte `type || sid || payload` frame format as the uplink (`OPEN`, `DATA`, `CLOSE`). When the feature switch is off, `/v2/tunnel/<nodeId>` answers HTTP 404.

- **Framing and SIDs.** The client chooses a non-zero 32-bit `clientSID` for each logical stream and opens it with `OPEN(clientSID)` (empty payload). The relay allocates a unique room `sid` on the node's uplink, translates `clientSID <-> sid` in both directions, and forwards `OPEN`/`DATA`/`CLOSE`. A `clientSID` of `0`, a duplicate `OPEN` for a live `clientSID`, a reserved/unknown frame type, or a malformed frame closes the tunnel with `4402` and sends `CLOSE` for every open stream to the node.
- **Text control.** `ping` resets the tunnel's idle timer and is answered with `pong`. `a:<total>` acknowledges cumulative binary bytes received on the tunnel socket (including 5-byte frame headers and `CLOSE` frames); a bad ack closes the tunnel with `4402`.
- **Per-stream rules.** Each logical stream obeys the same pending/active lifecycle, first-message limit (one message of at most 4096 bytes while pending), pending timeout (10 s), uplink fair-share window, monthly metering (`4430`), and post-auth per-account/per-node rate and byte quotas (`4429`, with session quota charged on active promotion when the node answers, not on anonymous pending opens). Ending one logical stream sends `CLOSE(clientSID, code)` on the tunnel and keeps the tunnel and its other streams alive.
- **Reservations and DoS bounds.** Admitting a logical stream reserves `OPEN`+`CLOSE` space on the uplink's outbound queue AND `CLOSE` space on the tunnel's own outbound queue against the global and per-source memory budgets and socket window headroom. Every tunnel `CLOSE` frame is emitted from its reservation (or unreserved when the client closes the stream). Each tunnel is bounded by a concurrent stream cap (default `max(512, active cap)`), a per-tunnel `OPEN` rate bucket (default 64/s, burst 128), and a per-tunnel rejected/evicted `OPEN` cap (default 16); exceeding these or exhausting tunnel queue budget closes the tunnel cleanly with `4429`.
- **Teardown.** When the node is offline or its uplink drops, the tunnel closes with `4404` and tears down all logical streams. When the tunnel disconnects or closes with a protocol or cap error (`4402`, `4408`, `4429`), the relay sends `CLOSE` to the node for every open logical stream and releases all timers, mappings, and reservations.

### Acknowledgements and windows

Every receiver acknowledges the binary bytes it received on a socket: after each binary message, when its running total has grown by at least 64 KiB (65,536) since the last acknowledgement, it sends the text `a:<total>`, where `<total>` is the cumulative count of binary message bytes received on that socket (frame headers included on an uplink, and on an uplink the 32-byte challenge counts too). The decimal has no sign, no leading zeros (`a:0` is valid) and is at most 2^53-1. An acknowledgement that is malformed, smaller than the previous one, or larger than what the relay has sent closes the socket with 4402. Vectors: `relay.json` "acks".

The relay keeps, per socket, the bytes sent and the bytes acknowledged:

- **Toward a client**: when unacknowledged bytes plus a new message would pass 4 MiB (the socket window), the relay ends that session with 4408.
- **Toward an uplink**: the same 4 MiB window applies to the uplink as a whole, shared fairly. A session whose own unacknowledged frames are at most 16 KiB (a "light" session) may use the whole window; a heavier one may use at most `max(16 KiB, 4 MiB - 16 KiB × max(1, sessions - 1))`. Data that does not fit ends only its own session, with 4408. OPEN and CLOSE frames have 64 KiB of headroom past the window, and every admitted session reserves room for its CLOSE so a CLOSE always fits.

The node and clients send `ping` every 30 s. The relay ends a socket that sent no `ping` for 90 s with 4408 (on the relay only a ping resets this timer, not data).

### Relay limits

| Limit | Value | Effect |
|---|---|---|
| Message size | 1 MiB | 1009 |
| Unauthenticated uplink message | 96 bytes | 4403 |
| Authentication | 10 s from upgrade | 4403 |
| Pending session | 10 s | 4408 |
| First client message while pending | one message, at most 4096 bytes | 4408 |
| Idle socket (no ping) | 90 s | 4408 |
| One write | 10 s | the socket is dropped |
| Closing handshake | 5 s | the socket is dropped |
| Pending sessions per node | 128 | one ends 4429 |
| Active sessions per node | 512 | the answered one ends 4429 |
| Socket window | 4 MiB unacknowledged | 4408 |
| Light session share | 16 KiB | fair share above |
| Uplink headroom for OPEN/CLOSE | 64 KiB | new client 4429 |
| OPEN/CLOSE frames queued per uplink | 256 KiB | new client 4429 |
| Sockets in all | 4096 | HTTP 429, or the TCP connection is closed at accept |
| Sockets per source (IPv4 address, or IPv6 /64) | 1024 | same |
| Unauthenticated uplinks per nodeId | 4 | the oldest ends 4429 |
| Memory of queued messages, all sockets | 192 MiB | the session that would hold it ends 4408 |
| Memory of queued messages, one source | 16 MiB | same |
| Memory of large messages being read | 32 MiB in all, one eighth per source | 4408 |
| Pongs queued behind a slow write | 8 | further pings get no pong until it drains |
| Request headers | 8 KiB | |
| Kernel send and receive buffer per TCP connection | 64 KiB | |

An operator can change the socket, per-node, tunnel, and memory caps (`--max-sockets`, `--max-per-ip`, `--max-unauth-per-node`, `--max-active-per-node`, `--max-pending-per-node`, `--enable-v2-tunnel`, `--max-queued-mib`, `--max-queued-per-source-mib`). The timeouts are fixed in `goat2-pen relay serve`.

### Node side of the uplink

- The node keeps one uplink per relay in its list (section "Several relays"). All uplinks feed one accept queue.
- After authentication the node sends `ping` at once and then every 30 s, and measures the round trip to `pong`. If the relay sends nothing at all for 60 s (two ping intervals), the node drops the socket and reconnects.
- Reconnects back off from 0.5 s, doubling to 30 s, each delay drawn uniformly from the upper half of the current step; a connection that lasted more than 10 s resets the backoff.
- An uplink closed with 4409 (replaced) waits before it dials again: 10 s, doubling to 60 s, each delay drawn uniformly from the upper half of the current step; the step goes back to 10 s only after an uplink lasted 120 s before it was replaced. While it waits its state reads `replaced`. A node that a stale socket or a brief overlap replaced so comes back by itself, and two nodes that share an identity take turns at most about once a minute each instead of fighting. A `reconnect` op, `goat2-pen up` and a wake redial (below) end the wait at once.
- Every 5 s the node compares the wall clock with a clock that stops during sleep. When the wall clock ran more than 10 s ahead, the machine slept: every uplink is redialed at once, without backoff.
- A relay that checks entitlements closes an uplink with 4403 when its token expires, so after a routine entitlement refresh (relaying allowed before and after) the node moves its uplinks to the new token. An uplink whose relay offered the renewal (section "Entitlement renewal on the uplink") renews in place. The others are replaced one relay at a time, in configured order, about 3 s apart, make-before-break: a second uplink to the same relay dials with the new token while the old one keeps serving, and the old one is retired once the relay took the new one (its first `pong`, or the 4409 the relay sends the old socket). The relay therefore always has an authenticated uplink for the node; the sessions it carried on a replaced uplink end as for any replacement. A replacement the relay took after the node had given it up (its answer arrived late) evicts the live uplink: the node then dials again at once instead of waiting out the 4409 backoff. An uplink that is not up dials with the new token at once, and a refresh that turns relaying on or off redials every uplink at once. An uplink the relay closes with 4403 asks for a fresh token before it dials again, and a wake from sleep wakes the refresh too. Uplinks send a stored `relayAllowed: false` token intact so the relay can refuse it; with the anonymous gate on, such a node holds no uplinks. `GOAT2_PEN_STRICT_RELAY_ENTITLEMENT` (or the Dev channel equivalent) also requires a relay-allowing entitlement for uplinks and defaults off; direct and LAN paths are unaffected.
- Whatever ends an uplink, client or tunnel socket (a close frame, a cancelled read, a connection the network cut without a close), its connection is closed when its reader ends: a read error alone does not release the connection.
- When an uplink drops, every session it carried ends with 4404 locally.

### Relay traffic log

A relay may write JSON lines about traffic for operators (`goat2-pen relay serve` with `--traffic-nodes`). They carry the first 8 characters of a nodeId, byte counts and times (RFC 3339, UTC), never addresses or contents: a `session` line per answered session of a listed node (`node`, `toNode`, `fromNode`, `ms`, `end` (who ended it: `client`, `node`, `uplink` or `relay`), `code`, `at`), `node` totals per listed node and `relay` totals, every 10 minutes when something changed, and `control-over` lines (section "Relay metering"). Session lines are limited to a burst of 120 and one per second; dropped lines are counted. Nothing in this log is part of the client or node protocol.

## Sessions

A session is a Noise handshake between an **initiator** (the dialer) and a **responder** (the node it dialed), run over one relay session or one direct-listener socket, followed by the record layer.

### Noise parameters

| Kind byte | Use | Noise protocol |
|---|---|---|
| `0x01` | member and client sessions | `Noise_IK_25519_ChaChaPoly_BLAKE2s` |
| `0x03` | joins and service pairings | `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` |
| `0x04` | account sessions | `Noise_IK_25519_ChaChaPoly_BLAKE2s` |

Any other first byte is refused (4400).

**Prologue**: `P + "/1" || responderNodeId || kind`, that is `goat2-pen/1` followed by the 26 ASCII characters of the responder's nodeId and then the kind byte. Both sides use the responder's nodeId. The kind is therefore authenticated by the handshake.

The initiator must know the responder's `noisePub` beforehand (from the mesh view, an invite token, or a pairing code); IK sends the initiator's static key encrypted in message 1.

### Messages

1. **Message 1** (initiator to responder): `kind || noiseMessage1`. Its payload is the handshake payload below. The whole message is at most 4096 bytes.
2. **Message 2** (responder to initiator): `noiseMessage2` with no kind byte. Its payload is exactly the 8 bytes `{"v":1}` followed by LF. An initiator that cannot decrypt message 2, or finds any other payload, closes with 4400. The one exception is an explained refusal (below), which only an initiator that asked for it accepts.
3. **Key confirmation** (initiator to responder): the first transport record, with an empty plaintext (16 bytes on the wire: the tag alone). A responder that reads a non-empty first record closes with 4400.

A session that negotiated the hybrid key exchange (v1.14, section "Hybrid key exchange") puts one record before the key confirmation: the KEM ciphertext as classical record 0, then the key confirmation as hybrid record 0.

The responder decides admission (section "Admission") after decrypting message 1 and before sending message 2. A refusal closes the link without sending message 2, with 4401 unless the decision names another code. The responder considers the session open only after the key confirmation, so an initiator that ran message 1 and 2 on several paths can confirm one and close the others (with 1000) without the responder ever opening a stream on them (section "Several relays").

**Explained refusal (v1.8).** A kind `0x01` initiator may add `"refusal":1` to its payload. When such an initiator is refused for a reason the responder explains, the responder sends message 2 with the payload `{"v":1,"refused":<reason>}` LF (that exact form) and then closes with 4401; the initiator reads it as the responder's refusal with that reason, sends nothing more, and counts it as a 4401. The reasons are `unlisted` (definite: the program no longer lists this key) and, from v1.15, `unregistered` (passing: the node holds no `goat2` registration right now), both in section "Service clients". An initiator treats a reason it does not know as a plain 4401. Every other refusal, and every refusal of an initiator that did not ask, closes before message 2 as above. Message 2 verifies against the responder's static key, so unlike a close code a relay or a direct path cannot forge it. A responder older than v1.8 ignores the member and refuses before message 2; an initiator older than v1.8 never asks.

Each side bounds the handshake by 10 s from its start; past it, it closes with 4408. A responder that cannot read message 1 (bad Noise message, payload not one JSON line, `v` not 1) closes with 4400.

The **handshake hash** `h` (Noise's channel binding after message 2) is equal at both ends and is used for pairing codes (section "Service invites").

### Handshake payload

Message 1's payload is one JSON line of at most 2048 bytes including the LF:

| Member | Type | When |
|---|---|---|
| `v` | number | always 1 |
| `stream` | string | `tcp`, `mesh`, `service`, `join`, `service-pair`, `account`, `addrs` (v1.5) or `join-code` (v1.10) |
| `port` | number | `tcp`: the TCP port on the responder's loopback, 1 to 65535 |
| `invite` | string | `join`: the invite id; `service-pair`: the service invite id |
| `name` | string | `join`, `join-code` and `account`: the joiner's node name; `service` and `service-pair`: the service name |
| `pq` | string | v1.14: `mlkem768` offers the hybrid key exchange (section "Hybrid key exchange") |

Members are emitted in the order above; members that do not apply are omitted. A receiver ignores unknown members, so a responder older than v1.14 reads an offer as an ordinary payload. Examples: `{"v":1,"stream":"tcp","port":22}`, `{"v":1,"stream":"join","invite":"MMv8Icxx-3wWxIZs","name":"joiner"}`, `{"v":1,"stream":"service-pair","invite":"-nMrEBPbKHmbCL6Q","name":"goat"}`, `{"v":1,"stream":"addrs"}`.

### Derived values

| Value | Definition |
|---|---|
| Join invite id | `b64(SHA-256(P + "/1 invite" || secret)[0..12])`, 16 characters |
| Join psk | `HKDF-SHA256(ikm = secret, salt = empty, info = P + "/1 join psk" || inviterNodeId || inviterNoisePub, L = 32)` |
| Service invite id | `b64(SHA-256(P + "/1 service invite" || S)[0..12])`, 16 characters |
| Service psk | `HKDF-SHA256(ikm = S, salt = empty, info = P + "/1 service psk" || nodeId || noisePub || serviceName, L = 32)` |
| Pairing SAS | `SHA-256("goat-pair/1 sas" || h)`, 32 bytes |
| Pairing code | `(first 8 bytes of SAS as u64 big-endian) mod 1,000,000`, six decimal digits with leading zeros |

nodeId and names enter these as ASCII, keys as their 32 raw bytes. The psk of a kind `0x03` handshake is placed at position 2 (IKpsk2). Vectors: `session.json` (IK and IKpsk2 transcripts with fixed ephemerals, join psk, invite id), `servicepair.json` (service invite id, psk, transcript, SAS, code, and code examples: SAS prefix `ffffffffffffffff` gives `551615`).

### Hybrid key exchange (v1.14)

Every session kind may add ML-KEM-768 (FIPS 203) to the X25519 handshake, so that recorded traffic stays secret unless both X25519 and ML-KEM-768 are broken. Authentication is unchanged: it still rests on the X25519 static keys (and, for kind `0x03`, the psk).

1. **Offer.** The initiator adds `"pq":"mlkem768"` as the last member of message 1's payload. It leaves the offer out when the payload with it would exceed 2048 bytes, the payload limit of responders older than v1.14.
2. **Accept.** A responder that supports it generates a fresh ML-KEM-768 key pair for this handshake and answers message 2 with `{"v":1,"pq":<b64 of the 1184-byte encapsulation key>}` LF. When message 1 offered `"rekey":65536`, that object also contains `"rekey":65536`. An initiator that did not offer `pq` gets `{"v":1}` LF, or `{"v":1,"rekey":65536}` LF when that was the only offer. An initiator that offered `pq` checks the key (the ML-KEM-768 encapsulation key check); anything else closes 4400 like any bad message 2. An initiator that did not offer `pq` reads a `pq` acceptance as a bad message 2.
3. **Encapsulate and confirm.** The initiator encapsulates to the key, getting the 32-byte shared secret `ss` and the 1088-byte ciphertext `ct`. It sends `ct` as record 0 of its classical cipher, then switches both directions to the hybrid keys and sends the key confirmation (empty plaintext) as record 0 of its hybrid cipher. The responder requires record 0 to be exactly 1088 bytes, decapsulates it, derives the same keys and requires the next record to be the empty confirmation under the hybrid cipher; anything else closes 4400. Both records are written only at confirmation, so a path a race aborts (section "Several relays") sends nothing after message 1.

**Hybrid keys.** With `k_i2r` and `k_r2i` the two cipher keys from Noise's `Split()` and `h` the handshake hash after message 2: `okm = HKDF-SHA256(ikm = ss || k_i2r || k_r2i, salt = h, info = P + "/1 pq mlkem768" || ct, L = 64)`. The initiator's direction uses `okm[0..32]` and the responder's `okm[32..64]`, both ChaCha20-Poly1305 with nonces from 0 and the record layer's REKEY rule. `h` covers the offer and the encapsulation key (both inside Noise payloads), and `ct` enters `info`. The handshake hash a pairing code is read from (section "Service invites") stays Noise's `h`: it binds both static keys and the encapsulation key but not `ct`, and pairing authenticates the static keys, which remain X25519.

**Policy.** The environment variable `GOAT2_PEN_PQ` (`GOAT2_DEV_PEN_PQ` in a Dev build) sets it for every session of the process. The flag --require-pq forces require the same way, even when the variable is unset, prefer, or off. `goat2-pen --require-pq up` passes that variable to the daemon it starts and writes a `pq-require` marker in the state directory. A later foreground or service start reads the marker when the variable is unset; an explicit value, including `off`, wins. The command does not change a daemon that is already running. Rolled out in two phases:

| Value | Initiator | Responder |
|---|---|---|
| unset, `prefer` or `on` (phase 1, default) | offers; hybrid when accepted, classical when the answer is `{"v":1}` | accepts an offer; classical for an initiator that does not offer |
| `require` (phase 2) | offers; a classical answer closes 4400 | closes 4400 before message 2 and before admission when message 1 has no offer |
| `off` (rollback) | never offers | ignores offers |

Any other value is read as `require` and reported on standard error. The require refusal uses 4400, not 4401, because a phone may read a node's 4401 as "this key is no longer listed". An initiator's refusal of a classical answer counts as a bad message 2, so a race goes on to its other paths. Phones run `prefer`. A node set to `require` refuses every peer older than v1.14, including the browser client, which does not offer; switch to it only once every peer runs v1.14.

**Downgrade.** The offer is inside message 1's encrypted payload and the acceptance inside message 2's, both in `h`, so a relay or path that strips or edits either breaks the handshake (4400 at both ends), and an edited `ct` or confirmation breaks the hybrid confirmation (4400). Under `prefer` a classical message 2 that verifies is accepted: it is what a node older than v1.14 or one set to `off` sends, and also what an attacker able to forge the node's X25519 static key would send. `require` closes that gap.


### Record layer

After the handshake each direction is a Noise transport cipher (ChaCha20-Poly1305, nonce counting from 0, no associated data), or, after a hybrid key exchange, that direction's hybrid cipher from its record 0. Every relay or direct-listener message carries exactly one record. A record's plaintext is at most 65,519 bytes, so its ciphertext is at most 65,535. The key confirmation is record 0 of the initiator's direction.

After a record is encrypted or decrypted, if the direction's next nonce is a multiple of that session's rekey interval, that direction's cipher is rekeyed with Noise `REKEY()`; the nonce keeps counting. The interval is 65536 when message 1 offered rekey 65536 and message 2 echoed it, and 2^20 when the field was absent, which keeps a legacy peer's message 2 byte for byte. Any other rekey value closes 4400. A record that fails to decrypt closes the session with 4400.

### Receive queue

A link buffers received messages that the session has not consumed yet. Until the handshake confirms, the buffer holds at most 1 MiB; once confirmed it may hold 16 MiB, except kind `0x04` sessions, which accept any initiator key and keep 1 MiB. A message that does not fit closes the session with 4408.

### Dev builds

A Dev build signs and derives with `goat2-dev-pen` in place of `goat2-pen` everywhere P appears (the tables under "Conventions"). Its handshakes therefore never complete with a release node, its records and cards never verify there, its invite tokens use the `goat2devpen1_` prefix that a release node refuses, and its service proofs differ. The login proofs and assertions, the pairing SAS label and the relay challenge prefix are the same in both channels.

## Streams

Inside a `tcp`, `service` or `service-pair` session the records carry a byte stream in both directions (an `addrs` session carries one answer record instead, section "Direct listener"). Each record's first byte is its type:

| Type | Record | Rule |
|---|---|---|
| `0x00` | DATA | the rest of the record is stream bytes, 0 to 65,518 of them |
| `0x01` | FIN | exactly 1 byte: this direction has ended |
| `0x02` | CREDIT | exactly 5 bytes: `0x02 || u32 little-endian`, bytes the receiver consumed |

Flow control is per direction. A sender may have at most 512 KiB (524,288 bytes) of DATA payload not yet credited. A receiver sends a CREDIT for what it has written onward once it has consumed at least 64 KiB since its last CREDIT, and one last CREDIT for the remainder when its peer's stream ends (best effort). A side keeps reading CREDITs after it sent its own FIN.

The stream ends cleanly when both sides have sent FIN and the peer's bytes have all been written onward; the side then closes the session with 1000. Protocol errors close with 4400:

- an empty record, or an unknown type;
- a FIN with any byte after the type, a second FIN, or DATA after FIN;
- a CREDIT that is not exactly 5 bytes, or that credits more than is in flight.

A peer whose DATA would pass the 512 KiB window closes the session with 4408. Any other failure (a local write error, a dropped link) closes it with the code it carries, or 4404 when it carries none. Vectors: `stream.json` (records and nine refusal cases).

**tcp streams.** The responder connects to `127.0.0.1:<port>` within 10 s; when it cannot, it closes the session with 4404. When the session fails before the peer's FIN arrived, the responder resets the local TCP connection, so the local service never takes a cut stream for a complete one.

## Admission

The responder decides after message 1 from the kind, the initiator's static key and the payload. A refusal is 4401 unless noted.

| Kind | Stream | Admitted when | psk |
|---|---|---|---|
| `0x01` | `tcp` | the key is a current member's `noisePub` and `port` is 1..65535 | none |
| `0x01` | `mesh` | the key is a current member's | none |
| `0x01` | `service` | the key is a current member's and `name` is a valid service name; or, for a key that is not a member, the rules of "Service clients" | none |
| `0x01` | `addrs` | the current `goat2` registration lists the key, the key is neither a member nor a revoked member, and a phone slot is free (no free slot: 4429, section "Phone slots"; section "Direct listener", direct addresses; v1.5) | none |
| `0x03` | `join` | the invite named by `invite` is live and, if bound, its subject's `noisePub` is the key (section "Bound invites") | join psk of the invite's secret |
| `0x03` | `service-pair` | the rules of "Service invites" | the invite's psk |
| `0x04` | `account` | `name` is a valid node name, the key is not a listed service client of any registration, and an account slot is free (section "Account join") | none |

Anything else is refused. After the key confirmation, a `tcp`, `mesh` or member `service` session is kept only if its key is still a member at that moment (else 4401). Whenever the view changes, every open member session whose key is no longer a member is closed with 4401, with one exception: a `mesh` session whose own sync carried the revoke of its peer stays open until its `done` is sent, so the peer learns its push was taken.

## Close codes

| Code | Meaning | Sent by |
|---|---|---|
| 1000 | normal end; also every losing path of a race | anyone |
| 1003 | a text message other than `ping` or an acknowledgement | relay, direct listener |
| 1006 | (local only) the socket dropped without a close; a relay forwards it in a CLOSE frame when a client's socket drops | |
| 1009 | a message over 1 MiB | relay |
| 4400 | cryptographic or framing failure: bad handshake message, bad record, bad stream record, bad mesh line, an empty message on a direct socket | node, initiator |
| 4401 | not admitted: refused at admission, no longer a member, invite unknown or used, a refused join or account request, a list or registration change ending a client | node |
| 4402 | relay protocol error: bad frame, bad acknowledgement, bad challenge | relay, node |
| 4403 | uplink authentication failed or timed out; a client or tunnel socket's entitlement refused (see below) | relay |
| 4404 | offline: no uplink for that node, the uplink went away, a session failure without a code, no program for a service, a local connection that cannot be made | relay, node |
| 4408 | timeout or overflow: pending, idle, handshake, window, receive queue, memory budget, a wait for an account joiner, a phone that stayed silent after the program closed its session (section "Phone slots") | relay, node |
| 4409 | uplink replaced by a newer one for the same node; a listed client's session replaced by its newer session (section "Phone slots") | relay, node |
| 4429 | busy: a relay or node cap (pending, active, sockets, session caps, phone slots, account slots, service deliveries, metering account table) | relay, node |
| 4430 | the account's monthly metered allowance is used up (section "Relay metering") | relay |
| 4507 | a mesh sync's records could not be kept (the state folder cannot be written) | node |
| 4508 | a mesh sync brought a record the member refused for its record cap | node |
| 4509 | a mesh sync between a shared-epoch mesh and a peer that does not announce it | node |

Close codes travel outside Noise. A code seen on a direct-listener socket is never taken as the node's own answer (section "Direct listener").

**A relay's own refusal is not the node's.** A relay forwards a node's close with the code alone. When it refuses a client or tunnel socket itself at the upgrade (an entitlement that is missing where one is required, invalid, or turns relaying off without granting onboarding, or an entitlement it has no verifier for), it closes with a code and a reason text. Relays send that refusal as 4401; a client reads a 4401 that carries a reason as 4403, so a race goes on to its other relays and no caller takes it for the node's "not admitted" (issue #4252: an approved joiner whose entitlement one of its relays refused read that as "not approved yet" forever).

## Mesh

A mesh is a set of signed records that its members exchange. Each node replays the records it holds into a **view**: who is a member, their names, keys, host keys and addresses, the account binding, lock mode and owner metadata. There is no server; members converge by syncing record sets with each other.

### Records

**Wire form.** A record is `{"body":"<b64 of the body bytes>","sig":"<b64 of 64 signature bytes>"}`. Exactly these two members, each once, are accepted. The body is the exact signed byte string: a JSON object of at most 2048 bytes, valid UTF-8.

**Signature.** `sig = Ed25519-sign(signer, P + "-mesh/1" || SHA-256(body))`, where the signer's key is the body's `by` member.

**Hash.** A record's hash is `b64(SHA-256(body))`, always 43 characters. Hashes name records in `prev` and in sync messages. Canonical order compares the raw 32-byte digests as unsigned bytes.

**Mesh id.** `meshId = b32(SHA-256(foundBody)[0..16])`, computed over the exact body bytes of the mesh's `found` record (26 characters).

**Body head.** Every body starts with these members, in this order:

| Member | Type | Rule |
|---|---|---|
| `v` | number | 1, or 2 for a mesh of the shared epoch (section "Shared epoch") |
| `mesh` | string | `"-"` in a `found` record, the mesh id in every other record |
| `type` | string | the record type |
| `by` | string | the signer's `signPub`, b64 |
| `n` | number | the signer's counter, at least 1 |
| `prev` | array of strings | hashes of earlier records; never `null` |
| `at` | number | the signer's clock when it signed, ms (informational) |

The type's own members follow (section "Mesh records"). Signers emit exactly this order with no whitespace; verifiers do not depend on member order, but they hash and verify the bytes as received.

**Checks every record passes** (contract of `Record.Verify`):

1. Body at most 2048 bytes and valid UTF-8; signature 64 bytes.
2. Member names: a duplicate name, or a name that differs from a known name only by letter case, makes the record invalid. Known names are `v mesh type by n prev at card subjects compromised subject name keys user addrs loginUrl loginKey sub accountId provider on via email assertion ownerName avatar lamport updatedAt`.
3. `v` is 1 or 2, `n` is at least 1, `prev` is present, every `prev` entry is a valid 43-character hash, and no entry repeats.
4. A `found` has `mesh` `"-"`, an empty `prev` and `n` 1. Any other record has a `mesh` other than `"-"` and 1 to 64 `prev` entries.
5. The signature verifies under `by`.

**Opaque records.** A record whose `type` is not one of the nine types below, or whose body has a member name this version does not know, is **opaque**: it is accepted if it passes the checks above (its type must be non-empty and not `found`, its mesh not `"-"` or empty, `prev` 1 to 64 entries), stored and forwarded, and has no effect on the view. A `found` is never opaque, since the mesh id hashes it. Opaque records still occupy their signer's counter (section "Counters, prev and forks").

**Typed records** are decoded strictly: the body may carry only the head and the members of its own type, and members of two types make it invalid. The decoder treats a member that is present with value `null` as present (an `"addrs":null` in another type's body is a mixed body).

**Cards.** `found` and `admit` records embed a member card, signed by the member it introduces: `{"body":"<b64>","sig":"<b64>"}`, where the card body is at most 2048 bytes:

| Member | Rule |
|---|---|
| `v` | 1 |
| `mesh` | the mesh id, or `"-"` in a founder's card |
| `inviter` | the nodeId of the member who offered the join, or `"-"` in a founder's card |
| `nonce` | 16 random bytes, b64 (the inviter's offer nonce) |
| `nodeId` | must equal `nodeId(signPub)` |
| `signPub`, `noisePub` | the member's keys, b64 of 32 bytes |
| `name` | a valid node name |

The card signature is `Ed25519-sign(member, P + "-mesh/1 card" || SHA-256(cardBody))` under the card's own `signPub`. A card body may carry unknown members (they are ignored), but not duplicates or case variants of known names. `mesh.json` has a founder card and its found record with their exact bytes.

### Mesh records

| Type | Members after the head | Rules | Effect in the view |
|---|---|---|---|
| `found` | `card` | card `mesh` and `inviter` are `"-"`; card `signPub` is `by` | the signer becomes the first member |
| `admit` | `card`, optionally `via`, `email`, `assertion` | card `mesh` is this mesh; card `inviter` is `nodeId(by)`. With `via`: `via` is `"google"`, `email` 1 to 254 bytes (`"-"` for an account without one), `assertion` a valid hash, all three present | the card's key becomes a member, admitted by the signer |
| `revoke` | `subjects`, `compromised` | 1 to 16 distinct keys (b64); `compromised` boolean, required | the subjects stop being members (section "View") |
| `name` | `subject`, `name` | a key and a valid node name | the subject member's name |
| `hostkeys` | `keys`, optionally `user` | 0 to 8 lines (`keys` present, may be empty), each 1 to 1024 bytes, no CR, LF or NUL, at least two space-separated fields, the first starting with `ssh-`, `ecdsa-` or `sk-`; `user` matches `[a-z_][a-z0-9_.-]{0,31}` | the signer's SSH host keys and login name |
| `account` | `loginUrl`, `loginKey`, `sub`, optionally `accountId`, `provider`; or `sub` alone as `null` | `sub` a string of 1 to 255 bytes; `loginUrl` at most 256 bytes, `https` (or `http` to a loopback host), no path beyond `/`, no query, fragment or user info; `loginKey` is `{"kid","pub"}` with `kid = Kid(pub)` (section "Login service"); optional `accountId` (canonical 1 to 128 ASCII chars `[A-Za-z0-9][A-Za-z0-9._:-]*`, no `..`, never `null`) and `provider` (one of `google`, `github`, or `apple`, never `null`). `{"sub":null}` with no other type member unbinds | the mesh's account binding |
| `lock` | `on` | boolean | lock mode |
| `addrs` | `addrs` | a list (never `null`) of 0 to 8 distinct canonical `ip:port` texts (section "Direct listener") | the signer's direct addresses |
| `owner` | `ownerName`, optionally `accountId`, `avatar`, `lamport`, `updatedAt` | Pen 2 (`v: 2`, shared-epoch) only; `ownerName` 1 to 64 Unicode characters (runes), valid UTF-8, not empty or whitespace-only, no ASCII/Unicode control (`Cc`), format (`Cf`), or line/paragraph separator (`Zl`, `Zp`) characters; optional `accountId` 1 to 255 bytes UTF-8, non-empty, no whitespace, control (`Cc`), format (`Cf`), or separator (`Zl`, `Zp`) characters (never `null` or `""`); optional `avatar` up to 512 bytes UTF-8 (never `null` or `""`), either a safe `https://` URL (non-empty hostname, no userinfo, no whitespace/control/`Cf`/`Zl`/`Zp`) or a non-URI token/emoji (1 to 64 runes, no `:`, `/`, `\`, whitespace, control/`Zl`/`Zp`, and no `Cf` except ZWJ U+200D, with at least one visible rune other than ZWJ/U+FE0F); `lamport` integer >= 1; `updatedAt` integer >= 0 (Unix ms) | the mesh's owner metadata |

Signers emit a hostkeys record as `"keys":[...]` with `"user"` only when set, an addrs record always with its list, an admit with `via`/`email`/`assertion` only for Google admits, and an unbind as exactly `"sub":null`. A signer refuses to sign an `email` or `sub` containing a C0 control character or DEL; records signed by older nodes with such text are still accepted.

**Who signs what.** A node signs a `found` when it starts a mesh, an `admit` when it serves a join or an account join (or a member approves a queued request), a `revoke` for `goat2-pen revoke` and for its own leave (subject: its own key), a `name` for itself when renamed, a `hostkeys` when its local sshd keys or login user change (checked hourly), an `addrs` when its stable addresses change (checked hourly and when it joins another mesh), `account` and `lock` records on request (section "Accounts"), and an `owner` record for an initial `--owner <name>` on mesh founding or subsequent owner updates on Pen 2 shared-epoch meshes.

### Counters, prev and forks

Each signer numbers its records 1, 2, 3 and so on with `n`. When a node signs, `n` is one more than the larger of its last own counter and the highest `n` it holds from itself.

`prev` names the current **heads** of the signer's record set (stored records that no stored record names in its `prev`), sorted. When there are more heads than the limit, the signer keeps one head that descends from its own latest record and fills up with the others. Limits: 64 heads normally, 8 for an admit via Google (so the body stays under 2048 bytes), 8 in a shared-epoch mesh (see there).

**Chain rule.** During replay a record with `n > 1` takes effect only if a record of the same signer with `n - 1` is in its past (reachable through `prev`). In a shared-epoch mesh it must be named directly in `prev`, or, when the set holds no record of that signer with `n - 1`, some hash named in `prev` must be a bare hash (section "Shared epoch").

**Forks.** Two records with the same signer and `n` are a fork: only the first in canonical order is considered; the other has no effect (it is still stored and forwarded).

### Storing records

A node holds one record set per mesh (`mesh.json` in its state folder) and merges records it receives:

1. Records that fail verification, or that do not belong to the mesh, are dropped. A `found` belongs when its mesh id is the mesh's id; any other record when its `mesh` is the mesh id. Once the node holds the mesh's `found`, a record must also carry the same `v` as that `found`.
2. A record whose `prev` entries are all held is stored only if its signer is **introduced** in its past: a `found` or `admit` whose card key is the signer is among its ancestors (a `found` introduces its own signer). A `revoke` is stored only if each of its subjects is introduced in the past named by its `prev`.
3. A record whose `prev` is incomplete waits in a **pool** of at most 256 records, at most 16 per signer; past those caps the oldest (of that signer, or overall) is dropped. The pool lives in memory only. A node never pools its own records. Pooled records are stored as soon as their `prev` arrives, in arrival order.
4. Caps: a set holds at most 4096 records; records other than revokes stop at 3840, so a full set can still revoke. A record over the cap is refused (section "Mesh sync": 4508). A node's own saved set reloads whole, without the caps.

The saved file lists records in canonical order; the pool is not saved.

### View

The view is a function of the record set alone. **Canonical order** is Kahn's topological order over `prev` edges: start with the records whose held parents are all placed, always taking the ready record with the smallest raw SHA-256 next. A record whose `prev` names a hash that is neither held nor bare is left out, with all its descendants. `mesh.json` ("view") has a replay example with a fork and a cascading compromised revoke.

Replay walks the records in canonical order, skipping forks, records that break the chain rule and opaque records:

- **found**: takes effect only if its mesh id is this mesh's and the view has no member yet. The card's key becomes a member (name from the card, `since` = `at`) and the card nonce is used.
- Every other record takes effect only if its signer is a current member at that point.
- **admit**: the card's key becomes a member unless it is revoked, its card nonce was already used, it is already a member, or its `noisePub` or nodeId equals a current member's. A Google admit also records `via` and `email` on the member (no email when it is `"-"`). The signer is remembered as the admitter.
- **revoke**: each subject stops being a member and is listed as revoked (keeping its last member entry; a key that never was a member is listed with its nodeId alone). With `compromised: true` the revocation cascades: every key the subject admitted during replay is revoked too, recursively, and all of these keys are marked compromised.
- **name**: renames the subject if it is a current member.
- **hostkeys**: replaces the signer's host keys and login user (absent `user` clears it).
- **addrs**: the signer's addrs record with the highest `n` wins, whatever order replay meets them in.
- **account**, **lock** and (only when `v` is 2) **owner** records are collected.

After the walk:

- **Account binding**: the last collected `account` record (in canonical order) whose signer is not marked compromised; `{"sub":null}` means unbound.
- **Lock mode**: locked (fail-closed) by default; unlocked only when a `lock` record with `on: false` by a signer not marked compromised has every effective `lock` record with `on: true` in its past. A compromised signer's lock-on records keep their effect; only its unlocks are dropped.
- **Owner**: the winning effective `owner` record (only when `v` is 2) whose signer is not marked compromised, chosen by highest `(lamport, updatedAt, signerNodeId)` where `signerNodeId = nodeId(by)` (with signer counter `n`, then raw SHA-256 hash as final total-order fallback if one signer produced two records with the same tuple).

### Shared epoch

A mesh whose `found` record has `v: 2` is of the **shared epoch**: every record of it carries `v: 2`, and the mesh id differs from that of an otherwise identical version 1 mesh because the found body differs. `goat2-pen up` and `goat2-pen login` found new meshes in this epoch. A node keeps such a mesh's records by **shares** instead of by the plain caps, so a mesh with many members cannot be filled by one of them:

| Constant | Value |
|---|---|
| Lineages | 16 (lineage 0 is the founder alone) |
| Founder's admits kept | 256 |
| Admits kept per lineage (signed by keys other than the founder) | 16 |
| Lock records kept per lineage | 16 |
| Other records kept per lineage | 144 |
| Revoke places per lineage | 56 |

**Introductions.** The founder (the `found` record's signer) has lineage 0, depth 0. The founder's admits are ordered by `n`, then by raw hash, and the first 256 are kept; each introduces its card key at depth 1, in lineage `1 + (u16 big-endian of SHA-256(cardNonce)[0..2]) mod 15`, where the card nonce is hashed as its b64 text. Then, depth by depth (2, 3, …), the admits signed by keys introduced at the previous depth are taken in raw hash order and kept while their signer's lineage has used fewer than 16 admit places; a kept admit introduces its card key (if not yet introduced) at that depth, in its signer's lineage. A key's introduction is its admit at the shallowest depth, the smallest hash first. Introductions read no record's past.

**Kept set.** Of the records whose signer is introduced:

- **Owner singleton compaction**: at most one `owner` record (the winning effective, non-compromised one under `(lamport, updatedAt, signerNodeId)`) is kept across the mesh, preserving its exact signed `body` and `sig` bytes for signature verifiability. It occupies 1 slot of its signer lineage's 144-record ordinary share (`ShareOrdinary`), so that lineage keeps at most 143 other ordinary records plus the winning `owner` record (144 total), and all other lineages keep up to 144 ordinary records. Superseded `owner` records are compacted out and any `prev` references to them become bare hashes.
- per lineage, the 16 smallest-hash `lock` records and the remaining slots of its 144-record ordinary share (143 for the winning `owner` record's lineage, 144 for all other lineages) filled by the smallest-hash records of every other type except `owner` (opaque admits included);
- for revokes, per (subject, signer's lineage, compromised flag) the smallest-hash revoke, then per lineage the 56 smallest of those.

The found record and the kept admits are kept too. The kept set depends only on the mesh id and the candidate records, so nodes that exchanged their records keep the same set whatever the arrival order. Records of signers not yet introduced wait in the pool; records left out of a share are dropped. Hashes that kept records name in `prev` without holding their record are **bare**: they count as present for canonical order but hold no record and no past. The full shared set stays under 4096 records (16 × 232 + 256 + 1).

**Signing in a shared mesh.** `prev` holds at most 8 heads, always names the signer's own previous record directly (even if a share dropped it), and also names the signer's admission record (the `found` or `admit` that made it a member).

**Sync.** A node holding a shared-epoch set announces `"pen":"2.0"` (section "Mesh sync") and closes with 4509 a sync whose peer announces anything else.

### Mesh sync

Mesh sync runs over a kind `0x01` session with `{"v":1,"stream":"mesh"}`, between two members, both of which must be members in the responder's view at admission.

**Lines.** Mesh, join and account sessions exchange JSON lines (each line one JSON object plus LF). A line is at most 256 KiB and is split into records of at most 65,519 bytes; a reader reassembles them. Every line has a `t` member. A line that is too long, is not JSON, has no `t`, has more than 4096 `have` entries or more than 64 records closes the session with 4400. The members a line may carry:

| Member | In |
|---|---|
| `t` | every line |
| `pen` | `hello`: the version the sender announces |
| `have` | `hello`: the hashes the sender holds |
| `records` | `records`: up to 64 records in wire form |
| `mesh`, `inviter`, `nonce` | `offer`; `mesh` also in a join's `done` |
| `card` | `card` |
| `reason`, `notMember` | `refused` |
| `assertion` | `assertion`, `check`: the login assertion in its wire form |
| `id`, `member` | `queued` |

**Exchange.** Each side sends `{"t":"hello","pen":<version>,"have":[...]}` at once.

- The **initiator**, on the responder's hello, sends the records the responder lacks (all its records whose hash is not in the responder's `have`, in canonical order, 64 per `records` line), then `{"t":"done"}`. It merges every `records` line it receives. It returns when the responder's `done` arrives.
- The **responder**, on the initiator's hello, sends the records the initiator lacks. It merges every `records` line. On the initiator's `done` it saves its set, then sends its own `done`. Its `done` therefore tells the initiator that its records were stored.

A second `hello`, a `done` before a `hello` (responder), or a `done` before this side sent its own (initiator) closes with 4400. Other `t` values are ignored. A session that carries more than 4352 records in all (4096 + 256) closes with 4400. If the received records cannot be saved, the receiver closes with 4507 (and the sender does not count them as taken); a record refused for the record cap closes it with 4508. The responder bounds a mesh session by 2 minutes (then 4408), and closes it after its `done` with 1000, or with 4401 if the initiator is no longer a member.

**Versions announced.** A node announces `"1.1"`; a node whose set is of the shared epoch announces `"2.0"`; a node with an empty set (it is joining) announces `"2.0"` too, so a shared-epoch member serves it. A node of version 1.0 sends no `pen` member. Each node keeps what every member last announced (by `noisePub`), which gates account and lock records (section "Accounts").

**When nodes sync.** A node pushes (initiates a sync) to every other member with bounded concurrency (default 8 in flight) on demand, whenever one of its uplinks authenticates (a renewed uplink that replaces a live one, section "Node side of the uplink", pushes only to the members whose last push was not taken or is older than the current record set; the old uplink counts as live only when it received its 4409 within 2 s after the relay took the new one and, if it was asked to renew in band, answered; after uplinks renewed in band the node pushes once to the same members, so a member that missed a push gets it at the signer's next renewal at the latest, if it is reachable then), after it signs a record, and when it admits a member; periodic background sync (`SyncEvery`) is disabled by default and jittered by +/- 25% when explicitly configured. Each push to a member is bounded by 30 s; a member that cannot be reached is shown offline. A dashboard that is being polled refreshes presence at most every 30 s with pushes bounded by 15 s.

### Invite tokens

An invite lets one machine join a mesh through the member that made it.

**Token.** `token = prefix || b64(version || signPub || noisePub || secret || relays)`: the prefix is `goat2pen1_` (`goat2devpen1_` in a Dev build); `signPub` and `noisePub` are the inviter's (32 bytes each); `secret` is 32 random bytes; `relays` is the inviter's relay URL list. Version 1 (one byte `0x01`) carries exactly one relay URL as raw bytes; version 2 (`0x02`) carries 1 to 8 URLs joined by LF. A token with one relay is always encoded as version 1. A reader trims surrounding white space, requires the prefix, and requires at least 98 decoded bytes.

Relay rules: each URL at most 256 bytes, non-empty, `https` or `wss` (`http` or `ws` only to `localhost` or a loopback IP), and no two URLs naming the same relay origin. A version 1 token's single URL must have an allowed scheme and a parseable origin. `token.json` has valid tokens and seven invalid ones.

**Invite book.** The inviter keeps live invites (`offers.json`): id (the join invite id of the secret), secret, expiry. An invite is single use and valid for its TTL, 10 minutes unless the request names another. Expired ordinary invites are dropped.

### Joining by invite

The joiner dials the inviter's nodeId through the token's relays and runs a kind `0x03` handshake with the token's `noisePub`, the join psk of the token's secret, and `{"v":1,"stream":"join","invite":<invite id>,"name":<name>}`. A relay answering 4404 is retried after 300 ms, 1 s and 2 s (the inviter's uplink may still be connecting). The inviter admits it only if the invite is live (and, for a bound invite, the joiner's key is the subject's).

Then, over the session:

1. Inviter: `{"t":"offer","mesh":<meshId>,"inviter":<its nodeId>,"nonce":<16 random bytes, b64>}`.
2. Joiner: `{"t":"card","card":<card>}`: a card signed by the joiner with that mesh, inviter and nonce and the joiner's name. An offer without a mesh or with an invalid inviter id makes the joiner close with 4400.
3. Inviter checks: the line is a card that verifies; it answers this offer (mesh, inviter, nonce); its `noisePub` is the session's key; for a bound invite the card carries exactly the subject's keys and name; the key is not revoked; neither its `signPub`, `noisePub` nor nodeId is a current member's. Then, under one lock, it checks that it is itself still a member, burns the invite (single use; a failed burn closes with 4401 and no line), and signs the `admit`. The admit must make the joiner a member in its view.
4. Inviter: its whole record set in `records` lines, then `{"t":"done","mesh":<meshId>}`. Before that it pushes the new admit to the other members.

A refusal is `{"t":"refused","reason":<text>}` (with `"notMember":true` when the inviter is no longer a member itself) followed by a close with 4401. The joiner accepts at most 4096 records and closes with 4400 if `done` names another mesh. It then checks that the set holds the found record of that mesh id and that its view makes the joiner a member, and syncs with every reachable member before it serves streams.

### Code join (v1.10)

A machine that is not in a mesh with other members joins through a member it reaches directly (its tailnet or LAN address), with no invite token and no relay: both machines show the same six-digit code, a person at the member accepts and a person at the joiner confirms that the codes match (PRD part10 identity.md J2, index.md done condition 2).

**Node endpoint.** The direct listener also answers `GET /v1/node` with `{"node":<nodeId>,"noisePub":<noisePub>}` (200, `application/json`). It is a hint like an advertised address: the handshake proves the key, and the code shows a key someone substituted on the way, because the two ends of a session with a man in the middle hold different handshake hashes.

**Session.** The joiner opens a kind `0x01` session to that nodeId and `noisePub` on the address's direct listener only (never a relay except at its rendezvous, v1.17), with payload `{"v":1,"stream":"join-code","name":<joiner name>}`. The node admits it before message 2 only when the socket came in on its direct listener, the name is valid, the key is neither a member nor a revoked member, no code join from that key is pending, fewer than 4 code joins are pending (4429 past that), and the node is not deleting its account; anything else is 4401. After the key confirmation both ends compute the code from the handshake hash exactly as a pairing code (section "Sessions", derived values: `SHA-256("goat-pair/1 sas" || h)`, first 8 bytes mod 1,000,000).

On the session, one JSON line per record:

1. Joiner, at once: `{"t":"hello","signPub":<its signPub>}`. A first line that is not this closes with 4400.
2. The node keeps the request pending, with an id (canonical b64 of 12 random bytes), the joiner's name, keys, fingerprint and code, for at most 10 minutes from the key confirmation. It proceeds only when both a person accepted it (op `join.code.answer`) and the joiner sent `{"t":"confirm"}`, in either order. Until then each end sends `{"t":"wait"}` every 30 s (the direct listener's idle timer); a receiver ignores it.
3. The joiner sends `{"t":"confirm"}` once its person confirmed the match; it cancels by closing the session with 1000.
4. A decline is `{"t":"refused","reason":"declined"}`, the deadline `{"t":"refused","reason":"expired"}`, each followed by a close with 4401. A joiner that closes, or a second `confirm`, ends the request.
5. When both happened the node makes a bound invite for exactly the joiner's `signPub`, `noisePub` and name (1 minute), sends `{"t":"go"}` and serves the rest exactly as "Joining by invite", steps 1 to 4, on the same session, with that invite (the admit burns it); the joiner answers as a joiner by invite and then adopts the set as after `join`. A request is single use: whatever ends it removes it.

**Ops on the member.**

| Op | Request | Answer |
|---|---|---|
| `join.code.watch` | | `{"t":"code-joins","requests":[{"id","name","code","fingerprint","expiresAt","confirmed"}...]}` at once and after every change, sorted by `expiresAt`; at most 8 watchers, a watcher 16 lines behind is disconnected |
| `join.code.answer` | `id`, `accept` (bool) | `{"t":"code-join","id","state"}` with `accepted`, `declined` or `absent` |

**Op on the joiner.** `{"op":"join.code","address":"<ip:port>","name"?}` is refused when this node is in a mesh with more than one member or bound to an account (that node joins by signing in), and while another outgoing join from it (`join.code` or `join`) runs. While an outgoing join runs the node admits nobody into its own mesh (invite, account and incoming code joins are refused, and so are `approve`, `login-bind` and `adopt`). An admission, binding or adoption already under way when it starts finishes first, before the join reads its mesh; no lock is held while either side waits on a peer, so two nodes joining each other both refuse at once. The join checks that its mesh is still its own one-member, unbound mesh before it sends its card and before it adopts the joined set, and otherwise ends without joining. The invite `join` op follows the same rules. The node reads `/v1/node` at the address (within 5 s), opens the session and answers `{"t":"code","code":"<six digits>","node":<nodeId>}`. The client then sends exactly one line on the same connection, `{"op":"confirm"}` or `{"op":"cancel"}`; closing the connection cancels. The final line is Ls once the joined set is adopted, or `{"error":<text>}`, whose text starts with `declined`, `expired` or `cancelled` for those endings.

**Through a relay (v1.17).** A joiner whose `join.code` names `"rendezvous":<label>` and whose address does not answer (no `/v1/node` within 5 s, or no socket) meets the node on a relay instead. The label (1 to 256 printable ASCII characters, no spaces) names a *rendezvous*: the nodeId of the Ed25519 key whose seed is `SHA-256("goat-pen/1 code-join rendezvous" || 0x00 || label)`. GOAT's hosts both use the tailnet's MagicDNS suffix and the node's Tailscale IPv4, `"tail1234.ts.net/100.101.1.2"`. While the node's program keeps it open with `{"op":"join.code.relay","label":<label>}` (answered `{"t":"code-join-relay","open":true,"relays":<n>,"up"?:true}` once one uplink is up or after 5 s; each call keeps it open 10 more minutes; `"label":""` closes it, and a new label replaces the old one), the node holds an uplink for that nodeId on its relays (configured, learned and, when eligible, the allowlist's others; at most 8). On each client socket there it first sends one message `{"t":"code-join-node","node":<nodeId>,"noisePub":<noisePub>}`, then answers the handshake as on its direct listener, under its own identity, admitting a kind `0x01` `join-code` stream only (anything else 4401) and only while the rendezvous is open; from there everything is the code join above. Every rendezvous socket counts as one source for the per-source pre-hello cap, so the rendezvous holds at most one of the pre-hello places. A closed rendezvous takes no new socket and its uplinks end with the last session on it. The joiner opens a client socket to the rendezvous on each of its relays at once (the same relay set), takes the first whose first message names a valid node other than itself and the rendezvous (within 5 s, all within 15 s), closes the others and runs the session there. The label is not a secret: a socket that takes the rendezvous, or answers on it, can only show a code that differs from the other screen, as a substituted `/v1/node` answer can. The answer's first line carries `"path":"direct"` or `"relay"`. The node lists `"join.code.relay/1"` in `status`'s `features`; a node older than 1.17 ignores `rendezvous` and refuses `join.code.relay` as unknown.

**By MagicDNS name (v1.18).** `join.code`'s `address` may also be a Tailscale MagicDNS name and port, `"<node>.<tailnet>.ts.net:<port>"` (at least a node and a tailnet label, letters, digits and hyphens, case and a trailing dot ignored; any other name is refused). The node asks only Tailscale's resolver, 100.100.100.100 port 53 (UDP, TCP when the answer is truncated), for the absolute name's A and AAAA records: never the system resolver, the hosts file or a search list, and no other server. Both queries must succeed and every A or AAAA record in the answers must be in 100.64.0.0/10 or fd7a:115c:a1e0::/48; one address outside them refuses the whole join (DNS rebinding) without trying the rendezvous, while an unreachable resolver or listener falls back to the rendezvous as an unanswered address does. The name is resolved once: the `/v1/node` read and the client socket both connect to those checked addresses, in answer order, with the name kept as the HTTP `Host`. The ranges show a tailnet address, not which node holds it; the code on both screens still authenticates the join. The node lists `"join.code.magicdns/1"` in `status`'s `features`; a node older than 1.18 refuses a name as an invalid address.


## Accounts

A mesh may be bound to one Google account at one login service. Then a machine that signs in with that account can join without an invite, through any member.

**Binding.** The binding is the view's account record: `loginUrl` (the service), `loginKey` (the service key the mesh trusts: `{"kid","pub"}`) and `sub` (the Google account id). A member signs it with the `login-bind` op and removes it with `account-unbind` (`{"sub":null}`).

**Lock mode.** With the mesh locked, account joins are queued for a member's approval instead of admitted (section "Account join"). Members toggle it with the `lock` op.

**Version gate.** A node signs an `account` or `lock` record only after it has synced with every member and every other member's last announced version is `"1.1"` or `"2.0"`; otherwise it refuses and names the members that have not announced it. (Version 1.0 nodes reject these record types.) A `lock` record that does not change the view's lock state after signing is reported as having had no effect.

**Admits via Google.** An account admit carries `"via":"google"`, the account's `email`, and `assertion`: the hash (b64 SHA-256) of the login assertion's body. Its `prev` has at most 8 entries. An account may share no email (Sign in with Apple lets a person hide it): the assertion's `email` is then empty and the signer writes `"email":"-"`, because every version of a node refuses an admit whose `email` is empty. A reader shows such a member without an email. A node that does not know the rule accepts the record and shows `-`.

**Pending requests.** A member queues an account join on a locked mesh (`pending.json`): up to 32 requests, the oldest dropped first, each kept for 24 hours, one per `signPub` (a new request replaces the old). A request's id is the first 9 characters of the joiner's fingerprint (8 hex digits and the space between them). `approve` takes the full fingerprint (40 hex digits, spaces ignored) or an 8-digit id that matches exactly one request, and signs the admit if the mesh is still bound to the same `sub`, `loginUrl` and key id that the request was checked against and the key is not revoked. `deny` drops the request and refuses that `signPub` for 15 minutes, for 2 hours when the previous denial was less than 24 hours ago, and for 24 hours from the third such denial on. `pending.json` keeps the end of each denial under `denied` (by `signPub`, the only thing that refuses a key) and its details under `denyMeta` (`id`, `fingerprint`, `name`, `noisePub`, `strikes`, `lastDeniedAt`, `until`); a file without `denyMeta` is one of an older node, whose denials count as one. `account.denied` lists the denials in force without any key and `account.undeny` ends one and forgets its count; both refuse a remote caller.

**Forgetting revoked machines.** When the view revokes keys (other than the node's own), the node asks the binding's login service to forget their nodeIds (section "Login service"), retrying failures with a backoff from 30 s doubling to 1 hour. Success, 400 without `"stale"` in the body, 404 and 409 are final; 400 with `"stale"`, 401, 403, 429, 5xx and network errors are retried. A 403 marks the forget as refused (the service does not list this node under the account), which `ls` reports as `unforgotten`. A leaving node forgets itself directly before deleting its keys.

### Account join

An account join is a kind `0x04` session with `{"v":1,"stream":"account","name":<joiner's name>}`. Kind `0x04` admits any initiator key whose payload is valid, so the member bounds it: at most 4 such sessions at once per member; a fifth evicts the oldest session that has not sent its assertion yet (closed with 4429), or is refused with 4429 when all four have. A key that a service registration lists as a client may not open one (4401). Its receive queue stays at 1 MiB.

**Joiner side.** After signing in (section "Login service") the joiner holds an assertion and the registry's list of the account's machines. It dials every listed machine at once (kind `0x04`, over all its relays) and keeps the first that completes the handshake; the others are closed with 1000. A member that refuses with `notMember` is left out and the race runs again among the rest.

**Member side**, each read bounded by 10 s (then 4408):

1. Joiner: `{"t":"assertion","assertion":<assertion>}`.
2. The member refuses with `notMember` if it is not a member itself. It checks the assertion against the view's binding (section "Login service"), that it is not for a revoked key and not for a denied key (section "Lock mode", pending requests), and that its `noisePub` is the session's key. The refusal of a denied key carries the denial's end as `"deniedUntilMs"` when the assertion verified and names the session's key.
3. Member: `{"t":"offer",...}` as in an invite join. Joiner: `{"t":"card",...}`. The card must answer the offer and carry the assertion's `signPub` and `noisePub`.
4. The member syncs with the other reachable members (bounded by 5 s), then decides on the fresh view: the assertion checks again, the key is not revoked and not already a member.
5. If the mesh is locked (now, or by the time it signs), it queues the request and answers `{"t":"queued","id":<request id>,"member":<its own name>}`, then closes with 1000. A repeated request of the same keys gets the QR challenge it already holds while that has at least 30 s left; past the member's limit of 5 challenges in 5 minutes the request is queued without one. Otherwise it signs the Google admit, pushes it to the other members, and sends its record set and `{"t":"done","mesh":<meshId>}` as in an invite join.

Any refusal is a `refused` line and 4401. A queued joiner later fetches the set with a plain kind `0x01` mesh sync once a member approved it; a 4401 means "not approved yet". A joiner that a member refuses as `already a member` (a member approved it and an earlier sign-in ended before it fetched the set) is done joining: it fetches the set the same way, from that member first and then from every other listed machine, every 5 s for up to 30 minutes, and finishes as after a join (issue #4252).

**Check-pending.** A queued joiner may ask the member that queued it what became of its request: kind `0x04`, then `{"t":"check-pending"}`. A member that is a current member answers from the session's Noise key alone with `{"t":"pending-status","status":"queued"|"denied","deniedUntilMs"?,"qrStale"?}` and closes with 1000; `qrStale` says that the request's QR challenge was burned or belongs to an earlier sign-in of the member, so the joiner asks for a new one (`refresh-qr`). A member that holds nothing of that key refuses. The question does not count as an assertion for the session limit above. A member older than it refuses with `expected an assertion`, and the joiner keeps to the mesh sync.

**What ends a join.** Only a `refused` line, an answer that breaks this exchange or names another mesh, records that do not verify, or a synced view without the joiner. A session that ends any other way (offline, timeout, a bare 4401) says nothing about the joiner, which tries again until its assertion expires. Entries the registry lists with `deviceKind` `phone` are never dialed.

**Check.** A joiner that a listed machine refuses (4401) during its first syncs may ask that machine to check the records it holds: kind `0x04`, then `{"t":"check","assertion":<assertion>}`, then a mesh sync as initiator. The member checks the assertion as above (but serves even when it is not a member itself), sends its hello with `have` and the same `pen` announcement as a sync (`"2.0"` in a shared-epoch mesh, else `"1.1"`), merges the joiner's records into a scratch copy of its own set, and on the joiner's `done` answers with its records and `done` only if the scratch view makes the joiner a member through admitters that its own view does not revoke (walking from the joiner toward the founder, it accepts at the first key its own view counts as a member and refuses at the first key its own view revoked); otherwise it refuses (4401). It stores nothing the joiner sent.

**Finishing.** After an account join the joiner syncs with every member of the set it received and with every machine the registry lists that this set does not count as a member. Any refusal (4401) that a check does not resolve stops that attempt, and a sync after which the joiner is no longer a member ends the join. A node that tries again remembers every machine that refused it: the join finishes only once each of them took part, so a machine that refuses and then goes offline still holds it back.

### Login service

Pen 2 defaults to `https://auth.trygoat.ai` (`login.DefaultURL`), and `GOAT2_PEN_LOGIN` or `--login-url` overrides it for staging or local tests. The interface below is what the node's client sends and accepts. Request bodies are JSON; answers are read up to 1 MiB, each call bounded by 30 s.

**Key id.** `Kid(pub) = b32(SHA-256(pub)[0..5])`: 8 lowercase characters. A login key is `{"kid","pub"}` with `pub` a b64 Ed25519 key; a key whose kid does not match is invalid.

| Call | Request | Answers |
|---|---|---|
| `GET /v1/keys` | | 200 `{"keys":[{kid,pub}...]}` |
| `POST /v1/device/start` | `{"signPub","noisePub","name","proof"}`, with `"intent":"fleet_reset"` only for a fleet reset | 200 `{"deviceCode","userCode","verificationUri","interval","expiresIn"}`; an `interval` below 1 is taken as 2 s |
| `POST /v1/device/token` | `{"deviceCode","proof"}` | 200 token (below); 428 pending; 429 slow down (the poll interval grows by 5 s); 410 expired; 403 denied |
| `POST /v1/mesh/register` | `{"assertion","meshId","proof"}` | 200; 409 with `{"error":"assertion_used"}` (this assertion already registered); any other 409 (the account is registered with another mesh) |
| `POST /v1/account/fleet/reset` | `{"assertion","oldMeshId","newMeshId","name","ts","proof","confirmPhrase":"RESET FLEET","recoveryCode"?}` | 200 `{"ok":true,"meshId","nodeId","displacedCount","entitlement"}`; refusals under "Fleet reset" |
| `POST /v1/mesh/forget` | `{"nodeId","by","ts","proof"}` | 200; 4xx and 5xx as under "Forgetting revoked machines" |
| `POST /v1/mesh/vouch` | `{"accountId","meshId","memberSignPub","memberNoisePub","name","by","ts","proof"}` | 200 with `nodeId`, `meshId`, `alreadyRegistered`, `activeHosts`, `maxHosts`; 409 `DEVICE_LIMIT_REACHED` carries `limit` and `activeHosts`, and 409 `member_forgotten` carries `retryAfterSec`; 403 gives the denial code |

The vouch proof signs `"pen-login/1 mesh-vouch" || accountId || 0x00 || meshId || 0x00 || memberSignPub || memberNoisePub || uint64BE(ts)`, with raw 32-byte member keys and a millisecond timestamp. The voucher must be an independently signed-in host in the same account and mesh; vouched nodes cannot vouch. An existing same-account member is idempotent, while a new member consumes a host slot. A live mesh-forget revocation (about 40 minutes after removal) returns 409 `member_forgotten` regardless of the client timestamp. The voucher records this and retries after 10 minutes, even if the view changes; legacy `stale_vouch` remains transient. The voucher persists a sending record before each request and queues a compensating forget for a removed member whose request may have committed, even if the reply was lost. Active members are reconciled at least every six hours. The member obtains its own node-bound entitlement using proof of possession at `POST /v1/entitlement/refresh`. Successful refreshes additionally return optional `activeHosts` and `activePhones` counts; absent counts are unknown, not zero. Mesh revocation uses the existing forget path to remove the account's registration, including after a successful vouch that raced removal.

Proofs are Ed25519 signatures by the node's signing key, b64:

| Proof | Signed message |
|---|---|
| start | `"pen-login/1 start" || signPub || noisePub || name` (keys as 32 raw bytes) |
| poll | `"pen-login/1 poll" || deviceCodeBytes`: the device code's b64 decoded (its text if it does not decode) |
| register | `"pen-login/1 register" || SHA-256(assertionBody) || meshId` (the asserted node signs) |
| fleet reset | `"pen-login/1 fleet-reset" || SHA-256(assertionBody) || accountId || 0x00 || oldMeshId || 0x00 || newMeshId || u64 big-endian ts`, ts in ms; `accountId` is the assertion's, `oldMeshId` is empty when the account has no mesh (vector `fleet-reset.json`) |
| forget | `"pen-login/1 forget" || nodeId || u64 big-endian ts`, ts in ms; `by` is the signer's `signPub`; the service accepts ts within 2 minutes of its clock |

The **token** answer is `{"assertion":<assertion>,"account":{"sub","email"},"loginKey":{kid,pub},"mesh":{"meshId","members":[{"nodeId","signPub","noisePub","name"}...]}}`, with `mesh` `null` when no mesh is registered for the account. The client verifies the assertion under `loginKey` and checks that it names its own keys, that `iss` is the service URL it called, and that `sub` is `account.sub`.

**Verification page.** The person finishes a device flow in a browser at `verificationUri` (`/device`), where the service turns the user code into a provider sign-in with `POST /v1/oauth/<provider>/start` `{"code"}`. The node never calls these, but its sign-in is only as safe as they are (RFC 8628 sections 3.3, 5.1 and 5.4), so the service must:

- Before any provider redirect, once a valid code is entered, show the requesting machine's `name` from `/v1/device/start` (as text, never as a trusted identifier), repeat the user code with a warning to continue only if this exact code is on the computer the person is signing in right now, and offer a one-click deny; a denied flow answers `/v1/device/token` with 403. A wrong or expired code reveals no device detail. (#5670)
- Throttle wrong user codes per source: after a small number of failures (for example 5 in 10 minutes) `/v1/oauth/<provider>/start` answers 429 with `Retry-After`, and the page says when to try again in words; before that a wrong code gets the same generic 404 (`device_code_not_found`) as any unknown code. This bucket is separate from the `/v1/device/start` and `/v1/device/token` limits. (#5659)

Both are open in the goat-cloud login service as of 2026-12-13.

**Assertion.** Wire form `{"body":"<b64>","sig":"<b64>"}` with exactly these members; the body is at most 2048 bytes and decodes strictly (exactly these members, none repeated): `v` (1), `iss` (the service URL), `kid`, `sub`, `email`, `signPub`, `noisePub`, `iat`, `exp` (Unix seconds). `sig = Ed25519(loginKey, "pen-login/1 assertion" || SHA-256(body))`. A valid assertion has `exp - iat = 600`, a non-empty `sub`, an `email` of at most 254 bytes, no C0 control or DEL in `sub` or `email`, and valid keys.

A **member's check** against its binding: `kid` is the binding key's and the signature verifies under it; `iss` equals the binding's `loginUrl`; `sub` equals the binding's `sub`; and `iat - 60 s ≤ now < exp + 60 s`. `login.json` has proofs, an assertion and check cases at the edges of the skew.

**Sign-in.** `goat2-pen login` starts the device flow, prints the user code and polls. With no mesh registered for the account it binds this node's mesh (founding a shared-epoch mesh if it has none) and registers. With a mesh registered it joins it (above) unless this node is already a member, in which case it offers to bind the mesh again and registers. Login and account-join client relay sockets prefer a relay-allowed entitlement from sign-in or storage, falling back to the onboarding entitlement; a qualifying pre-registration entitlement grants the limited onboarding capability described above. A joined node keeps the onboarding token until registration or refresh supplies a relay-allowed token, holding uplinks in the meantime.

**One mesh per account.** The service keeps the mesh an account first registers and answers a register for another mesh with 409; only the fleet reset below changes that registration, and a service that does not offer it has no other way (issue #6233). No client links to a reset page: a mesh of several machines that meets an account registered with another mesh is never replaced, and the client names both ways on, leaving that mesh to join the account's, or keeping it by asking GOAT support privately (`login.FleetResetHelpURL`) to reset the account's fleet registration and then signing in again, which binds the kept mesh as under "Sign-in". `logintest.Server.Reset` stands for that operator reset.

**Fleet reset** (issue #7089). A token answer with `"capabilities":{"fleetReset":true}` says that the person may make another mesh the account's, for when the machines of the old one are gone. It takes a sign-in of its own (`intent` `fleet_reset`, confirmed on the verification page), which can do nothing else: the node refuses to finish it as an ordinary sign-in or the reverse, before it asks for the code, also after a restart (`login-starts.json`). The node cancels an account join under way, marks itself as joining so that nothing replaces or binds its mesh meanwhile, syncs with every member, then checks that it is a member and that the mesh is unbound or bound to the same account, and only then asks. After the 200 it binds its mesh. A sign-out, a deletion or a newer sign-in at any point ends the attempt and nothing more is written.

Refusals (`error`): 403 `reset_intent_required`, `recovery_code_required`, `invalid_recovery_code`, `assertion_stale`; 409 `mesh_mismatch`, and `reset_applied_sign_in_again` when the reset happened but this machine could not be registered, which an ordinary sign-in does; 429 `fleet_reset_rate_limited`, `recovery_code_rate_limited`. After a refusal over a recovery code or a rate limit the same sign-in may be used again while it is valid. The node adds `fleet_reset_waiting` (the person has not confirmed the sign-in within 100 s; the same request goes on waiting), `fleet_reset_blocked` (it cannot do it now, nothing changed), `fleet_reset_sign_in` (start again), `fleet_reset_bind_pending` (the service did it, the binding here is still to come: repeat the request) and `fleet_reset_answer_lost` (it may have happened: start the reset again, which binds when it did).

The machines of the old mesh keep their mesh and lose the account. `POST /v1/entitlement/refresh` answers them 403 `{"error":"fleet_reset_displaced","displacedAtMs","actorNodeName"}`, which the account status shows as `fleetResetDisplaced` until a refresh works or the person signs in or out. `POST /v1/device/token` answers a sign-in started before the reset 410 with `"error":"fleet_reset_superseded"`.

## Bound invites

A bound invite admits exactly one machine, named in advance, and lets the caller follow it by a name of its own. Bound-invite requests are recognized before ordinary control requests: a line whose `op` is `invite.cancel`, `invite.status` or `invite.ack`, or whose `op` is `invite` and which has a `subject`, `mintId` or `expiresAt` member (whatever its value). A member present as `null` makes the request `bad request`. The node lists its support in the `status` op: `"features":["invite.subject/1","invite.cancel/1","invite.mint/1","invite.status/1"]`.

**Create**: `{"op":"invite","subject":{"signPub","noisePub","name"},"ttlMs"?,"wait"?}` or `{"op":"invite","subject":{...},"mintId","expiresAt","wait"?}`, with no other members. The subject has exactly these three members; both keys canonical b64 of 32 bytes; the name a valid node name. `mintId` is 1 to 64 characters from `A-Z a-z 0-9 - _ . :` and comes with `expiresAt` (absolute, ms, at most 24 hours ahead, not yet passed) and without `ttlMs`. Without them the expiry is `ttlMs` from now (10 minutes when absent or not positive). A `mintId` already used by an invite is refused (`this mintId already made an invite`), and one that a cancel fenced (below) is refused too (`this mintId was cancelled before its invite was made`). At most 256 bound entries, and 512 bound entries and fences together, are kept; past that creation fails until settled ones are acknowledged. The answer is the ordinary invite answer plus `"id"` (the invite id) and `"mintId"`; with `"wait":true` the connection then follows the invite (section "Local control socket", invite wait).

**Admission.** A bound invite's join handshake is admitted only from the subject's `noisePub`, and its card must carry exactly the subject's `signPub`, `noisePub` and `name` (spelled exactly as given); a card that does not match is refused before the invite is burned, so the invite stays usable. A bound invite is checked against the node's clock again when it is burned.

**States.** An ordinary invite disappears when used or expired. A bound invite becomes a kept terminal entry: `burned` (with the offer nonce that its admit's card repeats), `cancelled` or `expired`.

| Op | Request | Answer |
|---|---|---|
| `invite.cancel` | `{"op":"invite.cancel","inviteId"}` or `{"op":"invite.cancel","mintId"}` (exactly one) | `{"t":"invite-cancel","inviteId"?,"mintId"?,"state"}` |
| `invite.status` | same reference | `{"t":"invite-status","inviteId"?,"mintId"?,"state","expiresAt"?,"nonce"?,"admit"?,"member"?}` |
| `invite.ack` | same reference | `{"t":"invite-ack","inviteId"?,"mintId"?,"state"}` |

`inviteId` must be canonical b64 of 12 bytes. **Cancel** answers the state the invite is in afterwards: `cancelled` (by this call or an earlier one), `burned`, `expired`, or `absent` for an unknown `inviteId`. Cancelling an unknown `mintId` creates a **fence** that answers `cancelled` and blocks a later create with that `mintId`. **Status** answers `live` (with `expiresAt`), `expired`, `cancelled`, `absent`, or `burned` with `nonce` and, when the node holds the admit whose card repeats that nonce and carries the subject's keys, `admit` (its hash) and `member` (whether the subject is a member now); `burned-unsaved` replaces `burned` while the record set holds changes not yet written to disk. **Ack** forgets a terminal entry or fence and answers `acked`, or `absent`; acknowledging a live invite is an error.

## Several relays

A node may use several relays at once. Its list lives in `config.json` (`relays`, with the first also kept in `relay` for older binaries) and must follow the token rules (1 to 8 URLs, distinct origins, `https`/`wss` except to loopback); a node refuses to start with a list that breaks them. Invites carry the whole list (token version 2). The `relays` op replaces the list after trimming spaces and trailing slashes, and reconnects.

**Uplinks.** The node keeps one uplink per listed relay, each with its own reconnect loop, and answers sessions from all of them alike. Each uplink's state is `connecting`, `up` or `replaced`; the node's overall state is `up` when any uplink is up (`stopped` or `left` once it halted).

**Racing a session (kind `0x01` and service pairing).** The initiator opens a client socket on every relay, each relay origin once whatever its spelling (`https://host`, `wss://host`, a trailing slash or `:443`), and runs message 1 and 2 on each. The first relay it names is the node's primary (a node lists its fastest, dedicated relay first): the later relays it names wait 150 ms for it (after the direct head start, when there is one) and start at once when it has failed. The first path whose message 2 verifies wins: only that one sends the key confirmation; every other path is closed with 1000 unconfirmed (one still connecting finishes its WebSocket handshake first, so the node does not see an aborted upgrade). A 4401 or 4400 close before message 2 on a relay path is the node's own answer and ends the race with that error (a relay's own refusal of the socket reads as 4403, section "Close codes", and is that path's failure only). An explained refusal (v1.8) ends the race on any path, direct ones included, since its message 2 verified. A message 2 that fails to verify on one path may be a relay's forgery, so the race goes on. When every path fails, the race reports the first handshake error, else 4404, else the last error. The race is bounded by 15 s.

**Handshakes per relay.** A dialer runs at most 16 client socket handshakes (name lookup, TCP, TLS and the WebSocket upgrade) at once with one relay origin; further dials wait for a place, within their own deadline. A place is free again as soon as the upgrade ended; a dial given up before its upgrade request went out closes its connection at once. The limit is per relay, so a relay that hangs delays only its own dials, and uplinks and multiplexed tunnels do not count.

**A phone's fallback relays.** A phone keeps the relays of its pairing QR, and a node may later move to other relays. When at least one relay the phone saved for a node is on its build's relay allowlist, the phone's race also holds the allowlist's other relays as fallbacks: they join the race as soon as every saved relay has failed without the node's own answer (a 4404 from a relay the node left, say), without waiting for direct candidates still pending, or when no saved relay has won within the fallback head start (250 ms after the saved relays start: a saved relay reached only over a long path, such as a home ISP that routes it to another continent), and race like any relay; the first verified answer (message 2) wins. A saved relay that answers over a short path wins inside the head start, so the fallbacks are not dialed. A machine paired without a relay, or on relays the build does not list, gets no fallback.

**A node's relay recovery.** A node whose relays were retired while it slept would otherwise stay unreachable until someone edits its list. When at least one relay in `config.json` is on its build's relay allowlist (section "Relay allowlist"; `GOAT2_PEN_RELAY_RECOVERY=off` turns this off), the node treats the allowlist's other relays the way a phone does: its mesh sync pushes and `service.dial` streams to members hold them as fallbacks, joining once every configured and learned relay failed without the member's answer or none of them won within the fallback head start. A listed relay on which a member's session confirmed (the node's own race won there, or a member reached the node there) is *learned*: kept in `relays-learned.json` (at most 8, in the allowlist's spelling, filtered through the allowlist again on every use) and given an uplink beside the configured ones; invites and the `addrs` answer's relays name it after the configured ones. When no configured or learned uplink has been up for about 30 s (counted while awake), the node also opens uplinks on the allowlist's remaining relays (*fallback* uplinks) and closes them once a configured or learned uplink is up again. Nothing else ever adds a relay: a node on private relays only, or in direct / Tailscale-only mode, dials none it was not given. Recovery never writes `config.json`; a `relays` op, a `reconnect` that loads another list, or a mesh replacement that changes the list forgets what was learned.

**Racing a socket (kinds `0x03` and `0x04`).** Joins and account sessions first race only the sockets: the initiator opens a client socket on every relay, sends `ping` on each and keeps the first that answers `pong`; the others are closed with 1000 once connected. A relay where the node is offline closes with 4404 before any pong and never wins. If the handshake then fails on the winner with anything but 4401 or 4400, the initiator drops that relay and races the remaining ones. These sessions are always declared control (section "Relay metering").

**Trace.** With `GOAT2_PEN_TRACE=1` the `pipe` and `forward` commands print each race stage with the time since the dial started: `ws`, `pong`, `answer`, `bad answer`, `closed <code>`, `failed`, `cancelled`, `winner`, `confirmed`, `loser closed`. `GOAT2_PEN_RELAYS` (space-separated URLs) pins the relays those two commands race.

## Local control socket

A running node serves a Unix-domain stream socket, `control.sock` in its state folder, readable only by its user. The dashboard and the command line use it; so do programs on the same machine (GOAT).

- One request per connection: a JSON line of at most 64 KiB that must arrive within 10 s. Replies are JSON lines; each write to the client is bounded by 5 s.
- At most 512 connections may be open at once (long-lived ones included); a connection past that is closed at once.
- A failure is `{"error":"<text>"}`. A line that is not JSON gets `{"error":"bad request"}`; an unknown op gets `{"error":"unknown op \"<op>\""}`.
- Two failure shapes exist: an op sent as a connection's first line fails with `{"error":"<text>"}`, while an op sent later on a service registration (section "Ops on the registration") is answered `{"t":"refused",...}`.

### State folder

The state folder (default `~/.goat2/pen`, Dev `~/.goat2-dev/pen`; `GOAT2_PEN_HOME` / `GOAT2_DEV_PEN_HOME` or `--home` override it) holds, besides the socket, two files other programs on the machine read:

- `channel`: the text `release` or `dev`, written when a node of that channel first opens the folder. A node refuses a folder whose `channel` names the other channel, and a folder that already holds `identity.json` but no `channel` file unless it is the build's own default folder. A program talking to the node checks it before connecting to `control.sock`.
- `left`: written by `goat2-pen leave`. While it exists a service-manager start (`goat2-pen up --foreground`) refuses to start the node; a person's `goat2-pen up` removes it. Its presence tells a program the node left its mesh.

The node also keeps two files for ssh: `known_hosts`, rewritten from every view, and `goat2-pen/config` (Dev `goat2-dev-pen/config`), kept current once `goat2-pen ssh-config --write` or `--install` made it. Where they are:

1. `GOAT2_PEN_SSH_DIR` / `GOAT2_DEV_PEN_SSH_DIR` set: that folder.
2. The channel's default state folder under the user's home (also named in `GOAT2_PEN_HOME`, or reached through a symlink), or a state folder inside a home that is itself in a temporary folder: `~/.ssh`, with `known_hosts` in `~/.ssh/goat2-pen`.
3. Any other state folder: `<state folder>/ssh`. Such a node writes nothing in `~/.ssh`.

`goat2-pen ssh-config` run by a person for a state folder of case 3 still writes `~/.ssh/goat2-pen/config`, which names that node's own `known_hosts` and is not kept current. From a temporary folder `--write`, `--install` and `--uninstall` are refused. A program that runs its own node on another state folder needs no setting, but passes `GOAT2_PEN_SSH_DIR` when the `goat2-pen` can be older than this rule (2026-12-22): that one wrote `~/.ssh` from every state folder.

### Ops

| Op | Request members | Answer |
|---|---|---|
| `status` | | Status (below) with `features` |
| `ls` | | Ls (below) |
| `invite` | `ttlMs`?, `wait`? | `{"token","relay","expiresAt","command","windowsCommand"}`; with `wait` the connection then follows the invite |
| `push` | | `{"results":[{"nodeId","name","result"}...]}` |
| `revoke` | `subject` (a member's `signPub`), `compromised`? | `{"results":[...]}` |
| `leave` | | `{"results":[...]}`, then the node stops |
| `join` | `token`, `name`? | Ls, with `"requiresPostJoinSignIn":true` unless this node is signed in to the joined mesh's account. An account join that was still under way ends in the step that adopts the mesh; when its sign-in is for the mesh's account, still valid, and the service named no other mesh for the account, the join finishes that sign-in |
| `name` | `name` | Status |
| `owner` | `ownerName` | Status with `owner`: signs an `owner` record with the new name (Pen 2 meshes only), keeping the current record's `accountId` and `avatar`; the same name again signs nothing; an invalid name is refused |
| `reconnect` | | Status: rereads the relay list and reconnects when it changed or an uplink was replaced |
| `stop` | | `{"ok":true}`, then the node stops |
| `login-bind` | `account`: `{"loginUrl","loginKey":{"kid","pub"},"sub"}` | `{"results":[...],"status":Status}` |
| `account-unbind` | | same |
| `lock` | `on` | `{"results":[...],"locked":<bool>}` |
| `pending` | | `{"pending":[Pending...]}` |
| `approve` | `subject` (fingerprint or id) | `{"member":<member>,"results":[...]}` |
| `deny` | `subject` | `{"denied":Pending}` |
| `account.denied` | | `{"denied":[{"id","fingerprint","name","deniedUntilMs","strikes"}...]}` |
| `account.undeny` | `subject` (fingerprint or id) | `{"cleared":<bool>}` |
| `account.login` | `provider`?, `loginUrl`?, `intent`? (`login`, `fleet_reset`), `wait`? | the started sign-in; `"intent":"fleet_reset"` in the answer says that this node keeps it apart from ordinary ones. `wait` is refused with `fleet_reset` |
| `account.fleet.reset.complete` | `provider`, `deviceCode`, `confirmPhrase`, `recoveryCode`?, `loginUrl`?, `interval`?, `expiresIn`? | the account after the reset (section "Login service", fleet reset); an error carries `code` beside `error` |
| `adopt` | | Ls: replaces a one-member mesh with the set `goat2-pen login` joined |
| `relays` | `relays` | Status |
| `dashboard`, `dashboard-stop` | | the local dashboard's link; `{"stopped":<bool>}` |
| `watch` | | view lines (below) |
| `watch.snapshot` | | snapshot lines (section "Snapshot watch") |
| `service.register` | `name`, `port`, `key` | section "Registration" |
| `service.dial` | `nodeId`, `noisePub`, `name` | section "Service dial" (v1.13): one answer line, then the connection is the stream |
| `service.dial.direct` | `nodeId`, `noisePub`, `name` | section "Service dial", direct only (v1.20): as `service.dial` on the member's direct candidates alone |
| `service.dial.primary` | `nodeId`, `noisePub`, `name`, `relay` | section "Service dial", primary relay only (v1.21): as `service.dial` on this node's primary relay alone |
| `traffic.report` | `node`, `relay`, `in`, `out` | section "Traffic counters" |
| `invite.cancel`, `invite.status`, `invite.ack`, bound `invite` | | section "Bound invites" |
| `join.code`, `join.code.watch`, `join.code.answer` | | section "Code join" (v1.10) |
| `join.code.relay` | `label` | `{"t":"code-join-relay","open","relays"?,"up"?}`: opens, keeps open or closes the code join rendezvous (section "Code join", through a relay, v1.17) |
| `webhook.attach` (Rust daemon only) | | `{"t":"webhook.attached"}`, then messages both ways until the connection closes: a u32 little-endian length and that many bytes of JSON. One host at a time. |
| `direct.set` | `mode`?, `lan`? | `{"direct","directError"?,"directErrorCode"?,"directMode"?}`: puts the direct listeners in mode `off`, `tailnet` or `lan` (v1.16), or opens or closes the listener by `lan` (v1.12) (section "Direct listener", switch and modes) |

A push result is `taken`, `offline`, `refused`, `not taken: the relay is busy (4429); …`, `not taken: its mesh is full (4508)`, `not taken: it runs an older Pen than this mesh needs (4509)`, `not taken: it cannot write its state folder (4507)`, or `error: <text>`. A `leave` signs a revoke of the node's own key, pushes it, and deletes the node's keys only if at least one member took it (a member that refuses the key already holds its revoke and counts as taking it). A `join` is refused when the node is already in a mesh with more than one member.

**Status**: `{"nodeId","fingerprint","name","relay","relays":[{"url","uplink","rttMs"?,"rttAt"?,"source"?}],"uplink","meshId","members","pid","direct"?,"directError"?,"directErrorCode"?,"directMode"?,"lanAdvice"?,"version"?,"features"?,"owner"?}`. Only the `status` op carries `version`: the build version `goat2-pen version` prints after `pen `; older nodes leave it out. GOAT's host compares it, and the `service.dial/1` feature, with the goat2-pen it ships (section "Service dial"). Only the `status` op carries `direct`, `directError` and `lanAdvice` (section "Direct listener", switch). `relay` is the first relay; `relays` lists the configured relays first, then those relay recovery added, each of those with `"source"` `learned` or `fallback` (section "Several relays"; a configured relay has no `source`); `rttMs` is the last ping round trip (at least 1) and `rttAt` when it was measured; a halted node reports its halt reason as every relay's uplink, and a node the zero-relay gate halted (`anonymous`, `signed-out`) with no uplink left lists its configured relays so. `owner` (`{"ownerName","accountId"?,"updatedAt"}`, the winning owner record) is carried only by the `status` and `owner` ops, and only once the mesh has an owner record.

**Ls**: `{"self","meshId","relay","uplink","members":[...],"revoked":[...],"account"?,"locked","pending","unforgotten"?,"saveError"?,"records","hostKeysError"?,"relays24h"?,"trafficSince"?}`. Each member carries its view entry (`nodeId`, `signPub`, `noisePub`, `name`, `admittedBy`?, `hostKeys`?, `user`?, `addrs`?, `addrsN`?, `since`, `via`?, `email`?) plus `fingerprint`, `self`, `online`, `lastSeen`? (ms), `admittedByName`?, `relay`? (the path of its last session with this node) and `traffic24h`?. Revoked entries carry their last member entry and `traffic24h`?.

**Invite wait.** With `"wait":true` the node answers the invite and keeps the connection, then sends exactly one more line when the invite settles: `{"t":"admitted","member":<member>}` (the joiner received the set), `{"t":"admitted","member":<member>,"delivered":false}` (admitted but the set did not reach it), `{"t":"burned"}` (used, nobody admitted, or the outcome is unknown after 2 minutes), `{"t":"cancelled"}` or `{"t":"expired"}`. The wait ends when the client hangs up.

**View watch.** `{"op":"watch"}` answers the current view at once and then one line per change: `{"t":"view","at":<ms>,"members":[{"nodeId","name"}...],"revoked":[{"nodeId","name"}...]}`, members and revoked sorted by name then nodeId. A watcher 16 lines behind is disconnected.

### Snapshot watch

`{"op":"watch.snapshot"}` answers the whole current state at once and again after every change, each time as one line:

`{"t":"snapshot","gen":<n>,"mesh":<meshId>,"self":<nodeId>,"members":[...],"revoked":[{"nodeId","name"}...],"relays":[{"url","uplink","source"?}...],"direct"?,"directError"?,"directErrorCode"?,"directMode"?,"lanAdvice"?}`

- `gen` starts at 1 when the node starts and grows by one with every published change (the node already publishes while it starts its uplinks); the first line carries the current value, and each later line on the same watch carries exactly the previous line's `gen` plus one: the node sends a watcher every published line or disconnects it, so a watcher that sees any other step has missed lines.
- Each member is `{"nodeId","signPub","noisePub","name","user","hostKeys","online"}`; `user` (possibly `""`) and `hostKeys` (possibly `[]`) are always present. Members and revoked keys are sorted by name, then nodeId. `online` is true for the node itself; for others it is how their last session with this node left them.
- `relays` lists the configured relays in order with their uplink state (`connecting`, `up`, `replaced`). While the zero-relay gate holds a signed-out node's uplinks it still lists its configured relays, each with the halt reason (`anonymous` or `signed-out`) as its uplink: a host names them in a phone's pairing QR, and the pairing invite is what opens them. Any other halt (`account-deleted`, `stopped`, `left`) lists none.
- A snapshot is published when the view changes, when a member's online state changes, and when the relay list or any uplink's state changes.
- At most 8 snapshot watchers at once (`{"error":"too many snapshot watchers"}`); a watcher 16 lines behind is disconnected.

### Traffic counters

A node counts, for the last 24 hours, the stream bytes it carried with each member over each path, in 15-minute buckets (96 of them), in memory only. Only DATA payload bytes count (no framing, CREDIT or FIN, nothing of the layers below). At most 512 (member, path) pairs are held; a new pair past that, while all of them still hold bytes, is refused.

Sessions the node accepts for `tcp` and named `service`, and the streams it opens for `service.dial`, are counted by the node itself. Sessions that `goat2-pen pipe` and `goat2-pen forward` open report their bytes over the control socket every 2 minutes and once at the end, each report bounded by 1 s:

`{"op":"traffic.report","node":<nodeId>,"relay":<path>,"in":<bytes>,"out":<bytes>}`

All five members must be present, none `null`, no others. `in` and `out` are at most 2^53-1, `relay` at most 512 bytes, `node` a valid nodeId of a current or revoked member. A `relay` that is neither one of the node's relays nor `direct` is counted under `""` (other relays). The answer is `{"t":"counted"}`; a refusal changes nothing. The reporter does not resend bytes of a report whose answer did not arrive (they may have been counted), keeps the bytes of refused or unsent reports for at most a bucket less 1 s, and drops pending bytes when the wall clock stepped by more than 1 s against the monotonic clock.

`ls` shows the counts: per member `traffic24h: {"in","out","relays":[{"url","in","out"}...]}` (in: from the member, out: to it), `relays24h` per path for all members together, and `trafficSince` (ms), where the window starts (the node's start, or 24 hours ago). A path no longer in the list shows as `""`.

`ls` also carries `trafficReading: 1` even when no traffic has been counted. It indicates that accepted named-service sessions are included; older nodes omit it. The window is in memory and starts at daemon startup.

## Services

A program on a node can serve a named stream to the mesh. Other members reach it with a kind `0x01` session `{"v":1,"stream":"service","name":<name>}`; the node checks who is calling and hands the stream to the program over loopback TCP, with a proof that it is the node and a statement of who the caller is.

**Service names**: 1 to 32 characters from `a-z 0-9 -`, the first a letter, never `pen` (that label is the node's own MAC label).

**Limits.** A node holds at most 8 service names. At most 512 deliveries may be in progress at once by default, and never more than 1024 (from the session's confirmation until the program's proof is checked and line 3 sent); a confirmed session past that is closed with 4429.

**Member calls.** When a member's service session is confirmed: no registration for the name closes it with 4404; a failed delivery (below) closes it with 4404; otherwise the stream is spliced between the session and the program's TCP connection with the framing of section "Streams". As for `tcp`, the program's connection is reset when the caller's stream ended short of its FIN.

**Control services.** The service names `goat2` and `goat2-raft` are carried as control sessions (section "Relay metering"); other names are metered.

### Registration

A program registers a name on the control socket:

`{"op":"service.register","name":<name>,"port":<1..65535>,"key":<K>}`

`K` is a 32-byte key in canonical b64 (exactly 43 characters) that the program chose; it proves deliveries to the program and the program's answers to the node. The node answers `{"t":"registered","id":<id>,"name":<name>,"port":<port>}`, where `id` is 26 lowercase base32 characters of 16 random bytes. Invalid requests get an `error` line.

The registration lives exactly as long as this connection. It ends when the program closes the connection, when the node stops, or when a newer registration of the same name replaces it. A replaced holder receives `{"t":"replaced","id":<its id>}` and its connection ends. The old registration's deliveries and client sessions start closing (client sessions with 4401) before either holder is written to. When a registration ends the node half-closes, discards what the holder still sends for up to 5 s or 64 KiB, and closes.

**Command line.** `goat2-pen service register <name> --port <port>` is the child a program keeps for the registration. It reads the key as the first stdin line (43 characters and LF; never an argument, variable or file), registers, and prints `pen-service v1 registered <name> <id>` on stdout. Every further stdin line (at most 4096 bytes) is forwarded to the node as an op, and every line the node sends (at most 64 KiB) is printed on stdout, except the `replaced` notice. When stdin ends it half-closes and waits up to 30 s for the answers to every forwarded op. Exit codes: 0 the program released the registration (stdin ended and every op was answered), 1 the node closed the registration or did not answer in time, 2 failure (bad arguments, a write failed), 3 replaced.

### Ops on the registration

After `registered`, the holder may send op lines on the same connection: one at a time, each a JSON line of at most 4096 bytes. The node writes each answer before it reads the next line. Events (`invite-exhausted`, `invite-burned`) are written in the order of the changes they report, between answers. At most 16 lines may wait to be written to a holder; a holder that falls that far behind loses the registration. A line over the cap or a broken connection ends the registration.

Only the registration of the name `goat2` holds clients and invites. From v1.22 the registration of the name `goat2-chrome` holds a client list of its own through `service.clients` (section "Browser clients") and has none of the other ops. An op a registration does not have is refused with reason `only the goat2 registration holds clients and invites`.

A refusal is `{"t":"refused","op":<op>,"reason":<text>}` plus `"gen"` (for `service.clients`, when the line carried a valid one) or `"id"` (for the invite ops, when the line carried a valid one). A line that is not one JSON object with distinct members gets `{"t":"refused","op":"","reason":"not one JSON object with distinct members"}`; an unknown op gets `{"t":"refused","op":"","reason":"unknown op"}`. Integers below are written as plain JSON integers without sign, fraction or exponent, at most 16 digits, from 1 to 2^53-1.

**service.clients** sets the list of keys that may call as clients (section "Service clients"):

`{"op":"service.clients","gen":<integer>,"clients":[{"id":<26 base32>,"noisePub":<43 b64>}...]}`

Exactly these members (each client exactly `id` and `noisePub`); at most 8 clients; ids are 26 characters of `a-z2-7` and distinct; keys canonical b64 and distinct; `gen` must be greater than the last list applied on this registration. Keys are refused when they are the node's own Noise key, a current member's or a revoked member's (section "Admission of client keys"). On success the list replaces the previous one; every client session and unconfirmed client handshake of a key the new list dropped is closed with 4401 and waited for; then the answer is `{"t":"clients","gen":<gen>}`.

**service.clients.vouch** (v1.8) is the program's word that the list it applied is its own list of phones (read from its own store, or saved by it), so a phone that list does not name is no longer listed:

`{"op":"service.clients.vouch","gen":<integer>}`

Exactly these members; `gen` must be the gen of the list applied on this registration. The answer is `{"t":"vouched","gen":<gen>}`; the vouch holds until the next list is applied, which needs its own vouch. A program sends it after each list it can vouch for, never for a list it holds only because its store could not be read. A node older than v1.8 answers `{"t":"refused","op":"","reason":"unknown op"}`, which changes nothing, and the program keeps using the registration.

**service.invite** arms a pairing (section "Service invites"):

`{"op":"service.invite","id":<I>,"psk":<P>,"expiresAt":<ms>}`

Exactly these members; `id` is 16 canonical b64 characters (12 bytes); `psk` canonical b64 of 32 bytes; `expiresAt` after now and at most 10 minutes ahead. An invite with the same `id` as the current one is refused. The new invite replaces the current one; it allows 4 pairing handshakes. Answer: `{"t":"invite","id":<I>,"direct":[...]}`. `direct` (v1.7) is the list the node's `addrs` stream would answer now (section "Direct listener", direct addresses): 0 to 16 canonical `ip:port` texts, sorted, `[]` when no direct listener runs, never `null`. A program reads an answer without `direct` (a node older than 1.7) as an empty list and drops any entry that is not canonical `ip:port`.

**service.invite.cancel**: `{"op":"service.invite.cancel","id":<I>}`. The node drops the invite if it is the current one and answers `{"t":"invite-cancelled","id":<I>,"was":<state>}` with `was` `live`, `burned` or `absent` (no such current invite, or it had expired).

**Events.** `{"t":"invite-exhausted","id":<I>}` when the invite's fourth handshake is admitted; `{"t":"invite-burned","id":<I>}` when a pairing session confirmed and was accepted (the invite is then spent). The command line counts `clients`, `refused`, `invite` and `invite-cancelled` lines as answers and the two events as not.

### Local delivery

For each delivery the node connects to `127.0.0.1:<port>` of the registration (within 5 s) and runs three lines, the whole exchange bounded by 5 s:

1. Node: `PENSVC/1 <Nd>` LF, where `Nd` is 32 random bytes in canonical b64.
2. Program: `<Ng> <A>` LF: exactly 88 bytes, `Ng` 32 random bytes chosen by the program and `A = HMAC-SHA256(K, P + "-svc/1 " + name || Nd || Ng)`, both canonical b64, one space, no CR.
3. Node: `<J> <B>` LF, where `J` is the identity line (section "Identity line forms") and `B = HMAC-SHA256(K, P + "-svc/1 pen" || Nd || Ng || J)` in canonical b64.

The node reads line 2 one byte at a time up to its LF (at most 128 bytes), so nothing after it is consumed; then the stream follows on the same connection. The MAC inputs are the raw 32-byte nonces, not their text. A program must refuse a line 1 other than exactly `PENSVC/1`, one space, a canonical 43-character nonce and LF, and a line 3 whose MAC does not verify or whose `J` is not exactly one of the forms below (CR, whitespace inside `J`, `v` not a number, unknown or repeated members are all refusals). `service.json` has the exact bytes of all three lines and the refusal cases for each.

A delivery fails when the connection cannot be made (`dial`), a read or write times out (`deadline`), line 2 is malformed (`malformed`), `A` does not verify (`proof`), or the registration or the caller changed meanwhile (`replaced`). The node logs at most one failure per cause per minute and closes the session with 4404.

### Identity line forms

`J` is compact JSON with members in exactly the order shown and no white space. Every value comes from an identifier alphabet, so nothing needs escaping; the node refuses to deliver rather than escape a value outside it.

A **member** caller:

`{"v":1,"mesh":"<meshId>","self":"<nodeId>","caller":{"nodeId":"<id>","signPub":"<key>","noisePub":"<key>","name":"<name>"},"stream":"<service>"}`

A listed **client** (section "Service clients"):

`{"v":1,"mesh":"<meshId>","self":"<nodeId>","client":{"id":"<list id>","noisePub":"<key>"},"stream":"<service>"}`

A **pairing** session (section "Service invites"):

`{"v":1,"mesh":"<meshId>","self":"<nodeId>","pairing":{"invite":"<I>","noisePub":"<key>","sas":"<b64 of the 32-byte SAS>"},"stream":"<service>"}`

`mesh`, `self`, node ids and list ids are 26 base32 characters; keys and `sas` are canonical 43-character b64; the invite id is 16 canonical b64 characters; names follow their rules. The member form describes the caller as the node's view holds it at the moment of delivery; a caller that is no longer a member gets no delivery. A program written for member callers only refuses the client and pairing forms (`service.json` "rejectClientLine3", "rejectPairingLine3").

### Service invites

A service invite lets a device that is not a member, typically a phone, pair with the program holding the `goat2` registration.

1. The program picks a 32-byte secret `S`, computes `I` (service invite id) and `P` (service psk) from `S`, the node's nodeId and `noisePub` and the service name (section "Sessions", derived values), and sends `service.invite` with `I`, `P` and an expiry. It hands `S`, together with the node's nodeId, `noisePub`, relays and (v1.7) direct addresses, to the device out of band (the phone client takes them from a code it scans, section "Pairing QR"; the relays must be on the allowlist, section "Relay allowlist").
2. The device derives the same `I` and `P` and runs a kind `0x03` handshake with `P` as psk and payload `{"v":1,"stream":"service-pair","invite":<I>,"name":<service>}`, racing the code's direct addresses, any it found by LAN discovery and all relays (sections "Several relays" and "Direct listener", dialing).
3. The node admits it before message 2 only if the name is valid, a `goat2` registration holds the name, its current invite has id `I`, is not spent, has not expired and has handshakes left, and a phone slot is free (section "Phone slots"; no free slot is 4429 and takes nothing of the budget). Admission takes one handshake of the invite's budget of 4; the fourth sends `invite-exhausted`.
4. After the key confirmation, the node accepts the session only if that invite is still the registration's current one, unspent and unexpired, and spends it at once (`invite-burned`). Only one pairing per invite can succeed.
5. The node delivers the stream to the program with the pairing identity line, whose `sas` is `b64(SHA-256("goat-pair/1 sas" || h))`. The device computes the same SAS from its handshake hash. Both show the six-digit pairing code from it; a person compares them before trusting the pairing.

The pairing session is a control session. Typically the program then adds the device's `noisePub` to its client list with `service.clients`.

### Pairing QR

The code a phone scans is the text `<scheme>://pair?pen=<payload>`, the payload in unpadded base64url; the schemes are the phone builds' (`goat2`, `goat2-dev`, `goat2-preview`). Both versions start with the same 86 bytes: the version, the nodeId as its 16 bytes (the 26 base32 characters decoded), the node's `noisePub` (32 bytes), `S` (32 bytes) and the invite's expiry (u32 Unix seconds, big-endian). Byte 85 is the relay count, followed by each relay as one length byte (1 to 64) and its URL in ASCII (https or wss, port 443 or none, no path, query or userinfo; two spellings of one origin are a duplicate). A reader refuses the whole code on any rule below.

- **Version 1**: 1 or 2 relays and nothing after them; 88 to 216 bytes.
- **Version 2** (v1.7): 0 to 2 relays, then a count byte (0 to 4) and each direct address as its family (`4` or `6`), the address (4 or 16 bytes) and the direct listener's port (u16, big-endian, 1 to 65535); nothing after them; 88 to 293 bytes, so a code always names a relay or an address. An address is in RFC 1918, `100.64.0.0/10` or `fc00::/7` (Tailscale's ranges included, never loopback, link-local, IPv4-mapped or public), and appears once. A relay in a version 2 code must still be on the allowlist; a code with no relay pairs over its addresses alone.

A program writes version 1 when it has no address to give, so a phone that reads only version 1 still pairs; a phone that reads only version 1 refuses a version 2 code as an unknown version. The program takes the addresses from the `service.invite` answer: at most 4, Tailscale IPv4 first, then Tailscale IPv6, then the other IPv4 and then the other IPv6 addresses, each group in the answer's order. They are hints like LAN discovery's: a session on one still needs the `service-pair` handshake with the code's `noisePub` and psk, and a close on a direct path is never the node's answer.

### Service clients

A key that is not a member may call the `goat2` service if the `goat2` registration lists it. Such a caller runs a kind `0x01` handshake with `{"v":1,"stream":"service","name":"goat2"}`. The node admits it before message 2 only if the stream is `service`, the name is valid, the key is neither a member nor a revoked member, the registration holding that name is the `goat2` one and lists the key, and a phone slot is free. No free slot is 4429 (section "Phone slots"); anything else is 4401.

From v1.8 a phone adds `"refusal":1`. When the `goat2` registration has applied a list (`service.clients`) and its program vouched for that very list (`service.clients.vouch`, section "Ops on the registration"), and the list does not name a key that is neither a member nor a revoked member, the node explains the refusal as `unlisted` (section "Explained refusal"): the program no longer lists that phone, which is definite. From v1.15, when the node holds no live `goat2` registration at all (none since it started, or the last one ended: GOAT on that machine quit, crashed, is updating or restarting) and the key is neither a member nor a revoked member, it explains the refusal as `unregistered`: passing, never a verdict on the key (the list ended with its registration), so a phone keeps retrying and never offers to pair again for it. A registration without a list yet (a program sends its list right after it registers), a list nobody vouched for (a program older than v1.8, or one that cannot read its own list of phones), a later list not vouched for yet, a member or revoked key and every other refusal stay a plain 4401, which a phone must treat as possibly passing, as it must every 4401 from a node older than v1.15. The explained answer discloses something the plain 4401 does not: any caller that knows the node's `noisePub` (a phone paired before, anyone who saw a pairing QR, a member) can use any key of its own and learn whether the `goat2` registration currently holds a vouched list, that is whether GOAT runs on that machine with its list of phones; from v1.15 it also learns whether a `goat2` registration exists at all, which says no more than that. It learns nothing about which keys are listed.

After the key confirmation the node checks again (registration still current, key still listed, still neither member nor revoked) and then delivers the stream with the client identity line, whose `id` is the list id of the key. A failed delivery closes the session with 4404, a delivery cap with 4429. A client session ends with 4401 when its key leaves the list, when its registration ends or is replaced, or when the view makes its key a member or a revoked member.

### Browser clients

From v1.22 the `goat2-chrome` registration lists the Noise keys of a person's own browsers with `service.clients`, under the same rules and caps as the `goat2` list. The two lists are separate: a listing on one gives no access to the other's service. A listed browser runs a kind `0x01` handshake with `{"v":1,"stream":"service","name":"goat2-chrome"}` and is delivered with the client identity line, whose `stream` is `goat2-chrome`. Admission, the checks after the key confirmation and the closes are those of "Service clients", with these differences:

- The listing is the only way in. A payload with an `assertion` or a `tempWebGrant` is refused, also from a listed key, and there is no service invite: the program pairs a browser itself and then lists its key.
- Every refusal but a full slot is the plain 4401, never an explained one.
- A listed browser gets no answer to an `addrs` ask and cannot approve a temporary web session. Its list id is never handed to the push revocation of phones.
- It takes no phone slot. Each browser key has 2 slots of its own and there is no cap per path or node, so a browser never keeps out a phone or another browser. A third session takes an extra slot as in "Phone slots" and replaces the key's session that has been silent longest, or its oldest one. A handshake that finds both slots taken and no session to replace is refused with 4429.

A listed browser counts as a reason for this node to be reached, as a paired phone does: it keeps the relay uplinks and it counts for `lanAdvice` (section "Direct listener"). It also stops the node's mesh from being replaced when it joins an account, and so does a `goat2-chrome` registration that has not applied a list yet, so a program with no browsers sends an empty list. An account deletion clears this list and closes its sessions as it does for phones. A member of the mesh may call `goat2-chrome` like any service name, so a program that serves browsers only refuses the member identity line. A node older than v1.22 refuses `service.clients` on this registration with the reason in section "Ops on the registration", and remote use from a browser is not available on it.

### Admission of client keys

A key that is, or ever was, a member of the mesh is never a client: the node refuses a list naming its own Noise key, a current member's `noisePub` or a revoked member's `noisePub`; it checks again when a client handshake arrives, when its session is confirmed and when its delivery commits; and when the view later makes a listed key a member or a revoked member, that key's client sessions close with 4401. A key that any registration lists may not open a kind `0x04` account session. These rules keep the two ways of reaching a node apart: member keys are judged by the mesh, client keys by the program.

### Phone slots

Every kind `0x01` handshake of a `goat2` client (`service` and `addrs`) and every service-pair handshake holds a **phone slot** from admission (before message 2) until its session ends; a handshake that does not confirm returns its slot. Caps:

| Cap | Value |
|---|---|
| Slots per path (each relay, and `direct` for the direct listener) | 8 |
| Slots per node | 12 |
| Slots per initiator key | 4 |

A handshake that finds no free slot is refused with 4429 before message 2, after every other admission check has passed (a key the node would refuse anyway still gets 4401). 4429 is busy, never a verdict on the key: it takes none of a service invite's budget, a client retries after one of its sessions ends, and a race (section "Several relays") goes on on its other paths, because a slot closed elsewhere is returned only when its close reaches the node. With 8 per relay, phones and pairings take at most 8 of a relay's 512 active sessions for the node, besides the extra slots below while a session is being replaced.

**A phone that changed path.** A phone that leaves a network without closing its sockets (Wi-Fi to cellular) can hold slots with sessions that are already dead, even when it returns through the same relay or direct peer. So a listed client's `service` handshake that finds a cap full is still admitted, with one extra slot, when a registered `service` session of the same key can make way for it:

- Only the key's own 4 slots are full: its session that has been silent longest, or its oldest one when none is silent.
- The path or the node is full: only a silent one, and on a full path only one on that path.

A key has at most one extra slot at a time, and extra slots count for every later handshake. Message 1 can be replayed, so nothing is closed before the key confirmation. Once the handshake is confirmed, the node closes the chosen session with 4409, the extra slot takes its place in the same step that returns that session's slot, and the new session is served. When the caps have room by then, nothing is closed and the extra slot becomes an ordinary one. When no session can make way any more, the new session is closed 4429. Only the key's own sessions are ever closed, never another key's, a pairing or an `addrs` session.

**Silent sessions.** A session is silent when it brought the node no record of any type for 45 s (a phone answers the host's 30 s ping on its `goat2` socket), or for 10 s while the program has closed its side or the node has not been able to read on from the program for 10 s (it is sending, or the phone returns no credit). Silence alone closes nothing. A stream that is alive but quiet for 45 s can be chosen too, though only by a new session of its own phone that has no free slot. A phone whose slots are all taken by sessions it left less than 45 s ago can still be refused with 4429 on a full path.

**A program that closed.** When the program has closed its side and the phone then sends no record for 30 s, counted from the later of that close and the phone's last record, the node closes the session with 4408 and its slot returns. A phone that still reads the rest returns credit and keeps its session. Without this rule a phone that is gone would hold the slot until its path gave up (90 s on a relay).

### Exact dial and the ready line

`goat2-pen pipe` connects its stdin and stdout to a member's TCP port or service. The **exact** form takes the member by identity rather than by name:

`goat2-pen pipe [--home <state folder>] --node <nodeId> --noise <noisePub> (<port> | @<service>)`

`--home` names the node's state folder instead of `GOAT2_PEN_HOME` / `GOAT2_DEV_PEN_HOME` (a program that runs its own node passes it). The member must be in this machine's view with exactly that nodeId and exactly that `noisePub` text; there is no name or prefix lookup. For `@<service>` the command opens a kind `0x01` service session (racing direct paths and relays) and, once the handshake is confirmed and before it reads any stdin, writes exactly one line to stderr:

`pen-ready v1 <nodeId> <noisePub>` LF

The line states that the far end proved it holds that Noise key. In the exact form nothing is written to stderr before it (no trace output). On failure the command writes a message to stderr and exits with 255. For a port target the exact form writes no ready line. A pipe also watches the node's view and closes the session with 4401 when either end is revoked.

`goat2-pen forward` takes a member the same exact way:

`goat2-pen forward --node <nodeId> --noise <noisePub> <localPort> <port>`

It listens on `127.0.0.1:<localPort>` and opens one `tcp` session per accepted connection to `<port>` on the member whose nodeId and `noisePub` text in this machine's view are exactly the ones given, with no name or prefix lookup, as the name form `goat2-pen forward <localPort> <node>:<port>` does for a member it looks up by name, nodeId or prefix. Either flag, even given empty, selects the exact form, which then needs both flags, a nodeId of 26 b32 characters, a 32-byte b64 key and a bare `<port>`: anything else, or a member that is missing or has another key, is refused with a message on stderr before the command listens or dials (exit 2 for usage, 1 otherwise). Each session's handshake requires the far end to hold that Noise key. `--node` and `--noise` may each be given once; a second one is a usage error. The exact form writes no `pen-ready` or path line. Both forms write one line to stdout once they listen and before they accept a connection, `forwarding 127.0.0.1:<localPort> -> <name>:<port> (Ctrl-C stops)` LF, so a program that started the forward knows the port is its listener (it keeps reading stdout). With `--stop-on-stdin-eof` the forward stops, with exit 0, once its stdin ends: the program that starts it keeps stdin open, so its exit or crash ends the forward too, also before it listens. Like the name form it stops when the node's view, watched through its running daemon, shows either end revoked (with no daemon running there is no view to watch, and a forward that started then learns of no revocation). It changes nothing on the wire.

Since v1.9 the ready line is followed, in the same write, by exactly one path line naming the path the session won:

`pen-path v1 direct <class>` LF, where `<class>` is the winning direct candidate's address class: `tailscale` (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`), `lan` (RFC 1918, `fc00::/7`, link-local, loopback) or `other`; or

`pen-path v1 relay <url>` LF, with the relay's URL reduced to scheme, host, port and path (never userinfo, a query or a fragment), or `pen-path v1 relay` LF when the URL does not parse, has no host, or is longer than 512 bytes or holds a space or a control character. A reader drops userinfo, a query and a fragment from any URL it is given all the same.

A session never changes path: a pipe that reconnects is a new pipe with its own path line. A reader takes only the line right after the ready line, ignores a path line with another version or another first word, and treats a missing one (a pipe older than 1.9) as an unknown path, never as `direct`. Nothing else is promised about stderr after the path line.

### Service dial (v1.13)

A program on the machine can open a service stream to a member through the running node instead of starting a `goat2-pen pipe` for it. It connects to `control.sock` (after checking the folder's `channel`) and sends:

`{"op":"service.dial","nodeId":<nodeId>,"noisePub":<noisePub>,"name":<service>}`

The member is taken exactly as the exact pipe takes it: it must be in the node's view with exactly that nodeId and exactly that `noisePub` text. The node opens the kind `0x01` service session the exact pipe opens (the same direct candidates and relays, racing them, with the node's entitlement) and answers exactly one line:

- `{"t":"ready","nodeId","noisePub","path"}`: the far end proved it holds that Noise key (what the ready line states); `path` is the path line the exact pipe would write, without its LF (section "Exact dial and the ready line"). The connection is now the stream.
- `{"t":"refused","error"}`: no member with that nodeId and key, or it was revoked during the dial, or this node is no longer a member.
- `{"t":"failed","error"}`: the dial was made and failed.
- `{"t":"busy","error"}`: 512 service streams are already open; nothing was dialed.
- `{"error"}` with no `t`: a malformed request, refused before anything was dialed. A node older than 1.13 answers `{"error":"unknown op \"service.dial\""}`.

**Offline memory.** The node remembers for `service.dial` alone which relays just answered that a member is offline, so a program that keeps asking does not open a new relay connection each time. An entry belongs to a relay origin, a nodeId and a Noise key. Two dials in a row that a relay ended with 4404 before message 2 make one, for 5 s; each further 4404 doubles that up to 30 s, and a `goat2-raft` stream never waits longer than 1 s, since Raft paces its dials to an unreachable member itself. A wait ends as soon as either the wall clock or a clock that nobody sets shows it as over, so setting the clock back never makes it longer. Dials that overlap count as one, and any other end of the socket starts the count again. A remembered relay is not dialed and counts as failed with 4404 at once; direct candidates are always dialed. When nothing else is left the answer is the same `failed` as for a dialed member that is offline. The member and its key are checked against the view first, on every request. Everything is forgotten when an uplink comes up, after a wake from sleep, and when the machine's addresses, the relay list, the entitlement or the view change; an inbound session from a member forgets that member. A dial that started before that cannot add an entry. A dial that ends 4404 with every relay it raced held offline this way shows the member offline, as a failed push does, unless the member was seen since the dial started; one 4404, a relay that ended the socket any other way or could not be reached, and a dial the program gave up do not. A `ready` answer shows the member online, as a session from it does. The other ops, member pushes, joins and account sessions neither read nor write the memory.

A client sends nothing more until the answer; a connection that ends before the answer cancels the dial (the node keeps up to 64 KiB of bytes sent early as the stream's first bytes and still notices the end; more than that ends the dial without an answer). After a ready answer the two directions differ:

- **Node to program**: the member's bytes, raw. The member's FIN half-closes the socket's write side (the program reads EOF).
- **Program to node**: frames of a 4-byte big-endian length followed by that many stream bytes (at most 1 MiB per frame). A zero-length frame is the program's FIN. After it the program keeps the socket open and sends nothing more; it closes the socket once it has read to EOF.
- A socket that ends anywhere else (before the FIN frame, inside a frame, or after the FIN frame while the stream still runs), or a byte after the FIN frame, aborts the session: the program dropped the stream, and the node closes the session as a pipe whose process is killed would. The stream ends cleanly when both FINs were sent; any error closes the session and the socket.

The node counts the stream's bytes itself, under the path it won (as for sessions it accepts; a relay it does not list counts as `""`). It closes the stream with 4401 when the member is revoked or this node is no longer a member, and ends every stream when it stops; each of these also closes the socket, so a program that stopped reading cannot hold a stream open. A service stream holds none of the 512 control connections (section "Local control socket"): it gives its connection's place back once its op is known and holds one of 512 service stream places instead, with no 5 s bound on its writes. `status` lists `"service.dial/1"` in `features`.

**Direct only (v1.20).** `{"op":"service.dial.direct","nodeId","noisePub","name"}` is `service.dial` that races only the member's direct candidates (section "Direct listener", dialing) and never a relay, so a `ready` answer always carries a `pen-path v1 direct` path. A member whose view entry gives no dialable direct candidate is answered `{"t":"failed","code":"no_direct_path","error"}` at once, with nothing dialed; candidates that all fail are `failed` without a code. Everything else (answers, framing, counting, ending) is as above. GOAT's host asks it for a link it holds through a relay, to learn whether that link can move to a direct path; it never falls back to the exact pipe for it. A node older than 1.20 answers `{"error":"unknown op \"service.dial.direct\""}`, which the host reads as "no direct upgrade". `status` lists `"service.dial.direct/1"` in `features`.

**Primary relay only (v1.21).** `{"op":"service.dial.primary","nodeId","noisePub","name","relay"}` is `service.dial` that races only this node's primary relay, the first in its `config.json` list: never a direct candidate, another configured or learned relay, or a fallback relay, so a `ready` answer always carries a `pen-path v1 relay` path naming the primary. `relay` is the relay the caller's current session runs on, as that session's path line named it. When it has the primary's origin, is empty, or this node has no configured relay, the answer is `{"t":"failed","code":"no_better_path","error"}` at once, with nothing dialed. A primary that cannot carry the session now is `failed` without a code. Everything else (answers, framing, counting, ending) is as above. GOAT's host asks it, after a direct-only dial found nothing, for a link it holds through another relay, so a link that fell onto a slow fallback relay while the primary blinked moves back once the primary carries it again (make-before-break, as the direct upgrade); it never falls back to the exact pipe for it. A node older than 1.21 answers `{"error":"unknown op \"service.dial.primary\""}`, which the host reads as "no better path". `status` lists `"service.dial.primary/1"` in `features`.

GOAT's host tries `service.dial` first (on Windows too, over the same AF_UNIX control socket, used only when its file admits this user alone) and runs the exact pipe, unchanged, whenever the node opened nothing: no socket, a socket that ends before any byte of an answer, an unknown op, a plain `{"error"}`, `busy`, when `GOAT2_PEN_UDS_DIAL=0` (the host's kill switch) and when `GOAT2_PEN_RELAYS` (Dev `GOAT2_DEV_PEN_RELAYS`), which only the pipe reads, is set. `refused`, `failed`, an answer for another member, a malformed or cut-off answer and its 25 s deadline end the open without a pipe. `goat2-pen pipe` stays as it is for ssh and every other caller.

## Direct listener

A node also accepts client sockets directly, without a relay (Options `DirectListen`). Its listener serves the client path of a relay for this node only, so a dialer reaches it exactly as it reaches a relay where the node is online: each WebSocket is one session, carrying Noise messages as binary messages. The Noise handshake authenticates; the listener admits sockets, never members.

**Default.** `goat2-pen up` runs no listener (v1.12; owner decision 2026-12-07, docs/design/pen-lan-off.md). With `GOAT2_PEN_DIRECT` (Dev `GOAT2_DEV_PEN_DIRECT`) set to `lan` or `on` it runs the listener on every interface at the channel's default port (`:47021`, Dev `:47022`) and then admits TCP connections only from peers on private networks: loopback, RFC 1918, link-local, `100.64.0.0/10` and `fc00::/7` (Tailscale's `fd7a:115c:a1e0::/48` included); any other peer is closed at accept, before a request is read. Another address listens there and admits every peer; unset, `off`, `none`, `false` or `0` runs no listener. GOAT's host sets the variable from the person's setting and changes it live with `direct.set` (below). A port that is taken is logged once and the node runs on its relays. Every session still needs a Noise handshake with a key the node admits (a member, a listed service client, or a service invite's psk): any other key is closed 4401 before message 2 and reaches no service.

**Switch (v1.12).** `GOAT2_PEN_DIRECT` takes `lan` or `on` for the private-peer listener above. On Windows the node never listens beyond loopback and runs no LAN discovery, whatever `GOAT2_PEN_DIRECT` says: a wildcard or LAN address runs no listener, and `direct.set` `lan` for one answers `failed`; a loopback address (`127.0.0.1`, `::1`) still listens there, without LAN discovery. The control op `{"op":"direct.set","lan":<bool>}` opens or closes the listener while the node runs: `true` listens on `GOAT2_PEN_DIRECT`'s address, or the channel's default port with private peers only when that says `off`; `false` closes it and every live session on it (their peers reconnect over a relay). Opens and closes are serialized, the signed `addrs` record is withdrawn or republished at once, and LAN discovery (mDNS) runs only while the listener does, from startup on. The answer and the `status` op carry `direct`: `"off"`, `"failed"` (with `directError`) or the listening address; snapshots carry `direct` and `directError` too. A `direct.set` before the node runs or once it is stopping is refused. `lanAdvice` (`"off"` or `"lan"`, absent while undecided) is the run's advice for the host's switch: `"off"` once any relay uplink has been up during the run (even briefly); after 3 minutes with none up, `"lan"` when another member, a live invite, a paired phone, a pairing code or a listed browser (v1.22) reaches the node, `"off"` otherwise; a deletion hold counts as no relay, and starting an account deletion forgets a relay seen up. Once decided the advice follows the node: `"off"` while a relay uplink is up or was up within the last 3 minutes, `"lan"` when none was and something reaches the node directly, `"off"` otherwise; the host adopts only the first advice it sees, later ones change only the reason it shows. The node lists `"direct.set/1"` in `status`'s `features`. A node older than 1.12 refuses the op as unknown, and its `status` and snapshots carry neither field.

**Modes (v1.16).** `{"op":"direct.set","mode":"off"|"tailnet"|"lan"}` sets the listeners' mode; `mode` wins over `lan`, and a request with neither means `off`, so a program may send `lan` beside `mode` (true only for `lan`) and a node older than 1.16, which ignores `mode`, never opens a wildcard listener it was not asked for. Any other `mode` is refused. `off` runs no listener and no LAN discovery. `lan` is the switch's `true` above. `tailnet` listens on this machine's Tailscale addresses only, one listener per address (IPv4 in `100.64.0.0/10` or IPv6 in `fd7a:115c:a1e0::/48`, each only on a Tailscale interface: `tailscale*`, or a macOS `utun` with MTU 1280; neither range alone is enough), at `GOAT2_PEN_DIRECT`'s port or the channel's default port, admitting private peers only; never on the wildcard address, never on a container, VM or bridge interface (`bridge*`, `docker*`, `veth*`, `br-*`, `virbr*`, `vmnet*`, `vboxnet*` and the like) or another VPN's macOS `utun` whatever addresses it holds, and with no LAN discovery. With no Tailscale address the answer is `failed` with a `directError` that says so. While in `tailnet` the node re-reads its interfaces every few seconds and follows a changed set of Tailscale addresses (closing listeners on addresses that left, opening new ones) only once the set has stayed unchanged for 15 s, so an interface that flaps never re-signs the `addrs` record. In `lan` the Tailscale addresses the `addrs` record carries follow the same rule. The record always carries the set last applied this way, never what the interfaces show at the moment of a check (a check after a wake from sleep, while Tailscale reconnects, signs nothing new). Changes the node applies this way (listeners and record together) are budgeted: 4 at once, then one more every 2 hours (at most about 12 a day whatever the flap period, since a lineage keeps its 144 ordinary records for good); a settled change without budget waits for it, at most 2 hours. Withdrawing every address when Tailscale disappears needs no budget, so dead addresses are not left advertised. A `direct.set` is never budgeted. The `addrs` record and the `addrs` stream carry only addresses a listener serves: a tailnet node's Tailscale addresses, never its LAN addresses or configured `DirectAddrs` it does not listen on. `GOAT2_PEN_DIRECT=tailnet` starts the node in `tailnet`. When a node's listeners come on from none (a `direct.set` from `off`, or `tailnet` finding its first address) it forgets which of its members a relay won its last race to (section "Direct listener", dialing), so its next dials give the direct candidates their head start again. The answer, `status` and snapshots carry `directMode`, the mode in force; `direct` is then the first listener's address. The node lists `"direct.mode/1"` in `status`'s `features`. A node older than 1.16 answers without `directMode`.

**Tailscale serve on Windows (v1.17).** Windows never listens beyond loopback. Its `tailnet` mode listens on `127.0.0.1` at the port above (the *backend*) and asks Tailscale to forward that TCP port on its Tailscale addresses to it with `tailscale serve --bg --tcp=<port> tcp://127.0.0.1:<port>`, run without a console window; tailscaled already holds the tailnet, so no new program listens on a LAN or public interface. The node protects what it did not add and adds nothing over it: it reads `tailscale serve status --json` first and adds its route only when Tailscale serves nothing on that port; exactly that forward (no TLS termination, no PROXY protocol) is used as it is; anything else on the port (another forward, HTTP or HTTPS, a web handler, a Funnel, a foreground serve, a Tailscale Service handler) is left as it is, the backend closes, and the answer is `failed` with a `directError` that says so (as is a CLI that cannot run). The node names each route it adds in `tailscale-serve.json` in its state folder (a list of port and target) before adding it, decides every named route on its own (one named for another port is removed, or stays named when that fails, and never makes the node own a route on the new port), removes it (`tailscale serve --tcp=<port> off`) when the mode leaves `tailnet` and when the run ends, only while Tailscale still holds exactly that route, and removes a route an earlier run left at its next start unless that start is in `tailnet` (then it is adopted); a matching route the file does not name is someone else's and is never removed. Advertised endpoints (the `addrs` record, the `addrs` stream, `direct` in the answer) are the Tailscale addresses the route covers, never the backend. Every minute the node reads the route again: one someone removed is added again, one someone replaced ends the frontends with the same `failed`, and a refused route is asked for again only after a minute. All direct sessions then reach the node from loopback, so the per-address caps and handshake buckets count them together. Reading the config and changing it are separate CLI calls, so a handler someone adds in between can still be replaced or removed by the node; the window is one CLI call long. The node lists `"direct.serve/1"` in `status`'s `features` on Windows only; a node older than 1.17 answers `failed` for `tailnet` on Windows.

**LAN addresses and error codes (v1.19).** In `lan` a node hands out (the `service.invite` answer, the `addrs` stream, LAN discovery) only its *LAN addresses*: private IPv4 addresses (RFC 1918) on an interface that is up and running (has a link), and is not loopback, point-to-point, or a container, hypervisor or VPN adapter by name (`docker*`, `br-*`, `veth*`, `virbr*`, `vmnet*`, `vboxnet*`, `bridge*`, `cni*`, `utun*`, `tun*`, `tap*`, `wg*`, `ppp*`, `zt*`, `tailscale*`, and Windows adapters whose friendly name holds `vEthernet`, `Hyper-V`, `WSL`, `VMware`, `VirtualBox`, `VPN`, `Docker`, `Bluetooth`, `Loopback` or `Local Area Connection*`, among others); never link-local (`169.254.0.0/16`, `fe80::/10`) or public. They are ordered with the interface that holds the default route first (the source address a UDP socket connected toward `192.0.2.1` gets; nothing is sent), then Wi-Fi and Ethernet by name (`en*`, `eth*`, `wl*`, `Wi-Fi`, `Ethernet`), then the rest. Before a LAN address goes into the `service.invite` answer or the `addrs` stream, the node's *self-probe* asks its own listener `GET /v1/node` on that address (1 s, no proxy, no redirect) and expects its own `node`; an address that fails is left out, and a verdict is kept for 45 s; LAN discovery runs no probe of its own and leaves out an address whose kept verdict is a failure. A verdict from a probe that was still running when the listener closed is dropped, so a new listener on the same port is probed afresh. The probe proves the listener serves the address (an address that left the machine, or another program bound to that address and port, fails it); it cannot prove an inbound firewall admits other machines, since a machine's traffic to its own address does not cross it. While a `lan` wildcard listener runs, the node diagnoses its LAN addresses right after it opens and then every 30 s, and publishes a snapshot when the diagnosis changes (`direct.set`'s answer may come before the first one): with none at all, `directError` says so and names up to four addresses it skipped and why, with `directErrorCode` `lan_no_address`; when every one failed the self-probe, it names the address, the error and what to check, with `lan_unreachable`. `direct` then stays the listener's address (it still serves Tailscale and configured addresses), so a program tells this warning from a failure by `direct`. `status`, snapshots and `direct.set`'s answer carry `directErrorCode` beside `directError` whenever a code applies: `windows_relay_only` (`lan` on Windows, rule 3; also at startup, where `direct` is then `failed`), `port_in_use`, `port_forbidden` (on Windows the text names `netsh interface ipv4 show excludedportrange protocol=tcp`: Hyper-V, WSL and Docker reserve port ranges), `address_unavailable`, `listen_failed`, `no_tailnet`, `lan_no_address`, `lan_unreachable`; absent otherwise. A node older than 1.19 sends no code and hands out every private address of every interface.


**Endpoints.** `GET /healthz` answers `{"ok":true,"direct":true}`. `GET /v1/node` (v1.10) answers `{"node":<nodeId>,"noisePub":<noisePub>}` (section "Code join"). `/v1/client/<this nodeId>` upgrades (a request without an `Upgrade` header gets 426). Every other path is 404. The listener does not follow the relay's `?channel=` parameter and sends no OPEN or CLOSE frames.

**Limits** (the relay's limits for one node):

| Limit | Value | Effect |
|---|---|---|
| TCP connections in all | 1024 | closed at accept |
| TCP connections per address (IPv4 address, IPv6 /64) | 544 (512 + 32) | closed at accept |
| Pending sockets (before the node's first message) | 64, at most 32 from one address (an IPv4 address, an IPv6 /64) | HTTP 429 |
| Upgrades | 64 per address, refilling 16 per second; 256 in all, refilling 64 per second; a confirmed session of a member, a listed service client, or a pairing or join with its invite gives its token back (an account session does not) | HTTP 429 |
| Active sockets | 512 | 4429 when the node answers |
| Silence before the client's first message | 3 s | 4408 |
| Pending time | 10 s | 4408 |
| Idle time (any message resets it) | 90 s | 4408 |
| Keepalive after the node's answer: a WebSocket ping control frame every 1 s, its pong due within 3 s (time this machine itself was stalled does not count) | 3 to 4 s | the connection is cut with a TCP reset |
| Keepalive of an idle phone that asked for adaptive pings (`pen-direct-keepalive: adaptive/1` in the upgrade, answered with the same header; the phone then sends the text `idle` or `active`): a ping after 15 s of silence, its pong due within 4.5 s | 20 s | the connection is cut with a TCP reset |
| One write | 10 s | 4408 |
| Client messages before the node answers | one, at most 4096 bytes | a second one: 4408; a longer one fails the WebSocket read limit and ends the socket |
| Message size after the answer | 1 MiB | |
| Request headers | 8 KiB, read within 10 s; no keep-alive | |
| Closing handshake | 2 s, then the TCP connection is cut | |

Text `ping` is answered `pong`; acknowledgements are accepted and ignored (TCP paces the socket); any other text closes with 1003. An empty binary message closes with 4400. A node stopping answers new upgrades with 503.

**addrs record.** A node with a direct listener publishes its stable addresses in an `addrs` record: the listener's port with its Tailscale addresses (`fd7a:115c:a1e0::/48`, or `100.64.0.0/10` on an interface named `tailscale*`, or on a macOS `utun` interface with MTU 1280 that also holds a Tailscale IPv6 address) and any addresses configured for it (Options `DirectAddrs`); a listener bound to one IP publishes only that IP. At most 8, sorted, each in canonical form: an IP literal without zone (IPv6 in brackets, IPv4-mapped IPv6 not allowed) and a port 1 to 65535, written exactly as the canonical `ip:port` text (`100.64.1.2:47021`, `[fd7a:115c:a1e0::1]:47021`). Changing addresses are left out on purpose: a lineage keeps a fixed number of records. The node checks every hour and when it joins another mesh, and signs a new record only when its published list differs (an empty record withdraws earlier addresses; none is signed when nothing was ever published and nothing would be).

**LAN discovery.** A node also advertises itself on the LAN by mDNS as `<nodeId>._pen._tcp.local.`: its SRV names the direct listener's port (0 when none runs), its TXT holds `node`, `mesh` and `caps` (`direct,relay` with a listener, else `relay`), and its A/AAAA records hold only its LAN addresses (section "Direct listener", LAN addresses, v1.19), the default route's first and without one whose self-probe failed, then its Tailscale addresses (as a tailnet listener would bind them); before v1.19 every address on a private network (RFC 1918, link-local, `100.64.0.0/10`, `fd7a:115c:a1e0::/48`). A node with no such address sends no record. It re-reads its addresses on every browse cycle (30 s) and announces a changed record; a record that lost its last address is withdrawn with a goodbye. Members dial a peer's advertised addresses as direct candidates; a phone browses `_pen._tcp` and dials the record whose `node` is its paired node. An advertised address is a hint: only the Noise handshake with the node's key proves who answered.

**Direct addresses (v1.5).** LAN discovery may never reach the phone (a host's own mDNS multicast can be blocked, as under macOS Local Network privacy, while inbound TCP to its listener still works), so a node also tells its paired phones where to dial it. A phone opens a kind `0x01` session with payload `{"v":1,"stream":"addrs"}`, on any path. The node admits it before message 2 only if the current `goat2` registration lists the key, the key is neither a member nor a revoked member, and a phone slot is free (held until the session ends); no free slot is 4429 (section "Phone slots"), anything else is 4401, which is also what a node older than 1.5 answers, so a member, an unlisted key or an unauthenticated caller learns nothing here (a `service` dial that asks for an explained refusal does learn whether the registration holds a vouched list, section "Service clients"). After the key confirmation the node checks again (the registration is still current and still lists the key, which is still not a member) and sends exactly one record, whose plaintext is one JSON line of at most 1024 bytes, `{"v":1,"addrs":[...]}` LF, and closes with 1000; the initiator sends nothing after the key confirmation. `addrs` holds 0 to 16 distinct canonical `ip:port` texts (the addrs record's form): the addresses the node's addrs record would hold now, sorted, then the node's LAN addresses that passed the self-probe, in their order (section "Direct listener", LAN addresses, v1.19; before v1.19 the whole list was sorted and held every private-network address except link-local ones), each with the direct listener's port. A listener bound to one IP gives only that IP; a node without a listener answers an empty list. A receiver ignores unknown members and refuses the whole answer when it is not one line, `v` is not 1, `addrs` is missing or not an array, or an address is not canonical or repeats.

**Relay refresh (v1.11).** A phone keeps its pairing QR's relays, so a node that moved to another relay would be looked for on the old one first. The answer may therefore also carry `"relays":[...]`: the node's configured and learned relays (section "Several relays", relay recovery) that are on its channel's allowlist (section "Relay allowlist"), each once, spelled as the allowlist spells it (the pairing QR's `https://` form). The node drops trailing relays until the complete line, LF included, fits the 1024 bytes above, and omits the member when none fits, so a phone older than 1.11 (which ignores the member) still accepts the answer. A phone keeps only relays on its own allowlist, in the allowlist's spelling; it keeps a nonempty list with the node's entry (bound to `noisePub`, forgotten with the node like the addresses below) for at most 7 days after the answer that carried it, and its next dials race those relays together with its saved relays from the start, listed first and each relay once (a trailing slash ignored), so the node's current relay no longer waits for the saved ones to fail (section "Several relays", fallback relays). A missing, malformed, empty or wholly unlisted member changes nothing the phone saved and does not extend the kept relays' 7 days, so a node older than 1.11 keeps working with the QR's relays.

The phone keeps an answer per node, bound to the node's `noisePub`, for at most 7 days and for at most 32 nodes (the oldest answer leaves first), in its own no-backup storage, and on the next dial races the addresses it can dial (private and overlay ranges, as for LAN discovery hints) beside those hints and the relays. An answered address is a hint like an advertised one: a session on it needs the Noise handshake with the node's key. The phone asks after a session that a relay won (at most one ask per node at a time and one every 30 s) and after a direct win when its entry is missing or older than a day. A relay win with cached addresses in the race drops the node's addresses before asking again, and an empty answer drops them; the entry itself goes once it holds neither addresses nor relays (relay refresh above); a dial the node refuses with 4401 (the phone is no longer listed) forgets the node, except the node's `unregistered` answer (v1.15: GOAT there is restarting), which keeps the entry, and so does unpairing; a dial that was under way when the phone unpaired a node changes nothing when it ends. An ask that gets no answer (an older node, a refusal, no path) changes nothing and reports no error: the phone stays on its relays.

**Dialing.** A dialer takes a member's direct candidates from its view entry: `ws://<addr>` for each address that is not loopback, link-local, multicast or unspecified. It races them together with the relays: direct candidates start at once, relays join after 100 ms or as soon as every direct candidate failed. When a relay won the dialer's last race with direct candidates to the same node, the relays start together with the direct candidates (each dialing process remembers this per node, for at most 1024 nodes, until a direct candidate wins again). A direct dial follows no redirect and uses no HTTP proxy. A session that wins on a direct candidate is labelled `direct` (in traffic counts, the member's `relay` in `ls`, and phone slots).

**Close codes on a direct path are not the node's.** The socket is plain `ws`, so anyone on the path could send a close. A close on a direct candidate before message 2 verifies is that candidate's failure only, never the race's answer; a close after a direct win carries no code into the result (`DirectPathError`). A push over a direct path reports a close as an error, never as the member's refusal. A joiner's first syncs hold a sync over a direct path to half the time left and retry it over the relays when it fails, so a refusal (4401) is only believed from a relay.

## Relay metering

A relay may meter traffic per account. Until accounts exist at the relay, each node id is its own account.

**Channel.** A client declares a session as control by dialing `/v1/client/<nodeId>?channel=control`. Clients declare control for `mesh`, `join`, `account`, `service-pair` and `addrs` sessions and for `service` sessions to `goat2` and `goat2-raft`; `tcp` sessions and every other service (terminals, files) are metered. The uplink never declares a channel.

**Allowance.** With a monthly cap set (`--metered-cap-mib`), each account may move that many metered payload bytes per UTC calendar month, both directions together. Control sessions are never refused or ended for the cap; they draw on a free control allowance: a bucket of 32 MiB that refills at 8 KiB per second (`--control-burst-mib`, `--control-rate-kib`). Control bytes past the bucket count as metered, and the relay logs each such session once (`control-over` line, for listed nodes).

**Over the cap.** An account at or past its cap gets no new metered session: the client is closed with 4430 before OPEN. A metered message is forwarded while the account is below its cap; the message that reaches the cap still goes, and then every metered session of the account ends with 4430 after what it has queued (the cap is passed by at most one message per node). A metered message that arrives when the account is already at its cap ends its session and every other metered session of the account with 4430. Control sessions keep working. Only payload bytes count, and only once the node has answered; the first message of a pending session is not counted.

**Accounts table.** The relay keeps at most 2^20 accounts; idle accounts (nothing metered this month, a full control bucket, no open sockets) are pruned at most once a minute when it is full. A metered session for a node that gets no account closes with 4429; control sessions still open. Month and day counters only roll forward, so a clock set back never resets a cap.

**Persistence.** `--meter-state <file>` (with a cap) saves the counts every minute when they changed and at shutdown, and restores them at start: `{"v":2,"accounts":[{"id","month":"YYYY-MM","day":<UTC days since 1970>,"used","toNode","fromNode","controlFree","controlOver","tokens","refilledMs"}...]}`. Persisted keys are namespaced as `acct:<accountId>` (1 to 128 ASCII chars `[A-Za-z0-9][A-Za-z0-9._:-]*`, no `..`) or `node:<nodeId>`; on restore, legacy unprefixed `<nodeId>` and `<accountId>` (length >= 3) keys are normalized to `node:<nodeId>` and `acct:<accountId>` respectively. A file that does not parse, has another `v`, more than 2^20 accounts, a bad id, a duplicate (after normalization), a month or day more than one day ahead of now, a negative allowance or a count above 2^62 is refused, so the relay never starts with silently zeroed counts.

## Relay allowlist

Each build carries the list of relays its clients may dial (`crates/goat2-pen-proto/src/pen/relays/`): `release.txt` for release and `dev.txt` for Dev, one URL per line, `#` starting a comment, blank lines skipped. Every entry is `https` on port 443 with no path and at most 64 bytes. A phone refuses a pairing code that names a relay outside its channel's list, and a host builds pairing codes only from its own list. Both lists currently hold `https://goat2-pen-relay.pos090001.workers.dev`, `https://pen-relay.pos090001.workers.dev` (the relay the owner's mesh runs on; GOAT 1's phone allowlist holds it too), and `https://158-180-76-7.sslip.io` (Oracle Seoul dedicated Pen 2 relay).

## Test vectors

| File | Covers |
|---|---|
| `identity.json` | nodeId and fingerprint from fixed keys |
| `relay.json` | challenge message, signature and answer; relay origins; frames; acknowledgements |
| `session.json` | IK (kind 1) and IKpsk2 (kind 3) transcripts with fixed ephemerals, handshake hash, key confirmation, records, join psk and invite id; `ikHybrid` (v1.14): a kind 1 hybrid transcript with a fixed ML-KEM-768 seed and encapsulation randomness, its ciphertext, KEM record, shared secret and hybrid keys |
| `stream.json` | stream records and refusal cases |
| `mesh.json` | identities, a founder card and found record with exact bytes, mesh id, a replay with a fork and a compromised revoke |
| `owner.json` | Pen 2 (`v: 2`) signed owner records, `(lamport, updatedAt, signerNodeId)` tie-breaking, singleton compaction, and `accountId` / `avatar` accept and reject cases |
| `token.json` | version 1 and 2 invite tokens, valid and invalid |
| `login.json` | login proofs, an assertion and check cases |
| `fleet-reset.json` | the fleet reset message and proof, with and without an old mesh |
| `service.json` | the three local delivery lines for member, client and pairing callers, and refusal cases |
| `servicepair.json` | service invite id, psk, pairing transcript, SAS and codes |
| `http1-rules.json`, `http1-malformed.json`, `websocket-rules.json`, `websocket-malformed.json` | rules and malformed inputs for HTTP/1.1 and WebSocket client decoders written for clients that implement their own (the Go code uses library implementations) |

Vectors use the release labels (P = `goat2-pen`).

## Versions

The code marks what each protocol version added in its comments, vectors and messages:

| Version | Added |
|---|---|
| v1.0 | The relay (`pen-relay/1.0`): uplink authentication bound to the relay origin, the session mux with frame types 1 to 3 (4 to 7 reserved), acknowledgements and windows. Noise sessions of kinds `0x01` and `0x03`, `tcp` streams, mesh records `found`, `admit`, `revoke`, `name`, `hostkeys`, mesh sync without a version announcement, invite tokens and joins. |
| v1.1 | Accounts: the login service, kind `0x04` account sessions and checks, `account` and `lock` records, admits via Google, queued requests, and the `"pen":"1.1"` announcement in sync hellos that gates the new record types. |
| v1.2 | Services: kind `0x01` `service` streams, registration on the control socket, local delivery (`PENSVC/1`) with the member identity line. A node older than 1.2 refuses a service stream with 4401. |
| v1.3 | Service clients and service invites: ops on the registration (`service.clients`, `service.invite`, `service.invite.cancel`), the client and pairing identity lines, the `service-pair` handshake, phone slots. |
| v1.4 | The direct listener and the `addrs` record; relay metering with the `channel=control` declaration and close code 4430. |
| v1.5 | The `addrs` stream: a phone the `goat2` registration lists asks the node for its direct addresses (section "Direct listener"). A node older than 1.5 refuses it with 4401 and the phone stays on its relays. |
| v1.6 | A handshake that finds no free phone slot is refused with 4429 (section "Phone slots"). A node older than 1.6 refuses it with 4401, which a phone cannot tell from a key the node no longer lists. |
| v1.7 | The `service.invite` answer carries the node's direct candidates (`direct`), and pairing QR version 2 carries up to 4 of them and allows a code with no relay (section "Pairing QR"). A node older than 1.7 answers without `direct`, and its program writes version 1. |
| v1.8 | Explained refusals: a kind `0x01` payload may carry `"refusal":1`, and a node then explains a key that its `goat2` registration's applied and vouched list (`service.clients.vouch`) does not name as `unlisted` in message 2 before its 4401 (sections "Explained refusal" and "Service clients"). A node older than 1.8 refuses the vouch as an unknown op and refuses dials with the plain 4401; an initiator that does not ask, and every list not vouched for, get the plain 4401 from every node. |
| v1.9 | The exact pipe's path line after its ready line (section "Exact dial and the ready line"): `direct` with the address class, or `relay` with the relay's URL (no userinfo, query or fragment). An older pipe writes only the ready line, and its reader shows the path as unknown. |
| v1.10 | Code join: `GET /v1/node` on the direct listener, the `join-code` stream and the ops `join.code`, `join.code.watch` and `join.code.answer` (section "Code join"). A node older than 1.10 answers 404 to `/v1/node`, refuses the stream with 4401 and the ops as unknown. |
| v1.12 | The direct listener's switch: `GOAT2_PEN_DIRECT` values `lan` and `on`, op `direct.set`, `direct` and `lanAdvice` in `status` and snapshots, feature `direct.set/1` (section "Direct listener", switch). A node older than 1.12 refuses the op as unknown and reports neither field. |
| v1.13 | Service dial: op `service.dial` opens a service stream through the node on its control connection, with framed program bytes, feature `service.dial/1` (section "Service dial"). A node older than 1.13 refuses the op as unknown and the program runs the exact pipe. |
| v1.14 | Hybrid key exchange: the payload member `pq`, the accepting message 2, the KEM record, the hybrid keys and the policy `GOAT2_PEN_PQ` (section "Hybrid key exchange"). A node older than 1.14 ignores the offer and answers classically; an initiator older than 1.14 never offers and gets the classical handshake byte for byte, except from a node set to `require`, which refuses it with 4400. |
| v1.15 | The `unregistered` explained refusal: a node with no live `goat2` registration tells a phone that asks so in message 2 before its 4401, passing, so the phone tells GOAT quitting, crashing, updating or restarting from removal (sections "Explained refusal" and "Service clients"). A node older than 1.15 answers the plain 4401, which a phone keeps treating as possibly passing; a phone older than 1.15 reads the new reason as a plain 4401. |
| v1.16 | Direct listener modes: `direct.set` `mode` `off` / `tailnet` / `lan`, `GOAT2_PEN_DIRECT=tailnet`, `directMode` in the answer, `status` and snapshots, feature `direct.mode/1` (section "Direct listener", modes). A node older than 1.16 ignores `mode` and follows `lan`, so a program that sends `lan` beside it gets relay only for `tailnet`. |
| v1.17 | Code join through a relay: `join.code` `rendezvous`, op `join.code.relay`, the rendezvous uplink and its first message, `path` in the code line, feature `join.code.relay/1` (section "Code join", through a relay). Tailnet mode on Windows behind `tailscale serve` to a loopback backend, feature `direct.serve/1` (section "Direct listener", Tailscale serve on Windows). |
| v1.18 | Code join by MagicDNS name: `join.code` `address` `<node>.<tailnet>.ts.net:<port>`, resolved only at Tailscale's resolver, every answer in Tailscale's ranges, dialed pinned to the checked addresses, feature `join.code.magicdns/1` (section "Code join", by MagicDNS name). |
| v1.19 | LAN addresses: only private IPv4 on real Wi-Fi and Ethernet adapters, the default route's first, each verified by the self-probe; the `lan_no_address` / `lan_unreachable` diagnosis; `directErrorCode` in `status`, snapshots and `direct.set`'s answer (section "Direct listener", LAN addresses and error codes). A node older than 1.19 sends no code and advertises every private address. |
| v1.20 | Direct-only service dial: op `service.dial.direct` races the member's direct candidates alone, answers `no_direct_path` with nothing dialed when there are none, feature `service.dial.direct/1` (section "Service dial", direct only). A node older than 1.20 refuses the op as unknown. |
| v1.21 | Relay preference and uplink renewal: the first relay a race names gets a 150 ms head start over the later ones (section "Several relays"); op `service.dial.primary` dials this node's primary relay alone and answers `no_better_path` with nothing dialed when the caller's session already runs there, feature `service.dial.primary/1` (section "Service dial", primary relay only); an allowed-to-allowed entitlement refresh renews the uplinks one relay at a time, make-before-break (section "Node side of the uplink"). Entitlement renewal on a live uplink: `cap:1:auth-refresh`, `auth:`, `auth-ok:` and `auth-no:` (section "Entitlement renewal on the uplink"); a relay older than 1.21 offers none and its uplinks are replaced instead. A node older than 1.21 refuses the op as unknown. |
| v1.22 | Browser clients: the `goat2-chrome` registration holds a client list of its own through `service.clients` (section "Browser clients"). A node older than 1.22 refuses the op, and the program offers no remote use from a browser. |
| v1.11 | Relay refresh: the `addrs` answer may carry the node's allowlisted relays, and a phone races them first on its next dial (section "Direct listener", relay refresh). A phone older than 1.11 ignores the member; a node older than 1.11 omits it and the phone keeps its pairing QR's relays. |

Not tied to a version number in the code: the shared epoch (record body version 2, sync announcement `"2.0"`, close code 4509), version 2 invite tokens with several relays, a node's relay recovery (learned and fallback relays, the optional `source` of `relays` entries), bound invites (advertised by the `features` list of `status`), and the feature-gated `/v2/tunnel/<nodeId>` multiplexed client endpoint.

## Implementation notes

Points where the Go code is unusual or inconsistent, recorded so other implementations do not copy them by accident:

1. In a shared-epoch mesh a record's `prev` is meant to hold at most 8 hashes, but the signer adds its admission record after choosing 8, so a record may carry 9. Verifiers allow up to 64, so this is accepted everywhere.
2. On the relay only a `ping` resets a socket's idle timer; on the direct listener any message does.
3. The relay forwards a client's abnormal close code (1006) to the node inside a CLOSE frame, although 1006 is never sent in a WebSocket close frame.
4. Each endpoint meters its own accepted `tcp` and `service` sessions or reports its opened sessions through `pipe`.
5. The node takes the service invite id and psk from the program and never checks that `I` and `P` come from the same secret; a program that sends mismatched values only breaks its own pairings.
6. Code comments call the token prefix `pen1_` and the pending request id "the first 8 characters" of the fingerprint; the code uses `goat2pen1_`/`goat2devpen1_` and 9 characters (8 hex digits and a space).
7. The login proof prefixes and the pairing SAS label carry no channel tag, unlike every other domain separator, so they are the same for release and Dev builds.
