# P14-3: Client WebSocket Per-Frame Zstd Compression (`client_ws.zstd/1`)

## Goal

Close the Browser/Phone <-> Host WebSocket wire gap by implementing independent per-frame Zstandard compression (`client_ws.zstd/1`) with a shared 32 KiB trained JSON frame dictionary (`goat2-hostframe-v1.dict`), fail-closed secret-frame uncompressed bypass, 8 MiB window zip-bomb protection, async blocking offload for frames `>= 256 KiB`, and a zero-dependency pure-TS Web decoder (`<= 12 KB` gzipped, `<= 0.3 ms` p99 on 16 KiB frames) with fail-open fallback to identity UTF-8 JSON.

## Baseline & Audit Evidence

- **Base commit:** `9091d282f22` (`origin/goat2`, 2026-12-12)
- **Branch:** `perf/p14-3-client-ws-zstd`
- **Observed baseline (`cargo test -p goat2-host-ws --test wire_budget -- --nocapture` on `9091d282f22`):**
  - `thread-10-turn-tool-heavy-unfolded`: `305,299 B`
  - `thread-10-turn-tool-heavy-folded`: `65,018 B` (`-78.7%`)
  - `live-text-delta-coalesced`: `22,725 B` (200 frames of ~114 B, `-63.5%` vs `62,178 B` per-delta)
- **A-Gate pre-build audits (Grok 4.7 `xhigh` + Opus 5.5 `high`):**
  - Caught that folding `client_ws.zstd/1` into `goat2_mobile_transport::capability::Capabilities` would get zeroed by `closed()` when `GOAT2_SCHEMA_BINARY` is off; resolved by decoupling `ClientWsZstdMode` on `ConnTransport` and demuxing `Z1` vs `GSB1` by magic in `crates/goat2-host-ws/src/ws/codec.rs`.
  - Caught that a fail-open `Outgoing::sensitive` flag would miss forwarded `command_result` replies (`remote_settings.rs`, `relay_attach`, `machine_invite`, `phone_pairing`); resolved by inverting to a **fail-closed allowlist** (`COMPRESSIBLE_FRAME_TYPES`) where ALL `command_result`, handshake, pairing, relay, preview, and unknown/secret frames always stay uncompressed, backed by a second payload-level secret-marker check.
  - Caught that silently dropping a corrupt binary frame on the web client would hang pending commands or create `text_append` offset gaps; resolved by disabling zstd for the session and closing (`1007`) to trigger normal cursor-resuming reconnect in identity mode.
  - Caught that `192 B` and `512 B` thresholds compress `0` of the 200 ~114 B coalesced `text_append` frames; resolved by benchmarking `64 B` vs `192 B` vs `512 B` with omitted zstd dict ID (`include_dictid(false)`) and non-circular out-of-sample dictionary training.

## Decisions

1. **Shared 32 KiB Out-of-Sample Dictionary (`packages/contracts-rs/dict/goat2-hostframe-v1.dict`):**
   - Trained deterministically on 1,156 non-secret synthetic JSON samples (479 KiB total: non-secret `host_frame`/`log_line` fixtures excluding pairing/secret/invite/relay/auth/grant files + generic synthetic `HostFrame` shapes distinct from `wire_budget.rs` test payloads).
   - Size: `32,768 B`, formatted zstd magic `0xEC30A437`, dict ID `0x47325731`, SHA-256 prefix `09b78446ef28d6cc`.
   - Shipped in `crates/goat2-contracts/src/client_ws_dict.rs` (`include_bytes!`) and `@goat2/contracts-rs/client-ws-dict` (`packages/contracts-rs/src/clientWsDict.ts`, NOT re-exported from root `index.ts` so web entry stays lean).
2. **8-Byte `Z1` Binary Envelope (Big-Endian `u32`, matching `GSB1`):**
   - `[0x5A, 0x31, tag, 0x00, declared_len_be[0..4]]` where `tag` is `0x00` (identity UTF-8), `0x01` (raw zstd), or `0x02` (zstd + pinned dict).
   - `Z1` vs `GSB1` demuxed in `crates/goat2-host-ws/src/ws/codec.rs`; unnegotiated binary closes `1003`, bad header/tag/flags closes `1002`, declared length `> 8 MiB` closes `1009` before zstd decode, window `> 8 MiB` (`window_log_max = 23`) / lying length / corrupt zstd / invalid UTF-8 closes `1007`.
   - Independent per-frame compression (no cross-frame context takeover), `OFFLOAD_BYTES = 256 KiB` via `tokio::task::spawn_blocking`, shrink-only (`8 + packed.len() < raw.len()`).
   - Thresholds: `MIN_COMPRESS_BYTES_DICT = 64` (dict mode) and `MIN_COMPRESS_BYTES_RAW = 512` (raw mode).
3. **Capability Negotiation & Fallback:**
   - `phone_hello.hello.capabilities` (`crates/goat2-host-ws/src/ws/phone.rs`) advertises `"client_ws.zstd/1"` and `"dict:09b78446ef28d6cc"` gated by `WsOptions::client_ws_zstd` (default `true`, opt-out `GOAT2_CLIENT_WS_ZSTD=0`).
   - `transport_negotiate` (`crates/goat2-host-ws/src/ws/transport_negotiation.rs`) grants `Dict` on exact `dict:<sha256-16>` match, `Raw` when no `dict:` token is offered, and falls back to identity UTF-8 JSON (`Off`, `dictMismatch: true`) on dictionary hash mismatch or older clients.
