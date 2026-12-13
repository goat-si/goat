# Pen PQ downgrade guard, 65536 rekey, and relay guards

Head is based on goat2 `6b22610466`. The follow-up fixes two review findings on `c086d819cc`.

## Behavior

- `--require-pq` and `GOAT2_PEN_PQ=require` both set `PQRequire`. A classical peer closes `4400` (`wire.CodeCrypto`) with `PQ_REQUIRED`, never `4401`.
- `goat2-pen --require-pq up` writes `pq-require` in the state directory and passes `GOAT2_PEN_PQ=require` to the daemon it starts. A later foreground or service start reads the marker only when that variable is unset, so an explicit `off` still rolls back. A daemon that is already running is left as it is, and the command says so instead of claiming classical sessions will close.
- Message 1 may offer `"rekey":65536`. Message 2 echoes it only when offered. A missing field keeps `2^20` and the legacy message 2 bytes. Any other value closes `4400`. `REKEY()` runs when the nonce is a multiple of the negotiated interval and does not reset the nonce.
- `session.json` `ik`, `ikpsk2`, and `ikHybrid`, and `servicepair.json`, match the pre-rekey transcripts byte for byte. `ikRekey` is the separate transcript that offers `65536`.
- X25519 public keys that are non-canonical (`bit 255` set or `>= 2^255-19`) or low-order are rejected. The relay closes the first Noise IK frame with WebSocket `1008` before forwarding. The session closes `4400`. DH output that is all zeros is rejected (RFC 7748 section 6.1).
- New relay sockets close WebSocket `1013` when cgroup v2 headroom, after reclaimable file cache, is under 10% of the limit. Non-Linux is a no-op.
- `pen` status JSON includes per-session tx/rx byte and packet counters, flushed on close.
- CLI labels that are printed, including next to QR output, drop C0/C1 and bidi controls.
- A hosted relay `not-live-member` answer parks only that uplink. Direct connections are not closed by that path.
- Entitlement refresh waits in 5s slices and compares wall time only (`Time.Round(0)`). `Time.Sub` would follow the monotonic clock, which does not move during suspend, so a ticket that expired while the machine slept would keep waiting. The backoff before a retry uses the same wall time.
- Remote logout, unbind, and account switch are refused at the HTTP layer (`403 REMOTE_SELF_LOCKOUT_BLOCKED`, before the mutation lock) and at the Pen control op (`remote_self_lockout_blocked`).

## Verification

- `go test -count=1 -timeout 20m ./...` in `pen/` passed on `471d1e501f`. After the wall-clock fix, `go test -count=1 -timeout 120s ./internal/daemon -run 'TestWaitUntilWall|TestRemoteCaller|Entitlement|Refresh'` passed.
- `cargo test -p goat2-host-ws -p goat2-mesh` passed. `cargo test -p goat2-host-mesh --lib` passed (299 tests). `cargo clippy -p goat2-host-ws -p goat2-host-mesh -p goat2-mesh --all-targets -- -D warnings` passed.
- `cargo fmt --all --check` passed.
- `crates/goat2-host-core/src/` has no diff against `6b22610466`.
- Phone logout stays remote, so it returns 403 `REMOTE_SELF_LOCKOUT_BLOCKED` and does not cancel a desktop sign-in. `a_phone_sign_out_cannot_cancel_a_sign_in_started_on_the_desktop` covers that.

NOT RUN: `packages/pen-protocol` TypeScript suite (no `node_modules` in this worktree). `ik` and `ikpsk2` in `pen/protocol/vectors/session.json` are byte-identical to `origin/goat2`, which is the file that suite reads for those two cases.
NOT RUN: `pnpm check:ratchets` (no install in this worktree).
NOT RUN: workspace `cargo clippy --all-targets -- -D warnings`. The three touched crates passed Clippy with `-D warnings`.

