# Pen PQ downgrade guard, 65536 rekey, and relay guards

Head is based on goat2 `6b22610466`.

## Behavior

- `--require-pq` and `GOAT2_PEN_PQ=require` both set `PQRequire`. A classical peer closes `4400` (`wire.CodeCrypto`) with `PQ_REQUIRED`, never `4401`.
- Message 1 may offer `"rekey":65536`. Message 2 echoes it only when offered. A missing field keeps `2^20` and the legacy message 2 bytes. Any other value closes `4400`. `REKEY()` runs when the nonce is a multiple of the negotiated interval and does not reset the nonce.
- X25519 public keys that are non-canonical (`bit 255` set or `>= 2^255-19`) or low-order are rejected. The relay closes the first Noise IK frame with WebSocket `1008` before forwarding. The session closes `4400`. DH output that is all zeros is rejected (RFC 7748 section 6.1).
- New relay sockets close WebSocket `1013` when cgroup v2 headroom, after reclaimable file cache, is under 10% of the limit. Non-Linux is a no-op.
- `pen` status JSON includes per-session tx/rx byte and packet counters, flushed on close.
- CLI labels that are printed, including next to QR output, drop C0/C1 and bidi controls.
- A hosted relay `not-live-member` answer parks only that uplink. Direct connections are not closed by that path.
- Entitlement refresh waits in 5s wall-clock slices so a sleep jump renews an expiring ticket on wake.
- Remote logout, unbind, and account switch are refused at the HTTP layer (`403 REMOTE_SELF_LOCKOUT_BLOCKED`, before the mutation lock) and at the Pen control op (`remote_self_lockout_blocked`).

## Verification

- `go test -count=1 ./...` in `pen/` passed.
- `cargo test -p goat2-host-mesh --lib caller_authority` passed.
- `cargo test -p goat2-host-ws --lib remote_logout_and_unbind_are_blocked_before_pen` passed.
- `crates/goat2-host-core/src/` was not edited.

NOT RUN: workspace `cargo clippy --all-targets -- -D warnings`.