4. **Threat Model & Mandatory Secret-Frame Bypass:**
   - Stateless per-frame compression eliminates cross-frame BREACH/CRIME oracles. A within-frame length oracle is only relevant where an external observer sees encrypted frame lengths without plaintext (not loopback); to enforce defense-in-depth, compression is **default-deny** (`COMPRESSIBLE_FRAME_TYPES` allowlist only) so ALL `command_result`, `Body::Relay` (`screen_tab_request`, `fill_secret`, `fill_login`, `fill_card`), `Body::PreviewFrame`, `phone_hello`, `phone_pairing`, `phone_pairing_ended`, `sign_in_changed`, `error`, `terminal_rx`/`terminal_ctrl_rx`, and unknown/secret frames (`secret_reveal`, etc.) always stay uncompressed (`Message::Text` on WS; `0x00` identity in `encode_binary_envelope`). A second marker check (`SECRET_MARKERS`) also blocks compression if secret markers appear in an allowlisted frame.
5. **Pure-TS RFC 8878 Decoder & Fail-Open Web Transport:**
   - Zero-dependency pure-ESNext RFC 8878 decoder in `packages/goat2-client/src/zstdDecode.ts` + `clientWsZstd.ts` (exported only via `@goat2/client/client-ws-zstd`; complies with `goat2-client-impure-imports` ratchet).
   - Measured decoder source gzip size: `10,897 B` unminified (`<= 12 KB` budget).
   - Measured 16 KiB dict-compressed frame (`16,735 B -> 549 B`) decode latency in V8 (500 iterations): `p50 = 0.025 ms`, `p95 = 0.056 ms`, `p99 = 0.120 ms` (`<= 0.3 ms` budget).
   - `apps/web/src/host/transport.ts` sets `ws.binaryType = "arraybuffer"`, lazily imports `@goat2/client/client-ws-zstd` without delaying `open`, decodes synchronously in `onmessage`, and fails open (disabling zstd + closing with browser-valid application code `4007` for clean cursor reconnect) on any decode failure. `packages/goat2-client/src/ports.ts` and `apps/web/src/surfaces.ts` remain untouched.

## C-Gate Reviews (Round 1)

- **Grok 4.7 (`xhigh`):** **PASS** (0 P0, 0 P1). Applied P2 hardenings: expanded `SECRET_MARKERS` with `password`/`accessToken`/`refreshToken`/`apiKey`/`clientSecret`, added explicit `Body::PreviewFrame` guard in `connection.rs`, and returned `Option` from `encode_outbound_off_runtime` so blocking-pool shutdown closes cleanly instead of emitting an empty frame.
- **Opus 5.5 (`high`):** Independently fuzzed `zstdDecode.ts` against libzstd 1.5.7 (**528/528** vectors up to 2 MB across levels 1/3/12/19 with/without dict and checksum decoded identically; **3,000/3,000** bit-flipped/truncated frames rejected cleanly without hang or wrong length). Caught 1 P1: WHATWG `WebSocket.close(1007)` throws `InvalidAccessError` in browsers (only `1000` and `3000..=4999` are legal); fixed to `ws.close(4007, "client_ws_zstd_decode_error")` with browser-code enforcement in `transport.test.ts`. Also applied P2 improvements: eliminated duplicate classifier scan, reused `SHARED_LIT_BUF` in `zstdDecode.ts`, fixed `dict_mismatch` doc comment, and upgraded `client_ws_dict.rs` test to decode and verify TS base64 bytes bit-for-bit against `goat2-hostframe-v1.dict`.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `perf/p14-3-client-ws-zstd` | P14-3 | `client_ws.zstd/1` dict + host + web client + wire_budget | in progress off `9091d282f22` (2026-12-12) |

## Verification Proofs (Observed)

- `cargo test -p goat2-host-ws --test wire_budget -- --nocapture`: 4/4 passed:
  - `thread-10-turn-folded-batched-client-ws-zstd-dict`: `59,267 B -> 2,803 B` (`-95.3%` vs folded batched; `-99.1%` vs `305,334 B` unfolded)
  - `thread-10-turn-folded-per-event-client-ws-zstd-dict-64B`: `65,018 B -> 19,924 B` (`-69.4%`) vs `20,962 B` (192 B) vs `24,238 B` (512 B)
  - `live-text-delta-coalesced-client-ws-zstd-dict-64B`: `22,725 B -> 11,967 B` (`-47.3%` vs `22,725 B` coalesced; `-80.8%` vs `62,178 B` per-delta; out-of-sample dictionary; `192 B` and `512 B` save `0.0%`)
  - `secret-reveal-never-compressed`: `4,851 B -> 4,851 B` (`0.0%` compressed)
- `cargo test -p goat2-contracts client_ws_dict`: 3/3 passed
- `pnpm --filter @goat2/contracts-rs typecheck`: passed
- `pnpm --filter @goat2/client test && pnpm --filter @goat2/client typecheck`: 208/208 files (2,006 tests) passed, 0 TS errors
- `pnpm --filter @goat2/web exec vitest run --project unit src/host/transport.test.ts src/test/entryIsolation.test.ts && pnpm --filter @goat2/web typecheck`: 24/24 tests passed, 0 TS errors
- Final full-suite proofs (`cargo test -p goat2-host-ws`, `cargo clippy`, `pnpm check:ratchets`, `check-discipline`) + C-Gate reviews pending on final HEAD commit.

## Open Gaps

- C-Gate independent audits (Grok 4.7 `xhigh` + Opus 5.5 `high`) pending.
- Full `cargo test -p goat2-host-ws` and final `pnpm check:ratchets` / `check-discipline` on HEAD commit pending.
