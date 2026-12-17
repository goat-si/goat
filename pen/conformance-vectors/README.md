# Pen 2 Bilingual Golden Protocol Conformance Vectors (`pen-conformance/1`)

Shared, deterministic protocol conformance vectors extracted from the authoritative Go `pen/` implementation and verified identically by **both** Go (`pen/`) and Rust (`crates/goat2-mobile-transport`).

## Files

1. `01-noise-handshake.json` — `Noise_IK_25519_ChaChaPoly_BLAKE2s` (classical, `rekey:65536`, ML-KEM-768 hybrid, production combined ML-KEM-768 + `rekey:65536`, classical fallback), `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` (join + `service-pair` + SAS + 6-digit pairing codes), direct `REKEY()` boundary vectors (`65536`, `131072`, `2^20`), 2048-byte payload overflow downgrade (`rekey` dropped before `pq`), authenticated explained refusals (`unlisted`, `unregistered`), and negative X25519 / rekey / kind / ML-KEM cases.
2. `02-wire-frames.json` — Uplink/v2-tunnel 5-byte mux frames (`OPEN`/`DATA`/`CLOSE`), malformed/reserved frame errors, inner Pen stream records (`DATA`/`FIN`/`CREDIT`), all 9 stream refusal cases, consumed-byte `CREDIT` / half-close / simultaneous-FIN state scenarios, and release (`goat2-pen`) vs Dev (`goat2-dev-pen`) channel labels.
3. `03-relay-protocol.json` — Relay origin canonicalization & WebSocket URLs, uplink Ed25519 challenge/response, cumulative `a:<total>` ACK parsing & cadence, close code catalog, relay reason remapping (`4401` + reason → `4403`), `ControlStream` classification, protocol timeouts, and Pairing QR v1/v2 binary payload vectors.
4. `04-pathrace-selection.json` — `PathRace` candidate deduplication, head-start schedules (`100ms`/`150ms`/`250ms`), `RelayWonLast` transitions, relay→direct upgrade, unauthenticated direct close suppression, authenticated explained refusal, direct confirm failure retry, and post-confirm cancellation.
5. `05-identity-login.json` — Node and mobile phone (`goat2-pen mobile signing seed v1\0`) identity derivation, identifier validation, all 10 login Ed25519 proof messages (`start`, `poll`, `forget`, `register`, `entitlement-refresh`, `delete-account`, `early-access-redeem`, `mesh-vouch`, `link-identity`, `apple-signin`), and strict JSON assertion verification vectors.
6. `06-direct-hint-handoff.json` — The phone's direct-hint handoff between the Go-owned cache (`pen/mobile` `direct_addrs_share.go`) and the Rust transport: Go's stored `ws://` candidates and the bare form handed to Rust (`wss://` left out), Rust-learned answers and the canonical form Go stores (public, loopback, link-local and zero-port refused; mapped IPv4 unmapped), snapshot entries Rust refuses, and the relay spellings both allowlists keep (at most one trailing slash). Hand-written, not regenerated; checked by `direct_hints_test.go` (the rules in `pen/internal/phoneoracle`), `pen/mobile/conformance_direct_hints_test.go` (the Go cache itself, while it exists) and `conformance_direct_hint_handoff`.

## Verification

```sh
# Go (authoritative oracle; its phone side is pen/internal/phoneoracle, which never imports pen/mobile)
(cd pen && go test ./internal/session ./internal/phoneoracle ./conformance-vectors)

# Rust (mobile transport)
cargo test --locked -p goat2-mobile-transport --test pen_conformance_vectors
```

## Regeneration (only when protocol changes intentionally)

```sh
(cd pen && go test ./internal/session -run TestConformanceNoiseVectors -update-conformance)
(cd pen && go test ./conformance-vectors -update-conformance)
```
