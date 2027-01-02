# Pen protocol, version 1: specification of the lifted client package

This document is Pen's own specification, written from Pen's implementation: the TypeScript package `packages/pen-protocol` (its sources, tests and test vectors) and, for the parts that package talks to, the GOAT 1 Go node (`apps/pen`) and relay worker (`infra/pen-relay`) at commit `916b5ccc1b2`. Every number, label, code and timeout below was read from that code. Where the client package and the node differ, both behaviours are stated. Pen 2 is specified in [pen/protocol/CONTRACT.md](../../pen/protocol/CONTRACT.md); this document keeps the version 1 text.

The package is used by the hosted web client (`apps/web/src/hosted`), the Chrome extension (`apps/chrome-extension`) and, for the frame helpers in `src/wire.ts`, the relay worker (`infra/pen-relay`). GOAT 2 callers pass the protocol prefix `goat2-pen` or `goat2-dev-pen` to the handshake in place of the default `pen` (`src/client/noise.ts`). `src/client/tunnelClient.ts` adds the client side of Pen 2's multiplexed tunnel, which this document does not describe.

Some sections describe modules the package no longer has: identities, the program side of a local delivery, the ready line, the snapshot watch and the login proofs were removed in #5224, and the pairing QR and pairing flow in #7939. "This package" in those sections means the package before that. The vectors `identity.json`, `login.json`, `token.json` and `mesh.json` left with them; Pen 2's own versions are in `pen/protocol/vectors`.

Conventions used throughout:

- **b64u** means base64url (RFC 4648 section 5) without padding. Decoders in this package accept only canonical text: the text must re-encode to itself, so trailing bits are zero and there is exactly one spelling per value.
- **b32** means lowercase RFC 4648 base32 without padding (alphabet `abcdefghijklmnopqrstuvwxyz234567`).
- **u32le**, **u16le**, **u64be** and so on name fixed-width integers and their byte order.
- `||` is byte concatenation. Quoted labels are ASCII bytes with no terminator.
- A "line" is bytes ending in one LF (0x0a). CR is never a line end.

## Identities

A node has two key pairs: an Ed25519 signing key and an X25519 Noise static key.

| Name | Definition | Text form |
|---|---|---|
| `signPub` | Ed25519 public key, 32 bytes (from a 32-byte RFC 8032 seed) | 43 b64u characters in JSON; hex in some vectors |
| `noisePub` | X25519 public key, 32 bytes, of a 32-byte private key clamped per RFC 7748 | 43 b64u characters |
| node id | b32 of the first 16 bytes of SHA-256(signPub) | exactly 26 characters matching `^[a-z2-7]{26}$` |
| mesh id | same 26-character form (rule shared with node ids) | `^[a-z2-7]{26}$` |
| fingerprint | first 20 bytes of SHA-256(noisePub), uppercase hex, ten groups of four separated by single spaces | e.g. `CFA5 70C6 ...` |
| node name | 1 to 32 characters, `[a-z0-9]` first, then `[a-z0-9_.-]` | `^[a-z0-9][a-z0-9_.-]{0,31}$` |
| service name | 1 to 32 characters, a letter first, then `[a-z0-9-]`, and never `pen` | `^[a-z][a-z0-9-]{0,31}$` minus `pen` |

A 32-byte key in text is valid only as exactly 43 characters of `[A-Za-z0-9_-]` that decode to 32 bytes and re-encode to the same text.

`vectors/identity.json` fixes one identity (sign seed 32 x 0x01, Noise private key 32 x 0x02) with its signPub, node id `gr2q7gf5lh6pzfdnurnkvputhm`, noisePub and fingerprint.

## Relay

A relay is a WebSocket server that joins clients to a node by node id. It never sees plaintext: everything a client and a node exchange inside a session is Noise ciphertext.

### Endpoints

| Path | Meaning |
|---|---|
| `GET /healthz` | JSON `{"ok":true,"version":"pen-relay/1.0"}`, `cache-control: no-store` |
| `/v1/node/<nodeId>` | the node's uplink (WebSocket) |
| `/v1/client/<nodeId>` | one client session to that node (WebSocket) |

A path with a node id that is not 26 b32 characters gets HTTP 400; a matching path without `Upgrade: websocket` gets 426; any other path gets 404. The relay keeps one room per node id.

### Relay URLs and the relay origin

Configured relay URLs are `https://` or `wss://` (`http://` or `ws://` only for loopback). The WebSocket URL is the relay URL with `https` mapped to `wss` and `http` to `ws`, any trailing `/` of the path dropped, and the endpoint path appended; query and fragment are removed.

The **relay origin** is `wss://` (for https and wss) or `ws://` (for http and ws), followed by the WHATWG URL host: the host lowercased, IPv6 hosts in brackets, and the port kept only when it is not the scheme's default (443 or 80). `vectors/relay.json` lists five URLs and their origins, for example `wss://Pen-Relay.Example.workers.dev:443/v1/node/x` gives `wss://pen-relay.example.workers.dev` and `ws://localhost:80/v1/node/x` gives `ws://localhost`.

The phone client dials a relay given as a bare origin and appends `/v1/client/<nodeId>`. It accepts only `wss://<host>` with `<host>` in `[a-z0-9.-]+` and no port, or `ws://` to `127.0.0.1`, `localhost` or `[::1]` with an optional port (test relays only). Anything else is refused before a socket exists (error `relay-url`), and so is a node id that is not 26 b32 characters (`node-id`).

### Messages on any relay socket

- Binary messages carry data. One binary message is at most 1 MiB (1,048,576 bytes); the relay closes a socket that sends a larger one with 1009.
- Text `ping` is answered by the relay with text `pong`. Both node and clients send `ping` every 30 s.
- Text `a:<n>` is a cumulative acknowledgement: `n` is the total number of binary payload bytes this side has received from the relay on this socket. It is decimal, without sign, leading zeros, fraction, exponent or spaces, and at most 2^53 - 1 (the parser accepts `a:0` and `a:9007199254740991`, refuses `a:`, `a:-1`, `a:01`, `a:1.5`, `a: 1`, `b:1`, `a:1e3` and `a:9007199254740992`; see `vectors/relay.json`). A receiver sends one each time 64 KiB (65,536 bytes) or more has arrived since its last ack.
- The relay closes a socket with 1003 when it sends text that does not start with `a:` (other than the auto-answered `ping`), and with 4402 when an ack does not parse, goes backwards, or exceeds the bytes the relay actually sent on that socket.

The relay limits what it has sent but not seen acked to a 4 MiB window per socket (4,194,304 bytes).

### The uplink

1. The node opens `/v1/node/<nodeId>`. The relay at once sends a 32-byte random challenge as one binary message. That message counts toward the uplink's acks.
2. The node answers with one 96-byte binary message: `signPub (32) || signature (64)`, the Ed25519 signature over `"pen-relay-v1" || relayOrigin || nodeId || challenge`. The relay origin is computed from the URL the node dialed. `vectors/relay.json` gives a challenge (bytes 0x00 to 0x1f), its message, signature and answer.
3. The relay checks that SHA-256(signPub) yields the node id in the path and that the signature verifies. A wrong answer, or no answer within 10 s, closes the uplink 4403. A valid answer makes this the room's uplink and closes any earlier authenticated uplink for the node with 4409.

On the uplink every binary message is one mux frame: `type (u8) || sid (u32le) || payload`, five header bytes.

| Type | Name | Payload | Direction |
|---|---|---|---|
| 1 | OPEN | empty | relay to node: a new client session `sid` |
| 2 | DATA | one session message | both ways |
| 3 | CLOSE | close code, u16le, exactly 2 bytes | both ways |

Types 4 to 7 are reserved; the node closes the uplink 4402 on them, on an unknown type, on an OPEN with payload, on a CLOSE whose payload is not 2 bytes, and on an OPEN for a sid it already holds. The relay drops an uplink that sends anything but a well-formed DATA or CLOSE (an OPEN from the node included) with 4402. Frame vectors: `0101000000` (OPEN sid 1), `020200000068656c6c6f2070656e` (DATA sid 2, "hello pen"), `03030000003411` (CLOSE sid 3, code 4404), `02ffffffff00ff` (DATA sid 0xffffffff).

Session ids are u32. The relay hands them out from a counter that survives restarts and uplink replacement; past 0xffffffff it wraps to 1, skips 0, and skips every id still live.

The node holds at most 64 live sessions per uplink; an OPEN beyond that is answered with CLOSE 4429. The node treats an uplink on which it heard nothing for two ping intervals as dead and reconnects, with a backoff that starts at 0.5 s, doubles to 30 s, carries random jitter of up to half the delay, and resets after a connection that lasted more than 10 s.

### Client sessions

A client session is one WebSocket at `/v1/client/<nodeId>`. Every binary message the client sends reaches the node as one DATA frame for that session's sid, and every DATA frame the node sends for that sid reaches the client as one binary message. The client never sees mux frames.

- If the room has no authenticated uplink, the relay accepts the socket and closes it at once with 4404.
- Otherwise it assigns a sid, sends OPEN to the node, and marks the session **pending**. A session stays pending until the node sends its first DATA for it. Pending sessions time out after 10 s with 4408.
- At most 8 sessions are pending per node. When a ninth arrives, the oldest pending sessions are closed with 4429 until 8 remain, counting the new one.
- When a pending session would become active while 32 sessions are already active, it is closed with 4429.
- A socket counts as idle 90 s after its accept or after the last `ping` the relay auto-answered, whichever is later, and is then closed 4408. Data does not reset this clock; only pings do, which is why clients ping every 30 s.
- When the relay ends a session itself (4408, 4429), it closes the client with that code and sends CLOSE with the same code to the node.
- When the client's socket closes or fails, the relay sends CLOSE to the node with the client's close code if that code is 1000 to 4999, else 1000 (a failure counts as 1006).
- When the node sends CLOSE for a sid, the relay closes the client socket with that code if the code is 1000 or 3000 to 4999, else with 1000.
- When the uplink goes away, every client session of the room is closed with 4404.

Flow control on the uplink: a session is **light** while its own unacked DATA on the uplink is at most 16 KiB (16,384 bytes); a light session may fill the uplink's whole 4 MiB window. A heavier session may use only 4 MiB minus 16 KiB for each other client session (counting at least one). A client message that would overflow its allowance ends that session with 4408. The relay's own OPEN and CLOSE frames may use 64 KiB of headroom past the window; an uplink that leaves even that unacked is dropped with 4408. Toward a client, a node message that would push the client socket's unacked bytes past 4 MiB ends the session with 4408. Clients therefore must ack.

### The client's relay socket (what this package enforces)

The package talks to the relay through an injected socket factory. The factory must offer no WebSocket extension and no subprotocol, follow no redirect, verify TLS and the host, be able to send any close code from 1000 to 4999, and keep an accurate `bufferedAmount`. (React Native's global WebSocket keeps no `bufferedAmount`, so it is not a valid factory.) On top of that the link enforces:

| Rule | Value | Outcome |
|---|---|---|
| socket negotiated an extension | any non-empty `extensions` | close 4402, dial fails (`relay-extension`) |
| text from the relay other than `pong`, or non-binary data | | close 1003 |
| inbound binary over the cap | > 1 MiB | close 1009 |
| ack | `a:<total>` whenever received minus last-acked >= 64 KiB, counting every binary byte on arrival | |
| keepalive | text `ping` every 30 s while open | |
| messages held before a receiver attaches | 64 messages or 1 MiB | close 4408 |
| outbound message | > 1 MiB | refused before the socket (`message-too-large`) |
| writer wait | `bufferedAmount` >= 1 MiB | `writable()` waits; rechecked every 25 ms |
| outbound overflow | `bufferedAmount` > 4 MiB, or >= 1 MiB for 30 s, or not a finite non-negative number | close 4408 |
| socket events arriving reentrantly during a socket call | more than 64 queued | close 4408 |
| a receiver callback throws | | close 1011, error reported to the platform |
| the socket refuses a send | | link ends 1006, socket closed without a code |
| an error event | | link ends 1006 |

A link's close code is the socket's close code, the code this side sent, or 1006 when the close carried none. Abandoning a dial that has not opened closes the socket without a code; a dial that opens after its race was decided is closed with 1000.

## Sessions

A session is a Noise handshake followed by encrypted records, carried as the binary messages of one client socket (one message, one Noise message or record).

### Kinds and patterns

The first byte of the first message is the **kind**:

| Kind | Name | Noise protocol name | Admitted keys |
|---|---|---|---|
| 0x01 | session | `Noise_IK_25519_ChaChaPoly_BLAKE2s` | members; listed client keys for `service` |
| 0x03 | join | `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` (psk at position 2) | holders of a single-use secret |
| 0x04 | account | `Noise_IK_25519_ChaChaPoly_BLAKE2s` | any key, for an account join |

The hash is BLAKE2s (HASHLEN 32), HKDF is Noise's HKDF over HMAC-BLAKE2s, and the cipher is ChaCha20-Poly1305. The initiator is the client; the responder is the node, whose Noise static key the client must already know (IK).

The **prologue** is `"pen/1" || nodeId || kind`, where nodeId is the responder's 26 ASCII characters and kind one byte. For node `cc5gqlek2e2rhfy6rnliqgvlrm` and kind 0x01 it is hex `70656e2f3163633567716c656b3265327268667936726e6c697167766c726d01`.

### Message 1

On the wire: `kind (1) || e (32) || encrypted s (48) || encrypted payload`. The whole message is at most 4,096 bytes. The tokens are the standard IK first message `e, es, s, ss`; in the psk variant `e` is also mixed into the key, as Noise's psk modes require.

The payload is one JSON object followed by LF, UTF-8, at most 256 bytes including the LF, with no other LF. Its members, in this order and omitted when empty:

| Member | Type | Use |
|---|---|---|
| `v` | number | always 1 |
| `stream` | string | what the session carries |
| `port` | number | `tcp` only: 1 to 65535 |
| `invite` | string | `join` and `service-pair`: the invite id |
| `name` | string | `service`, `service-pair`: the service name; `join`, `account`: the node name |

Streams the node recognises: kind 0x01 `tcp` (port), `mesh` and `service` (name) from members, and `service` from listed client keys (see "Service clients"); kind 0x03 `join` (invite, name) and `service-pair` (invite, name); kind 0x04 `account` (a valid node name). The package builds two payloads itself: `{"v":1,"stream":"service","name":<N>}` (kind 0x01) and `{"v":1,"stream":"service-pair","invite":<I>,"name":<N>}` (kind 0x03).

The responder closes 4400 when message 1 is empty, over 4,096 bytes, has an unknown kind, fails to decrypt, or carries a payload that is not one JSON line with `v` = 1. When it does not admit the session it closes 4401 (or another code its admission picks, such as 4429 for full caps) and sends no message 2. For kind 0x03 it then sets the psk; a failure there also closes 4401.

### Message 2

Exactly 56 bytes: `e (32) || encrypted payload (8 + 16)`, tokens `e, ee, se` plus `psk` for kind 0x03. The only payload a responder sends, and the only one the initiator accepts, is the 8 bytes `{"v":1}` followed by LF. Any other length, a decryption failure, or a different plaintext is **bad-message-2**: the initiator closes 4400. Because a relay could forge message 2, a bad message 2 is not taken as the node's refusal (see "Several relays").

After message 2 both sides Split: the initiator sends with the first cipher state and receives with the second; the responder the reverse. The **handshake hash** `h` is the Noise hash after message 2, equal at both ends.

### Key confirmation

The initiator's first transport record is the key confirmation: an empty plaintext, so 16 bytes of tag, at transport nonce 0. The responder waits for it, closes 4400 if it is not empty or does not decrypt, and opens the stream only after it. Each side bounds its handshake by 10 s, from message 1 to the verified message 2 (initiator) or to the key confirmation (responder); on expiry it closes 4408.

`vectors/session.json` (generated by the Go node with flynn/noise) gives full transcripts with fixed ephemeral keys: kind 0x01 with payload `{"v":1,"stream":"tcp","port":22}` and kind 0x03 with a join payload and psk. Each lists prologue, message 1, message 2, handshake hash, key confirmation, and one record each way at nonce 1.

### Record layer

- Each record is ChaCha20-Poly1305 with an empty associated data and a 12-byte nonce of four zero bytes followed by the 64-bit counter `n` in little-endian.
- A record carries at most 65,519 plaintext bytes, so at most 65,535 ciphertext bytes. A larger inbound record closes 4400.
- After the record that makes `n` a multiple of 2^20 (1,048,576), the key is replaced by REKEY: the first 32 bytes of encrypting 32 zero bytes with the current key at nonce 2^64 - 1 and empty associated data. `n` keeps counting; it does not reset.
- A record that fails to decrypt closes the session 4400. Records are processed strictly in order; there is no replay window.
- This package stops at `n` = 2^53 - 1 (its safe-integer limit) and closes 4400 there.

Once confirmed, the node raises its receive queue for the session from 1 MiB to 16 MiB of queued records (kind 0x04 sessions keep 1 MiB); overflowing the queue closes 4408. This package holds at most 64 records or 1 MiB of plaintext for a session before its stream attaches, and closes 4408 past either.

## Streams

Every confirmed `tcp`, `service` and `service-pair` session carries one byte stream. Each record's plaintext is one stream record:

| Type byte | Name | Rest of the record |
|---|---|---|
| 0x00 | DATA | 0 to 65,518 bytes of stream data |
| 0x01 | FIN | nothing: the record is exactly 1 byte |
| 0x02 | CREDIT | u32le: bytes of DATA the sender has consumed |

Flow control: a sender may have at most 512 KiB (524,288 bytes) of DATA payload in flight, not yet returned by CREDIT. A receiver returns CREDIT for what it has consumed once at least 64 KiB has accumulated, and once more for any remainder when it reaches the peer's FIN. Empty DATA is allowed and changes nothing.

A receiver closes the session:

| Condition | Code |
|---|---|
| empty record, or unknown type | 4400 |
| FIN with extra bytes, or a second FIN | 4400 |
| DATA after FIN | 4400 |
| CREDIT that is not exactly 5 bytes | 4400 |
| CREDIT for more than is in flight | 4400 |
| uncredited DATA beyond 512 KiB | 4408 |

`vectors/stream.json` lists the four well-formed records (`0068656c6c6f`, `00`, `01`, `0200000100`) and these rejections as sequences sent to a fresh receiver that consumes nothing (the window case is nine 65,518-byte DATA records).

A stream ends normally when both sides have sent FIN and the reader has reached the peer's FIN; the session is then closed 1000. The package counts DATA as in flight before sending it and CREDIT as given before sending it, because the answer may arrive before the send returns; a CREDIT that cannot be sent closes the stream 4400. One `write` takes at most 1 MiB and is split into 65,518-byte DATA records; `read` returns at most 64 KiB. Inbound bytes live in one fixed 512 KiB ring. When the Go node's copy ends in error it closes the session with that error's code, or 4404 if it has none.

## Close codes

| Code | Name | Sent by | Meaning |
|---|---|---|---|
| 1000 | normal | anyone | finished, or a race loser |
| 1003 | unsupported | relay, client | unexpected text on a socket |
| 1006 | abnormal | local only | the socket ended without a close code |
| 1009 | too big | relay, client | a binary message over 1 MiB |
| 1011 | internal | this package | a receiver callback threw |
| 4400 | crypto | node, client | handshake or record failure, malformed stream record |
| 4401 | not admitted | node | the responder does not admit this key or stream |
| 4402 | relay protocol | relay, node, client | malformed frame or ack, reserved frame type, negotiated extension |
| 4403 | relay auth | relay | the uplink answer failed or did not arrive within 10 s |
| 4404 | offline | relay, node | no uplink for the node, or the node could not deliver the stream |
| 4408 | timeout | relay, node, client | a deadline expired, or a window or queue overflowed |
| 4409 | replaced | relay | a newer uplink for the same node authenticated |
| 4429 | caps | relay, node | a session, delivery or slot limit is full |

The Go node also defines 4507 (records not kept), 4508 (mesh full) and 4509 (epoch mismatch) for mesh synchronisation between members; relays never send them and this package does not use them.

A close the node sent, 4401 or 4400, is final: the client does not retry on another relay. A 4400 the client produced itself after a bad message 2 is not final.

## Several relays

A node keeps an uplink on every relay it is configured with. A client that knows several relays for a node opens sessions by a race. There are two kinds of race.

**Handshake race** (kind 0x01 and kind 0x03 `service-pair`). The client dials every relay at once and sends message 1 on each socket as soon as it opens. The first socket whose message 2 verifies wins. Only the winner sends the key confirmation; every other socket is closed 1000 without one, so its responder never opens a stream. Rules:

- A 4401 or 4400 close received on any socket is the node's answer and ends the whole race with that error.
- A bad message 2 on one socket (which a relay may have forged) closes that socket and the race goes on.
- A failed CSPRNG ends the race at once.
- Dials have a 15 s deadline; dials still connecting then are abandoned. Each connected socket has its own 10 s handshake timer.
- Sockets that open after the race was decided are closed 1000.
- When every relay fails, the reported error is the first handshake error that is not a 4404, else a 4404, else the last error.

**Ping race** (kind 0x03 `join` and kind 0x04). A join names a single-use invite and an account session reserves a slot at message 1, so message 1 is sent only once. The client dials every relay, sends `ping` on each open socket, and keeps the first that answers `pong`; every other open socket is closed 1000 before any other byte. A relay without an uplink closes 4404 before it would answer, so it cannot win. The race has its own 15 s limit (error `dial-timeout`). Message 1 then goes on the winner only. If that handshake fails for a reason other than the node's refusal (4401, 4400), a bad message 2, or a CSPRNG failure, the client runs a new ping race over the remaining relays.

**Standby relays.** A client may know that some relays only stand by. The role is the client's own: QR codes, invites and relay lists stay plain URLs, and a relay without a role is primary. In both races "every relay" then means every primary relay, and a standby relay is dialed once every primary relay of the race failed, or once 3.5 s passed without an answer. A race without primary relays dials the standby ones at once. A node that answered 4404 on a standby relay is not looked for there again for 60 s, doubling to 3600 s with each further 4404 after the wait ended. While no primary relay answers 4404, only the first 30 s of a wait hold, because the node may be moving to the standby relay in the same outage. Reaching the node on any relay ends the wait.

## Services

A **service** is a local program that receives Pen streams by name instead of by port. The program registers on its own node's control socket; callers open a kind 0x01 session with payload `{"v":1,"stream":"service","name":<N>}`; the node delivers the stream to the program over loopback TCP after a mutual proof.

**Registration** (node side). On `<stateDir>/control.sock` the program sends one JSON line `{"op":"service.register","name":<N>,"port":<P>,"key":<K>}`: N a service name, P from 1 to 65535, K 32 random bytes in b64u. The node answers `{"t":"registered","id":<id>,"name":<N>,"port":<P>}` and keeps the registration for as long as that connection stays open. A newer registration of the same name replaces the older one; the older holder gets `{"t":"replaced","id":<old id>}` and its sessions and deliveries are closed. A node holds at most 8 service names. Invalid fields are answered with `{"error":<text>}`.

**Delivery limits.** A node runs at most 32 deliveries at once; a session beyond that is closed 4429. A session for a name nobody holds, or whose delivery fails at any step, is closed 4404. Delivery failures are logged under one of a fixed set of causes (dial, deadline, malformed, proof, replaced), at most once a minute per cause.

### Local delivery

The node dials `127.0.0.1:<P>` (5 s limit) and then runs three lines, all within one 5 s deadline:

1. **Line 1**, node to program: `"PENSVC/1 " || b64u(Nd) || LF`, where Nd is 32 fresh random bytes. It is 53 bytes; the program side refuses it over 128 bytes.
2. **Line 2**, program to node: `b64u(Ng) || SP || b64u(A) || LF`, exactly 88 bytes. Ng is 32 fresh random bytes chosen by the program and `A = HMAC-SHA256(K, "pen-svc/1 " || N || Nd || Ng)` (the label includes the service name). The node reads at most 128 bytes up to LF, then requires exactly this layout with canonical text; a wrong A is a proof failure.
3. **Line 3**, node to program: `J || SP || b64u(B) || LF`, at most 2,200 bytes, where J is the identity line (below) and `B = HMAC-SHA256(K, "pen-svc/1 pen" || Nd || Ng || J)`. The service name `pen` is reserved so that no program's A can equal a node's B.

After line 3 the connection carries the stream's bytes both ways, with the stream's FIN mapped to a TCP half-close. When the caller's stream stops short of its FIN, the node resets the TCP connection instead of closing it cleanly, so the program never mistakes a cut stream for a complete one.

Every line is printable ASCII (0x20 to 0x7e) plus the final LF: a CR, a NUL, a byte above 0x7e or a missing LF refuses the line. The program side in this package:

- reads line 1 (cap 128) and returns Nd, refusing anything that is not `PENSVC/1` plus one canonical key;
- builds line 2 from K, N, Nd and a fresh Ng;
- reads line 3 (cap 2,200), splits it at the last space, checks B in constant time over J's exact bytes, then parses J and requires J to be byte for byte the canonical rendering of valid values: no unknown, missing, duplicate or reordered member and no whitespace. It also requires J's mesh and self to equal the mesh id and node id the program pinned, and J's stream to equal its own service name.

`vectors/service.json` (generated by the Go node) fixes K, N = `goat`, Nd, Ng, A, the three lines, and lines each reader must refuse: a wrong prefix, CR, a short or non-canonical nonce, a missing LF, two spaces, padding, a trailing space, a short MAC, a wrong MAC, whitespace in J, `"v":"1"`, unknown, duplicate and missing members, wrong mesh, self or stream, and a line over 2,200 bytes.

### Identity line forms

J is a JSON object rendered without whitespace, its members in this order. Every value comes from a restricted alphabet, so nothing is ever escaped; the node refuses to render a value outside its alphabet instead of escaping it. Three forms exist:

**Member caller** (a member's kind 0x01 `service` session):

    {"v":1,"mesh":<meshId>,"self":<nodeId>,"caller":{"nodeId":<id>,"signPub":<key>,"noisePub":<key>,"name":<node name>},"stream":<N>}

**Client** (a listed non-member key, see "Service clients"):

    {"v":1,"mesh":<meshId>,"self":<nodeId>,"client":{"id":<26 b32 list id>,"noisePub":<key>},"stream":<N>}

**Pairing** (a `service-pair` session, see "Service invites"):

    {"v":1,"mesh":<meshId>,"self":<nodeId>,"pairing":{"invite":<16-char invite id>,"noisePub":<key>,"sas":<b64u of 32 bytes>},"stream":<N>}

Ids are 26 b32 characters, keys and the sas 43 canonical b64u characters, the invite id 16 canonical b64u characters (12 bytes). All three forms use the same B. `vectors/service.json` carries one line of each form and, for the client and pairing forms, rejections: both caller and client, both client and pairing, both caller and pairing, a client without id, an unknown member, a non-b32 id, a non-canonical key, members out of order, a 42-character sas, a 15-character invite, a pairing without sas, wrong stream, mesh or self.

This package's program-side reader accepts **only the member form**. A client or pairing line, even with a correct B, is refused, so a program that does not know those forms fails closed. A program that serves phones must read the other two forms itself.

### Service clients

A key that is not a member may open a kind 0x01 `service` session when the program holding the name `goat` has listed it. Only the registration of `goat` may hold a list or an invite; ops from any other registration are refused with `only the goat registration holds clients and invites`.

The holder sends ops as JSON lines (at most 4,096 bytes each) on its registration connection, and the node answers each in order:

- `{"op":"service.clients","gen":<g>,"clients":[{"id":<26 b32>,"noisePub":<key>},...]}` with exactly these members. `gen` is an integer from 1 to 2^53 - 1 written without sign, fraction or exponent, and must rise above the last list applied. At most 8 clients; ids and keys must not repeat; no key may be this node's own, a member's or a revoked member's. Answer: `{"t":"clients","gen":<g>}`, sent only after every session of a dropped key has closed (4401).
- Refusals are `{"t":"refused","op":<op>,"reason":<text>}`, with `gen` or `id` echoed when they parsed.

A member or revoked member is never treated as a client, even if listed. Each admitted client session is checked again at confirmation and again right before its identity line is written; a key dropped from the list, a registration that ended or was replaced, or a key that became a member's ends it. Sessions closed by a list change or by the registration's end get 4401; a session refused at registration gets 4401; a delivery that finds the session no longer valid fails, and the session is closed 4404.

### Phone slots

Every kind 0x01 handshake from a listed client key and every `service-pair` handshake holds one **phone slot** from before message 2 until its session ends. A node gives at most 8 slots per relay, 12 in total, and 4 per initiator key, so phones and pairings take at most 8 of a relay's 32 active sessions. A handshake that finds no free slot is not admitted (4401).

## Service invites

A service invite lets one new phone run a kind 0x03 `service-pair` handshake with the node and reach the `goat` program before its key is listed.

**Derivations** from the invite secret S (32 random bytes), the node id, the node's noisePub and the service name N (`goat` for GOAT):

- invite id `I = b64u(SHA-256("pen/1 service invite" || S)[0..12])`, 16 characters;
- `psk = HKDF-SHA256(ikm S, salt empty, info "pen/1 service psk" || nodeId || noisePub || N, length 32)`, nodeId as 26 ASCII characters and noisePub as 32 raw bytes;
- after the handshake, `sas = SHA-256("goat-pair/1 sas" || h)` with h the handshake hash;
- the **six-digit code** is the big-endian u64 of `sas[0..8]` modulo 1,000,000, written in decimal and left-padded with zeros to 6 digits.

(The mesh's own member invites use different labels: `"pen/1 invite"` for their id and `"pen/1 join psk" || nodeId || noisePub` for their psk, with no name. This package does not build them; `vectors/session.json` carries one.)

`vectors/servicepair.json` fixes S (32 x 0x5a), N = `goat`, I = `0Fh_z1uKAGoODu_-`, the psk, a complete IKpsk2 transcript with fixed ephemeral keys, h, the sas (in hex and b64u), the code `854148`, and code boundaries: prefix `0000000000000000` gives `000000`, `ffffffffffffffff` gives `551615`, `00000000000f426a` gives `000042`, `00000000000f423f` gives `999999`, `8000000000000000` gives `775808`.

**On the node.** The `goat` holder installs an invite with `{"op":"service.invite","id":<I>,"psk":<b64u psk>,"expiresAt":<ms>}` (exactly these members). `expiresAt` is Unix milliseconds and must lie after now and at most 10 minutes ahead. A registration holds one invite; installing a new one replaces the old, and reusing the current id is refused. Answer `{"t":"invite","id":<I>}`. An invite admits at most 4 message 1s (its budget). When the budget reaches 0 the holder hears `{"t":"invite-exhausted","id":<I>}`. The first admitted session to confirm and register **burns** the invite in one atomic step, and the holder hears `{"t":"invite-burned","id":<I>}`; later sessions on a burned invite are refused 4401. `{"op":"service.invite.cancel","id":<I>}` removes it and answers `{"t":"invite-cancelled","id":<I>,"was":<state>}` where state is `live`, `burned`, or `absent` (no matching invite, or one already expired).

The node admits a `service-pair` message 1 only when the name is `goat`, the invite id is the registration's current invite, unburned, unexpired, with budget left, and a phone slot is free. A pairing session is delivered with the pairing identity line, whose `sas` is b64u of the sas above, so the program can show or compare the same six digits.

### The pairing QR

The QR carries a binary payload of 88 to 216 bytes:

| Offset | Length | Field |
|---|---|---|
| 0 | 1 | version, 1 |
| 1 | 16 | node id as its 16 raw bytes (b32-decoded) |
| 17 | 32 | the node's noisePub; all zeros is refused |
| 49 | 32 | the invite secret S |
| 81 | 4 | expiry, Unix seconds, u32be |
| 85 | 1 | relay count, 1 or 2 |
| 86 | ... | per relay: length byte (1 to 64), then that many bytes of URL |

Nothing may follow the last relay. Each relay URL must consist of bytes 0x21 to 0x7e and normalise to an origin: `https://` or `wss://` (case-insensitive), a host of lowercase-able labels (letters, digits, inner hyphens, 1 to 63 characters each, dot-separated), no userinfo, port absent or 443, nothing after the host but an optional single `/`. The normalised form is `wss://<host lowercased>`. The two relays must differ after normalisation, and each must be on the relay list compiled into the app; a relay not on it refuses the whole QR. The decoder refuses the whole QR on the first broken rule and names it: `qr/length`, `qr/link`, `qr/version`, `qr/server-key`, `qr/relay-count`, `qr/relay-length`, `qr/relay-url`, `qr/relay-duplicate`, `qr/relay-not-allowed`, `qr/trailing`, `qr/expired`.

The expiry is for display and early refusal only (the node enforces the real one): a QR is accepted until 60 s after its expiry.

As a link, the QR is `<scheme>://pair?pen=<b64u payload>` with GOAT 2 scheme `goat2`, `goat2-dev` or `goat2-preview` (legacy GOAT 1 schemes `goat`, `goat-dev` and `goat-preview` are also accepted while hosts migrate). A link longer than the longest accepted scheme plus `://pair?pen=` plus 288 characters (b64u of 216 bytes) is refused before any matching or decoding.

A relay list offered later (not from a QR) is filtered the same way: each URL is normalised and kept only if it is on the compiled list, duplicates are dropped, and an empty result keeps the current list.

The encoder in this package checks only the node id; callers must supply a 32-byte key and secret and valid relays.

### Pairing flow

The phone's side of pairing keeps one record per server node id, replaced whole and atomically on every change, with up to three entries: **current** (a confirmed pairing: key, device id or null, server pin), **pending** (an attempt in progress, at stage `pre-202` or `post-202`), and **previous** (the old key during a replacement). A server pin is the node id, its noisePub in b64u and the normalised relay origins. Keys are stored as b64u. All changes to one server's record are serialised, and every outcome is tied to its attempt by the pending key's public key, so a late answer for a discarded or replaced attempt changes nothing (the view `superseded`, never shown).

1. A scan is refused while a `post-202` attempt exists (`pending-unresolved`), while the current pairing has no device id (`connect-once`: the phone must connect once first), and while a replacement still holds a previous key (`replacement-pending`).
2. The phone makes a fresh X25519 key and saves it as pending at `pre-202` together with S, before any dial. A failed CSPRNG or a failed save stops here (`not-paired`).
3. It opens the pairing session (kind 0x03, payload `service-pair` with I and the psk, handshake race) and shows `dialling` (with whether it replaces an existing pairing). Failure removes the pending key.
4. It drops S from the pending entry, shows `requesting` and sends the pairing request `POST /api/pen/pair` with `{name, platform, appVersion, replacesDeviceId?}` over HTTP on the stream. A replacement names the current device id.
5. Answers are authenticated by the session they arrive on. 409 with a reason ends in `refused` and removes the pending key; any status other than 202 ends in `not-paired` and removes it; a broken stream before an answer also removes it.
6. On 202 the phone first saves stage `post-202`, then shows `code` with the six digits. (Nothing can commit before the code is shown, because the person types the code on the server.) If that save fails, no code is shown and the pending key is removed.
7. It then polls `GET /api/pen/pair/result` (the server holds each poll at most 25 s). 204 means no outcome yet and polls again, unless the attempt was discarded or replaced meanwhile. 200 with `{deviceId, environmentId, label}` promotes pending to current, the old current (or previous) becoming previous, and shows `paired`. 409 removes the pending key and shows `refused`. If the phone cancels or supersedes an in-flight pairing attempt, it sends `POST /api/pen/pair/cancel` on the same Noise session before closing the stream so the host marks the pending request ended (and revokes a racing approval if approval won the lock) and answers 204.
8. If the stream breaks after the 202 or an unexpected status arrives, the phone enters **checking** for 10 minutes: it probes whether the server issues a kind 0x01 client session to the pending key over a Noise session with the pinned server key, each probe starting at least 30 s after the previous one started. An issued session promotes the key (device id as reported, or null) and shows `paired`. At the end of the window, or if no probe can start before it, the view is `not-confirmed` and the pending key is kept; **retry** runs another 10 minutes, and only **discard** removes the pending key (`discarded`).

**Forget** removes every key for the server. **Start-up recovery** removes a `pre-202` entry (`not-paired`, interrupted before the server answered), resumes checking for a `post-202` entry, and shows `paired` for a current pairing. When a client session is later issued for the current key, the previous key is removed (the replacement is complete) and a missing device id is filled in if the server reports one.

## Exact dial and the ready line

A program on a member machine can reach a service on exactly one node by running the node's own CLI as a child:

    pen pipe --node <nodeId> --noise <noisePub> @<service>

`--node` and `--noise` must be given together with one target, either `@<service>` (a valid service name) or a port. The member is chosen only by exact node id, and only if its noisePub in this machine's view equals `--noise`; there is no fallback to a name or id prefix. Errors exit with status 255 and a line starting `pen pipe: ` on stderr. Apart from such an error line, the exact form writes nothing to stderr before its ready line.

For a service target, once the session is confirmed and before stdin is read, the child writes the **ready line** on stderr:

    pen-ready v1 <nodeId> <noisePub> LF

Its presence means the responder proved it holds that Noise key. After it, stdin and stdout carry the stream. (The port form of the exact dial prints no ready line.)

The caller side in this package, given the expected node id and noisePub:

- reads stderr until the first LF, with a 128-byte cap including the LF, and requires the line to be exactly `pen-ready v1 <nodeId> <noisePub>`;
- refuses any stdout byte that arrives before the line is accepted, and writes nothing to stdin;
- gives up after 25 s, or when the caller's abort signal fires;
- on any failure kills the child with SIGKILL and rejects only after the child has exited, with one of the reasons `line`, `stdout`, `exit`, `deadline`, `aborted`, `spawn` (the last also when stdout or stderr is not a pipe);
- on success leaves stdout paused and unread for the caller, and keeps draining stderr into a tail of its last 4,096 bytes for error messages.

## Snapshot watch

A program on the node's machine follows the member list through the control socket.

- **State directory:** `$PEN_HOME` if set, else `~/.pen`. This package uses `PEN_HOME` only when it is an absolute path and otherwise has no state directory; the Go node turns a relative `PEN_HOME` into an absolute one.
- **Left marker:** a file named `left` in the state directory means this node has left its mesh.
- **Socket:** `<stateDir>/control.sock` (a Unix socket).

The client sends one line, `{"op":"watch.snapshot"}` LF. The node answers with the current snapshot at once and a new full snapshot after each change, one JSON line each:

    {"t":"snapshot","gen":<n>,"mesh":<meshId>,"self":<nodeId>,"members":[...],"revoked":[...],"relays":[...]}

The node writes, per member, `nodeId`, `signPub`, `noisePub`, `name`, `user`, `hostKeys` (a list) and `online` (this node always online; peers as their last session left them); per revoked entry `nodeId` and `name`; per relay `url` and `uplink` (`connecting`, `up` or `replaced`). `gen` rises by exactly one per published snapshot. A node accepts at most 8 snapshot watchers (refused with `{"error":"too many snapshot watchers"}`) and drops a watcher that falls 16 lines behind. The control socket waits at most 10 s for the request line, reads at most 64 KiB of it, and bounds each write to 5 s.

This package reads `t` (must be `snapshot`), `gen` (a safe integer >= 0), `mesh` and `self` (26 b32 characters), `members` and `revoked` (arrays of at most 4,096 entries), and per member `nodeId` (26 b32), `noisePub` (a string of 1 to 128 characters), `name` (a string of at most 64 characters) and `online` (optional boolean, false when absent), and per revoked entry `nodeId` and `name` under the same rules. Other members are ignored. A line may be at most 1 MiB including its LF. The watch ends, reporting one reason once, when:

| Reason | Cause |
|---|---|
| `connect` | the socket could not be made, or errored |
| `closed` | the socket closed |
| `refused` | a line that is not a snapshot but an object with a string `error` |
| `line` | any other unparseable line, or a line over 1 MiB |
| `gap` | a `gen` other than the previous plus one |

## Accounts: login proofs and assertions

The package builds the byte strings a node signs with its Ed25519 key when it logs in to an account service, and checks the login service's assertions. Labels:

| Proof | Message signed |
|---|---|
| start | `"pen-login/1 start" || signPub (32) || noisePub (32) || name (UTF-8)` |
| poll | `"pen-login/1 poll" || deviceCode (32 raw bytes)` |
| forget | `"pen-login/1 forget" || nodeId (26 ASCII) || ts (u64be milliseconds)` |
| register | `"pen-login/1 register" || SHA-256(assertion body bytes) || meshId (26 ASCII)` |

A login key's **kid** is the b32 of the first 5 bytes of SHA-256(its public key): 8 characters.

An **assertion** is `{"body":<b64u>,"sig":<b64u>}`. The body is the UTF-8 JSON object `{"v":1,"iss","kid","sub","email","signPub","noisePub","iat","exp"}` in exactly that member order; `iat` and `exp` are Unix seconds and `exp = iat + 600`. The signature is Ed25519 by the login key over `"pen-login/1 assertion" || SHA-256(body bytes)`. An assertion is named by `b64u(SHA-256(body bytes))`.

Checking an assertion against a set of login keys, an expected issuer, the time now, a clock skew (0 s for the login service itself, 60 s for members), and optionally an expected sub, signPub and noisePub, gives the first failing reason in this order:

1. `malformed`: body or sig not canonical b64u; body not strict UTF-8 JSON object; `v` not 1; iss, kid, sub or email not a non-empty string free of C0 control characters and DEL; iat or exp not safe integers with `0 < exp - iat <= 600`; signPub or noisePub not b64u of 32 bytes; sig not 64 bytes.
2. `unknown_kid`: no key has the body's kid.
3. `bad_signature`.
4. `wrong_iss`.
5. `wrong_sub` (only when a sub is expected).
6. `not_yet_valid`: `iat > now + skew`.
7. `expired`: `now >= exp + skew`.
8. `key_mismatch`: an expected signPub or noisePub differs.

`vectors/login.json` (generated by this package) fixes a node, a login key with kid `ws6ziexx`, every proof message and signature, one assertion with its hash, and 13 checks covering each boundary and reason.

## HTTP/1.1 over a stream

The package's fetch runs HTTP/1.1 over one Pen stream, bound to a single origin. Rules carry ids; `vectors/http1-rules.json` lists them, and `vectors/http1-malformed.json` holds a response case for each parser rule. Every check runs per byte in arrival order, so any split of the input gives the same events and the same error. Errors are named `http1/<id>`.

**Requests** (refused before any byte is sent):

- Only the bound origin is served (scheme and host must match; `H47`). The target is origin-form, starting with `/`, with no byte from 0x00 to 0x20 or 0x7f.
- The method and every field name must be tokens; a CR, LF or NUL in any name or value, or a non-Latin-1 character, is refused (`H46`). A caller's `Expect` or `Transfer-Encoding` is refused (`H46`).
- The caller cannot set `Host`, `Content-Length`, `Connection`, `Upgrade`, `Accept-Encoding`, `TE`, `Trailer` or `Keep-Alive`; those are dropped. The client always sends `Host` from the bound origin, `Accept-Encoding: identity`, and `Content-Length` when there is a body or the method is POST, PUT or PATCH.
- A body is a string, bytes or an ArrayBuffer given in `init.body`, at most the body cap (8 MiB by default). A Request object whose own method is not GET or HEAD is refused unless the body comes in `init.body`, since its own body cannot be read with a bound on every platform.

**Responses:**

| Rule | Limit or condition | Error |
|---|---|---|
| status line | at most 1,024 bytes | H01 |
| status line form | `HTTP/1.1` SP three digits SP reason; no control character but HTAB in the reason; empty reason allowed | H02 |
| status range | 200 to 599 | H03 |
| 101 | only after an upgrade request | H04 |
| other 1xx | refused | H05 |
| header line | at most 8,192 bytes | H06 |
| header block | at most 32 KiB, counting CRLFs and the final empty line | H07 |
| field count | at most 64 | H08 |
| field name | non-empty token, nothing before the colon | H09 |
| obsolete folding | refused | H10 |
| CR not followed by LF / LF without CR | refused | H11 / H12 |
| NUL in the head | refused | H13 |
| field value | no control character but HTAB | H14 |
| Content-Length | digits only (H15), at most 15 digits (H16), at most the body cap even when no body follows (H17), only one (H18) | |
| Content-Length with Transfer-Encoding | refused | H20 |
| Transfer-Encoding | only `chunked`, any case (H21); only one field (H22) | |
| chunk size line | hex digits only, at most 8, no extension (`;` is H25), not empty (H24); 16-byte line cap (H23, unreachable before H24) | |
| chunk total | at most the body cap | H26 |
| CRLF after chunk data | required | H27 |
| trailers | refused | H28 |
| Content-Encoding | only `identity` | H29 |
| bytes before the status line, a 101 with a body | refused | H35 |
| body over the cap (length, chunked or close-delimited) | refused | H36 |
| stream ends inside a response | refused | H45 |
| bytes after a response | at most 8 MiB kept | H42 |

HEAD responses and 204 and 304 responses carry no body regardless of Content-Length. A response without length or chunking runs to the end of the stream.

**The fetch adapter:**

- One request at a time per stream, with at most 16 waiting (`fetch-busy` beyond).
- 30 s from the request's last byte to the response head (`H38`, closes 4408); 60 s with no body byte (`H39`, closes 4408). The pairing poll's 25 s hold fits inside the first.
- A stream is reused only after a length- or chunk-delimited response with nothing after it and no `Connection: close` (`H40`); a close-delimited response ends the stream (`H41`). Any byte that arrives while the stream is idle, before the next request is fully written, spoils it (`H42`), and the next request opens a new stream.
- After any error the stream is closed (with the error's close code, else 4400; 1000 for an abort) and nothing is retried (`H43`).
- The streaming variant writes the body to a sink with its own cap and reports an over-cap body as `H37`.

## WebSocket over a stream

The package provides a WebSocket-like object over one Pen stream. `vectors/websocket-rules.json` lists the rules and `vectors/websocket-malformed.json` the decoder cases. Errors are named `ws/<id>` and carry the close code given below.

**Opening handshake:** `GET` with `Upgrade: websocket`, `Connection: Upgrade`, `Sec-WebSocket-Key` (16 CSPRNG bytes in padded base64), `Sec-WebSocket-Version: 13`, no extension, and at most one requested subprotocol (W27a to W27d). The 101 response must carry `Upgrade: websocket` (H30), `Connection: upgrade` (H31), exactly one correct `Sec-WebSocket-Accept` (base64 SHA-1 of the key and `258EAFA5-E914-47DA-95CA-C5AB0DC85B11`; H32), no extensions (H33), no subprotocol other than the requested one (H34), and no body framing (H35). Frame bytes in the same chunk as the 101 are kept (H35d, W24). The 101 must arrive within 30 s. URLs map `ws` to `http` and `wss` to `https`, and only the bound origin is served. More than one subprotocol, or an options object, is refused.

**Outbound:** every frame masked with 4 fresh CSPRNG bytes (W01, W02a); if the CSPRNG fails, nothing is sent (W02b). Messages are at most 16 MiB. At most 1,024 frames or 4 MiB may wait for stream credit (one frame of any allowed size is admitted when nothing waits); overflowing fires an error, queues a close with 1008, and ends the socket with 1006. Pings are answered with a pong carrying the same payload (W20). A caller's `close()` takes 1000 or 3000 to 4999 and a reason of at most 123 UTF-8 bytes.

**Inbound decoder:**

| Rule | Condition | Close code |
|---|---|---|
| W03 | a masked frame | 1002 |
| W04 | RSV1, RSV2 or RSV3 set | 1002 |
| W05 | opcode 3 to 7 or 11 to 15 | 1002 |
| W06 | length not in its shortest form | 1002 |
| W07 | 64-bit length with the high bit set | 1002 |
| W08 | control payload over 125 bytes | 1002 |
| W09 | fragmented control frame | 1002 |
| W11 / W12 | continuation with no message / new data frame inside a fragmented message | 1002 |
| W13 | more than 1,024 fragments, refused from the header | 1009 |
| W14 | a message over 16 MiB, refused from the declared length | 1009 |
| W15 | text that is not UTF-8 (overlong, surrogate, above U+10FFFF, truncated) | 1007 |
| W16 | close code outside 1000-1003, 1007-1011, 3000-4999 | 1002 |
| W17 | one-byte close payload | 1002 |
| W18 | close reason not UTF-8 | 1007 |
| W25 | stream ends inside a frame or a fragmented message | 1006 |

Control frames between fragments are accepted (W10); bytes after a close frame are discarded (W19); an unsolicited pong is ignored (W21); an empty close payload is reported as 1005 and echoed with no code (W26). The decoder holds at most one message, and the reader pulls the next chunk only when the buffered bytes hold no further event, so stream credit is the backpressure (W22, W23). On a protocol error the client sends a close frame with the rule's code, then fails the socket. After the client sends close it waits 5 s for the server's close frame, then closes the stream 4408; queued frames get at most 5 s to drain before the stream is closed 4408. A stream that ends without a close frame is a 1006.

## Vectors

| File | Pins | Generated by |
|---|---|---|
| `relay.json` | relay origins, challenge message, answer, mux frames, ack parsing | this package |
| `session.json` | IK and IKpsk2 transcripts, records, join invite id and psk | Go node |
| `stream.json` | stream records, limits, rejections | Go node |
| `service.json` | local delivery lines, three identity line forms, rejections | Go node |
| `servicepair.json` | service invite id, psk, transcript, sas, codes | Go node |
| `http1-rules.json`, `http1-malformed.json` | HTTP/1.1 rules and response cases | this package's design |
| `websocket-rules.json`, `websocket-malformed.json` | WebSocket rules and frame cases | this package's design |

## Errors this package throws

Every module throws one error class carrying a stable string `code` and, where one applies, the `closeCode` that goes with it. Codes include `relay-url`, `node-id`, `relay-extension`, `relay-closed` (with the link's close code), `relay-buffer`, `relay-attached`, `message-too-large`, `dial-abandoned`, `dial-timeout`, `dial-failed`, `no-relays`, `handshake-timeout` (4408), `bad-message-2` (4400), `decrypt-failed` (4400), `record-too-large`, `nonce-exhausted` (4400), `payload-too-large`, `psk-invalid`, `key-invalid`, `dh-invalid` (a low-order or malformed peer key), `random-unavailable` (the CSPRNG threw or returned the wrong length), `session-receiver`, `stream-closed`, `write-too-large`, `write-pending`, `write-after-end`, `fetch-busy`, `fetch-ended`, `sas-invalid`, the `qr/...` codes, the `http1/H..` codes and the `ws/W..` codes. An exception thrown by a caller's listener is handed to the platform (`reportError`, else rethrown on a microtask) and never escapes into the module's own work.
